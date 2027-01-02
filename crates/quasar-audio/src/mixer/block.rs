//! The mixing loop. Every voice is read, placed and added to the mix a block
//! at a time: gains, buses and spatial models are looked at once per voice
//! and block.

use super::source::{self, Filled, Reading};
use super::{
    Bus, Frame, MixerConfig, MixerDiagnostics, PlaybackConfig, PreparedSource, Voice, VoiceStatus,
    finite_or_zero,
};
use crate::layout::{ChannelLayout, MAX_OUTPUT_CHANNELS};
use crate::spatial::{
    self, Listener, MAX_RENDER_HISTORY, MultichannelMode, RENDER_HISTORY, RenderInput,
    SpatialModel, SpatialModelKind,
};
use std::{any::Any, sync::Arc};

/// Most frames mixed in one pass. Volumes, positions and other settings are
/// looked at once per pass.
pub const MIX_BLOCK_FRAMES: usize = 1024;

/// Gains from each of two source channels to every output channel.
type Matrix = [[f32; MAX_OUTPUT_CHANNELS]; 2];
const SILENT: Matrix = [[0.0; MAX_OUTPUT_CHANNELS]; 2];

/// A voice's gains, moving linearly to their targets.
pub(super) struct Gains {
    /// Whether the voice has been heard, so that it has gains to move from.
    set: bool,
    /// Frames until the targets are reached.
    left: usize,
    current: Matrix,
    target: Matrix,
    step: Matrix,
}
impl Gains {
    pub(super) fn new() -> Self {
        Self {
            set: false,
            left: 0,
            current: SILENT,
            target: SILENT,
            step: SILENT,
        }
    }
    /// Whether the voice can be cut off without a click.
    pub(super) fn is_silent(&self) -> bool {
        !self.set || (self.left == 0 && self.current == SILENT)
    }
    /// Moves to `target` over `ramp` frames. A voice that starts begins at
    /// its gains.
    pub(super) fn aim(&mut self, target: &Matrix, ramp: usize) {
        if self.set && self.target == *target {
            return;
        }
        self.target = *target;
        if !self.set || ramp == 0 {
            self.set = true;
            self.left = 0;
            self.current = *target;
            return;
        }
        self.left = ramp;
        let now = self.current.iter().flatten();
        let steps = self.step.iter_mut().flatten();
        for ((step, now), target) in steps.zip(now).zip(target.iter().flatten()) {
            *step = (target - now) / ramp as f32;
        }
    }
    pub(super) fn fade_out(&mut self, ramp: usize) {
        self.aim(&SILENT, ramp);
    }
    /// Adds `sources` to the planar `mix` at `offset`.
    fn mix(&mut self, sources: &[&[f32]], mix: &mut [Vec<f32>], offset: usize) {
        let frames = sources[0].len();
        let ramp = self.left.min(frames);
        if sources.len() == 1 {
            self.current[1] = [0.0; MAX_OUTPUT_CHANNELS];
            self.step[1] = [0.0; MAX_OUTPUT_CHANNELS];
        }
        for (index, source) in sources.iter().enumerate() {
            for (output, mix) in mix.iter_mut().enumerate() {
                let current = self.current[index][output];
                let target = self.target[index][output];
                if current == 0.0 && target == 0.0 {
                    continue;
                }
                let mix = &mut mix[offset..offset + frames];
                let (mix_ramp, mix) = mix.split_at_mut(ramp);
                let (source_ramp, source) = source.split_at(ramp);
                let step = self.step[index][output];
                for (i, (mix, sample)) in mix_ramp.iter_mut().zip(source_ramp).enumerate() {
                    *mix += sample * (current + step * (i + 1) as f32);
                }
                for (mix, sample) in mix.iter_mut().zip(source) {
                    *mix += sample * target;
                }
            }
        }
        self.left -= ramp;
        if self.left == 0 {
            self.current = self.target;
        } else {
            for (current, step) in self.current.iter_mut().zip(&self.step) {
                for (current, step) in current.iter_mut().zip(step) {
                    *current += step * ramp as f32;
                }
            }
        }
    }
}

/// What a voice keeps for a [`SpatialModel`] that renders its own output.
pub(crate) struct Renderer {
    model: Arc<dyn SpatialModel>,
    state: Box<dyn Any + Send>,
    /// The last input samples of each source channel, oldest first.
    history: [Vec<f32>; 2],
    /// Frames of silence to play after the source ends.
    tail: usize,
}
impl Renderer {
    /// Makes what `config`'s model needs, or `None` if it only gives gains.
    pub(crate) fn of(config: &PlaybackConfig) -> Option<Box<Self>> {
        match &config.spatial.as_ref()?.model {
            SpatialModelKind::Custom(model) if model.renders_blocks() || model.renders() => {
                Some(Box::new(Self::new(model.clone())))
            }
            _ => None,
        }
    }
    fn new(model: Arc<dyn SpatialModel>) -> Self {
        let (history, tail) = if model.renders_blocks() {
            let history = model.history().min(MAX_RENDER_HISTORY);
            (history, history)
        } else {
            (RENDER_HISTORY - 1, 0)
        };
        Self {
            state: model.voice_state(),
            model,
            history: [vec![0.0; history], vec![0.0; history]],
            tail,
        }
    }
    fn is_for(&self, model: &Arc<dyn SpatialModel>) -> bool {
        std::ptr::addr_eq(Arc::as_ptr(&self.model), Arc::as_ptr(model))
    }
}

/// Buffers for one voice's block and for the mix.
pub(super) struct Scratch {
    /// The voice's input: room for a model's history, then the block.
    input: [Vec<f32>; 2],
    /// What a rendering model made of it.
    ears: [Vec<f32>; 2],
    /// The mix, a buffer per channel. Mono output is mixed as stereo.
    mix: Vec<Vec<f32>>,
}
impl Scratch {
    pub(super) fn new(layout: ChannelLayout) -> Self {
        let input = || vec![0.0; MAX_RENDER_HISTORY + MIX_BLOCK_FRAMES];
        let block = || vec![0.0; MIX_BLOCK_FRAMES];
        Self {
            input: [input(), input()],
            ears: [block(), block()],
            mix: (0..layout.channels().max(2)).map(|_| block()).collect(),
        }
    }
}

/// The mixer's settings for one block.
struct Pass<'a> {
    config: &'a MixerConfig,
    layout: ChannelLayout,
    buses: &'a [Bus],
    listener: &'a Listener,
    /// Master volume, or zero while muted.
    master: f32,
    paused: bool,
    frame: Frame,
    frames: usize,
}

/// How a voice's input becomes output.
enum Path {
    /// The gains apply to the input.
    Gains,
    /// The model renders two ears, and the gains apply to those.
    Model(Arc<dyn SpatialModel>),
}

impl super::Mixer {
    /// Mixes up to [`MIX_BLOCK_FRAMES`] interleaved frames.
    pub(super) fn mix_block(&mut self, output: &mut [f32]) {
        let channels = self.config.channels as usize;
        let frames = output.len() / channels;
        for mix in &mut self.scratch.mix {
            mix[..frames].fill(0.0);
        }
        let ramp = self.config.gain_ramp_frames as usize;
        if !self.paused || ramp > 0 {
            let pass = Pass {
                config: &self.config,
                layout: self.layout,
                buses: &self.buses,
                listener: &self.listener,
                master: if self.muted { 0.0 } else { self.master_volume },
                paused: self.paused,
                frame: self.frame,
                frames,
            };
            for voice in self.voices.iter_mut().chain(&mut self.ending) {
                pass.voice(voice, &mut self.scratch, &mut self.diagnostics);
            }
            self.ending.retain(|voice| {
                let faded = voice.stopping && voice.gains.is_silent();
                !faded && (!voice.finished || voice.tail > 0)
            });
            self.retire();
        }
        if self.paused && self.limiter.is_none() && ramp == 0 {
            output.fill(0.0);
            return;
        }
        let mix = &self.scratch.mix;
        if channels == 1 {
            for (index, output) in output.iter_mut().enumerate() {
                *output = (mix[0][index] + mix[1][index]) * 0.5;
            }
        } else {
            for (index, frame) in output.chunks_exact_mut(channels).enumerate() {
                for (output, mix) in frame.iter_mut().zip(mix) {
                    *output = mix[index];
                }
            }
        }
        if let Some(limiter) = &mut self.limiter {
            limiter.process(output);
        }
        let mut peak = self.diagnostics.peak;
        for frame in output.chunks_exact_mut(channels) {
            let mut clipped = false;
            for sample in frame {
                clipped |= sample.abs() > 1.0;
                *sample = sample.clamp(-1.0, 1.0);
                peak = peak.max(sample.abs());
            }
            self.diagnostics.clipped_frames += u64::from(clipped);
        }
        self.diagnostics.peak = peak;
        if !self.paused {
            self.frame += frames as u64;
        }
    }

    /// Takes voices whose source has ended off the list, keeping those with
    /// a tail to play.
    fn retire(&mut self) {
        let mut index = 0;
        while index < self.voices.len() {
            if !self.voices[index].finished {
                index += 1;
                continue;
            }
            let voice = self.voices.remove(index);
            if let PreparedSource::Stream(reader) = &voice.source
                && let Some(error) = reader.error()
            {
                // Before the status, which tells others to look.
                let _ = voice.handle.state.error.set(error.clone());
                self.diagnostics.decode_errors = self.diagnostics.decode_errors.saturating_add(1);
            }
            voice.handle.set_status(VoiceStatus::Finished);
            self.diagnostics.voices_finished = self.diagnostics.voices_finished.saturating_add(1);
            if voice.tail > 0 && self.ending.len() < self.ending.capacity() {
                self.ending.push(voice);
            }
        }
    }
}

impl Pass<'_> {
    fn voice(&self, voice: &mut Voice, scratch: &mut Scratch, diagnostics: &mut MixerDiagnostics) {
        let mut offset = 0;
        if !voice.started {
            if self.paused || voice.start_frame >= self.frame + self.frames as u64 {
                return;
            }
            offset = voice.start_frame.saturating_sub(self.frame) as usize;
            voice.started = true;
            voice.handle.set_status(if voice.paused {
                VoiceStatus::Paused
            } else {
                VoiceStatus::Playing
            });
            diagnostics.voices_started = diagnostics.voices_started.saturating_add(1);
        }
        let ramp = self.config.gain_ramp_frames as usize;
        let mut frames = self.frames - offset;
        let held = voice.paused || voice.stopping || self.paused;
        if held {
            // A held voice plays on only until it has faded out.
            if voice.gains.is_silent() {
                return;
            }
            voice.gains.fade_out(ramp);
            frames = frames.min(voice.gains.left);
            if frames == 0 {
                return;
            }
        }

        let [left, right] = &mut scratch.input;
        let block = MAX_RENDER_HISTORY..MAX_RENDER_HISTORY + frames;
        let mut filled = Filled::default();
        if !voice.finished {
            filled = self.fill(voice, [&mut left[block.clone()], &mut right[block]]);
            diagnostics.underruns = diagnostics.underruns.saturating_add(filled.underruns);
        }
        let channels = match &voice.source {
            PreparedSource::Clip(clip) => clip.channels(),
            PreparedSource::Stream(reader) => reader.channels(),
            PreparedSource::Procedural(generator) => generator.channels(),
        } as usize;
        let (path, target) = self.place(&voice.config, channels);
        if !held {
            voice.gains.aim(&target, ramp);
        }

        let Path::Model(model) = path else {
            voice.finished |= filled.finished;
            voice.tail = 0;
            if filled.frames > 0 {
                let block = MAX_RENDER_HISTORY..MAX_RENDER_HISTORY + filled.frames;
                let inputs = [&left[block.clone()], &right[block]];
                voice
                    .gains
                    .mix(&inputs[..channels], &mut scratch.mix, offset);
            }
            return;
        };
        if !voice
            .renderer
            .as_ref()
            .is_some_and(|renderer| renderer.is_for(&model))
        {
            voice.renderer = Some(Box::new(Renderer::new(model)));
        }
        let Some(renderer) = &mut voice.renderer else {
            return;
        };
        // Silence after the end of the source lets the model's tail out.
        if filled.finished {
            voice.finished = true;
            voice.tail = renderer.tail;
        }
        let mut length = filled.frames;
        if voice.finished {
            let silence = voice.tail.min(frames - length);
            for input in [&mut *left, &mut *right] {
                input[MAX_RENDER_HISTORY + length..][..silence].fill(0.0);
            }
            voice.tail -= silence;
            length += silence;
        }
        if length == 0 {
            return;
        }
        let [ear_left, ear_right] = &mut scratch.ears;
        let (ear_left, ear_right) = (&mut ear_left[..length], &mut ear_right[..length]);
        ear_left.fill(0.0);
        ear_right.fill(0.0);
        let emitter = voice
            .config
            .spatial
            .as_ref()
            .map_or([0.0; 3], |spatial| spatial.position);
        if renderer.model.renders_blocks() {
            renderer.render_block(
                [left, right],
                channels,
                self,
                emitter,
                [ear_left, ear_right],
            );
        } else {
            renderer.render_frames(
                [left, right],
                channels,
                self,
                emitter,
                [ear_left, ear_right],
            );
        }
        for sample in ear_left.iter_mut().chain(ear_right.iter_mut()) {
            *sample = finite_or_zero(*sample);
        }
        voice
            .gains
            .mix(&[ear_left, ear_right], &mut scratch.mix, offset);
    }

    fn fill(&self, voice: &mut Voice, mut out: source::Block<'_>) -> Filled {
        let reading = Reading {
            resampler: self.config.resampler,
            looping: voice.config.looping,
            sample_rate: self.config.sample_rate,
            multiplier: f64::from(voice.config.pitch) * f64::from(voice.config.speed),
        };
        let position = &mut voice.position;
        let filled = match &mut voice.source {
            PreparedSource::Clip(clip) => {
                source::clip(clip, reading, position, &mut voice.wrapped, &mut out)
            }
            PreparedSource::Stream(reader) => source::stream(reader, reading, position, &mut out),
            PreparedSource::Procedural(generator) => {
                source::procedural(generator.as_mut(), position, &mut out)
            }
        };
        if !voice.stopping {
            // A generator reports the frame it played last.
            let played = match &voice.source {
                PreparedSource::Procedural(_) => (voice.position - 1.0).max(0.0),
                _ => voice.position,
            };
            voice.handle.set_position(played as u64);
        }
        filled
    }

    /// The voice's gains to every output channel, and what they apply to.
    fn place(&self, config: &PlaybackConfig, channels: usize) -> (Path, Matrix) {
        let bus = self
            .buses
            .iter()
            .find(|bus| bus.id == config.bus)
            .map_or(1.0, |bus| {
                if bus.config.muted {
                    0.0
                } else {
                    bus.config.volume
                }
            });
        let volume = config.volume * bus * self.master;
        let Some(spatial) = &config.spatial else {
            return (Path::Gains, self.front(channels, volume, config.pan));
        };
        let mode = if channels == 2 {
            spatial.multichannel
        } else {
            MultichannelMode::Spatialize
        };
        let custom = match &spatial.model {
            SpatialModelKind::Custom(model) => Some(model),
            _ => None,
        };
        if mode == MultichannelMode::Direct {
            return (Path::Gains, self.front(channels, volume, config.pan));
        }
        if mode == MultichannelMode::Spatialize
            && let Some(model) = custom
        {
            if model.renders_blocks() || model.renders() {
                // One ear per front speaker.
                return (Path::Model(model.clone()), self.pair(2, volume, [1.0; 2]));
            }
            let mut gains = [0.0; MAX_OUTPUT_CHANNELS];
            let speakers = &mut gains[..self.layout.channels()];
            if model.speaker_gains(self.listener, spatial.position, self.layout, speakers) {
                return (Path::Gains, self.speakers(channels, volume, gains));
            }
            if let Some(gains) = model.channel_gains(self.listener, spatial.position) {
                return (Path::Gains, self.pair(channels, volume, gains));
            }
        }
        let evaluated = spatial::evaluate(
            self.listener,
            spatial.position,
            &spatial.model,
            spatial.pan_strength,
        );
        let volume = volume * evaluated.gain;
        if mode == MultichannelMode::Attenuate {
            return (Path::Gains, self.front(channels, volume, config.pan));
        }
        if custom.is_some() || !self.layout.is_surround() {
            let pan = (config.pan + evaluated.pan).clamp(-1.0, 1.0);
            return (Path::Gains, self.front(channels, volume, pan));
        }
        // Built-in models on surround speakers. A stereo source is two
        // sounds, 30 degrees to either side of the emitter's direction.
        let volume = volume.clamp(0.0, 4.0);
        let mut matrix = SILENT;
        let turn = config.pan * std::f32::consts::FRAC_PI_2;
        let (turns, share) = if channels == 2 {
            let half = std::f32::consts::FRAC_PI_6;
            ([turn - half, turn + half], 0.5)
        } else {
            ([turn; 2], 1.0)
        };
        for (gains, turn) in matrix.iter_mut().zip(turns).take(channels) {
            self.layout.pan_turned(
                self.listener,
                spatial.position,
                spatial.pan_strength,
                turn,
                &mut gains[..self.layout.channels()],
            );
            for gain in gains {
                *gain *= volume * share;
            }
        }
        (Path::Gains, matrix)
    }

    /// Pan-law gains to the front speakers.
    fn front(&self, channels: usize, volume: f32, pan: f32) -> Matrix {
        // Mono output cannot represent a position. It keeps the voice's
        // loudness instead of halving it through pan gains.
        let gains = if self.layout == ChannelLayout::Mono {
            [1.0; 2]
        } else {
            self.config.pan_law.gains(pan)
        };
        self.pair(channels, volume, gains)
    }

    /// A left and right gain to the front speakers.
    fn pair(&self, channels: usize, volume: f32, gains: [f32; 2]) -> Matrix {
        let volume = volume.clamp(0.0, 4.0);
        let mut gains = gains.map(limit_gain);
        if self.layout == ChannelLayout::Mono {
            gains = [gains[0].max(gains[1]); 2];
        }
        let gains = gains.map(|gain| volume * gain);
        let mut matrix = SILENT;
        if channels == 2 {
            matrix[0][0] = gains[0];
            matrix[1][1] = gains[1];
        } else {
            matrix[0][..2].copy_from_slice(&gains);
        }
        matrix
    }

    /// A model's own gain for every speaker.
    fn speakers(&self, channels: usize, volume: f32, gains: [f32; MAX_OUTPUT_CHANNELS]) -> Matrix {
        match self.layout {
            ChannelLayout::Mono => return self.pair(channels, volume, [gains[0]; 2]),
            ChannelLayout::Stereo => return self.pair(channels, volume, [gains[0], gains[1]]),
            _ => {}
        }
        let volume = volume.clamp(0.0, 4.0);
        let gains = gains.map(|gain| volume * limit_gain(gain));
        if channels == 2 {
            // Both channels of a stereo source come from the one position.
            [gains.map(|gain| gain * 0.5); 2]
        } else {
            [gains, [0.0; MAX_OUTPUT_CHANNELS]]
        }
    }
}

impl Renderer {
    /// Runs the model's block hook on the voice's input and the history
    /// before it.
    fn render_block(
        &mut self,
        inputs: [&mut [f32]; 2],
        channels: usize,
        pass: &Pass<'_>,
        emitter: [f32; 3],
        [left, right]: [&mut [f32]; 2],
    ) {
        let [a, b] = self.with_history(inputs, left.len());
        self.model.render_block(
            &RenderInput {
                listener: pass.listener,
                emitter,
                sample_rate: pass.config.sample_rate,
                channels: &[a, b][..channels],
                history: self.history[0].len(),
            },
            self.state.as_mut(),
            left,
            right,
        );
    }
    /// Runs the model's per-frame hook on the voice's mono input.
    fn render_frames(
        &mut self,
        [input, second]: [&mut [f32]; 2],
        channels: usize,
        pass: &Pass<'_>,
        emitter: [f32; 3],
        [left, right]: [&mut [f32]; 2],
    ) {
        if channels == 2 {
            for (left, right) in input[MAX_RENDER_HISTORY..]
                .iter_mut()
                .zip(&second[MAX_RENDER_HISTORY..])
            {
                *left = (*left + *right) * 0.5;
            }
        }
        let [input, _] = self.with_history([input, second], left.len());
        for (index, (left, right)) in left.iter_mut().zip(right).enumerate() {
            let recent = &input[index..index + RENDER_HISTORY];
            let newest_first = std::array::from_fn(|i| recent[RENDER_HISTORY - 1 - i]);
            let mut out = [0.0; 2];
            self.model
                .render(pass.listener, emitter, &newest_first, &mut out);
            [*left, *right] = out;
        }
    }
    /// Puts the voice's history in front of its block, remembers the end of
    /// the block for next time and returns both together.
    fn with_history<'a>(&mut self, inputs: [&'a mut [f32]; 2], frames: usize) -> [&'a [f32]; 2] {
        let mut histories = self.history.iter_mut();
        inputs.map(|input| {
            let end = MAX_RENDER_HISTORY + frames;
            let Some(history) = histories.next() else {
                return &input[..0];
            };
            let start = MAX_RENDER_HISTORY - history.len();
            input[start..MAX_RENDER_HISTORY].copy_from_slice(history);
            let last = end - history.len();
            history.copy_from_slice(&input[last..end]);
            &input[start..end]
        })
    }
}

fn limit_gain(gain: f32) -> f32 {
    if gain.is_finite() {
        gain.clamp(-4.0, 4.0)
    } else {
        0.0
    }
}
