//! Listener transforms, distance attenuation and stereo positioning.
//!
//! Games can use the built-in models or supply a [`SpatialModel`] to preserve
//! title-specific attenuation/pan rules. Coordinate units are game-defined;
//! the mixer treats them as metres for the default models.

use crate::layout::ChannelLayout;
use std::{any::Any, fmt, sync::Arc};

/// A listener's world position and orientation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Listener {
    /// Listener position in world units.
    pub position: [f32; 3],
    /// Forward direction (normalized by the mixer when used).
    pub forward: [f32; 3],
    /// Up direction (normalized by the mixer when used).
    pub up: [f32; 3],
}
impl Default for Listener {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            forward: [0.0, 0.0, -1.0],
            up: [0.0, 1.0, 0.0],
        }
    }
}
impl Listener {
    /// Right vector, `forward × up`.
    pub fn right(&self) -> [f32; 3] {
        cross(self.forward, self.up)
    }
}

/// How a spatial voice whose source has two channels is positioned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MultichannelMode {
    /// Distance gain and pan apply, as for mono sources (the default).
    #[default]
    Spatialize,
    /// Distance gain applies, pan does not: the stereo image stays.
    Attenuate,
    /// Neither applies: the position is ignored (OpenAL plays
    /// multi-channel buffers this way, so music and UI stay stereo).
    Direct,
}

/// Per-emitter spatial configuration.
#[derive(Clone)]
pub struct SpatialConfig {
    /// Emitter world position.
    pub position: [f32; 3],
    /// Attenuation model.
    pub model: SpatialModelKind,
    /// Stereo pan strength, normally `1.0`.
    pub pan_strength: f32,
    /// What happens to a two-channel source.
    pub multichannel: MultichannelMode,
}
impl Default for SpatialConfig {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            model: SpatialModelKind::Inverse {
                min_distance: 1.0,
                max_distance: 64.0,
                rolloff: 1.0,
            },
            pan_strength: 1.0,
            multichannel: MultichannelMode::Spatialize,
        }
    }
}
impl fmt::Debug for SpatialConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpatialConfig")
            .field("position", &self.position)
            .field("model", &self.model)
            .field("pan_strength", &self.pan_strength)
            .field("multichannel", &self.multichannel)
            .finish()
    }
}

/// How a pan position in `[-1, 1]` becomes left and right gains
/// ([`MixerConfig::pan_law`](crate::MixerConfig::pan_law)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PanLaw {
    /// Balance: the far side fades linearly, the near side stays at 1
    /// (centre is `1, 1`). The default.
    #[default]
    Balance,
    /// Constant power: `cos` / `sin` of the pan angle (centre is
    /// `0.707, 0.707`).
    EqualPower,
    /// Constant sum: `(1 - pan) / 2`, `(1 + pan) / 2` (centre is
    /// `0.5, 0.5`).
    Linear,
}

impl PanLaw {
    /// Left and right gains for `pan` (clamped to `[-1, 1]`).
    pub fn gains(self, pan: f32) -> [f32; 2] {
        let pan = if pan.is_finite() {
            pan.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        match self {
            Self::Balance => {
                if pan > 0.0 {
                    [1.0 - pan, 1.0]
                } else {
                    [1.0, 1.0 + pan]
                }
            }
            Self::EqualPower => {
                let angle = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
                [angle.cos(), angle.sin()]
            }
            Self::Linear => [(1.0 - pan) * 0.5, (1.0 + pan) * 0.5],
        }
    }
}

/// Recent input samples of a voice for [`SpatialModel::render`] (newest
/// first). [`SpatialModel::render_block`] can ask for more.
pub const RENDER_HISTORY: usize = 64;

/// Most past input samples a [`SpatialModel::render_block`] model can ask
/// for with [`SpatialModel::history`].
pub const MAX_RENDER_HISTORY: usize = 4096;

/// One voice's input for [`SpatialModel::render_block`].
#[derive(Debug, Clone, Copy)]
pub struct RenderInput<'a> {
    /// The listener.
    pub listener: &'a Listener,
    /// The emitter's world position.
    pub emitter: [f32; 3],
    /// The mixer's sample rate.
    pub sample_rate: u32,
    /// Source channels, one slice for mono or two for stereo, oldest sample
    /// first. Each slice holds [`history`](Self::history) samples from
    /// before the block, then the block itself: output frame `n` belongs to
    /// `samples[history + n]`.
    pub channels: &'a [&'a [f32]],
    /// Past samples at the start of every channel.
    pub history: usize,
}

/// Built-in distance models. `Custom` lets a game override both gain and pan.
#[derive(Clone)]
pub enum SpatialModelKind {
    /// No attenuation; pan still follows the listener.
    None,
    /// Linear falloff from `min_distance` to `max_distance`.
    Linear {
        /// Full-gain radius.
        min_distance: f32,
        /// Silent radius.
        max_distance: f32,
    },
    /// Inverse falloff, clamped at `max_distance` (OpenAL `InverseClamped`).
    Inverse {
        /// Full-gain radius.
        min_distance: f32,
        /// Silent radius.
        max_distance: f32,
        /// Falloff strength.
        rolloff: f32,
    },
    /// Inverse-power falloff, clamped at `max_distance`.
    Exponential {
        /// Full-gain radius.
        min_distance: f32,
        /// Silent radius.
        max_distance: f32,
        /// Falloff exponent.
        rolloff: f32,
    },
    /// Game-owned model. It is called on the mixing thread and must not block,
    /// allocate or perform I/O.
    Custom(Arc<dyn SpatialModel>),
}
impl fmt::Debug for SpatialModelKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Linear {
                min_distance,
                max_distance,
            } => f
                .debug_struct("Linear")
                .field("min_distance", min_distance)
                .field("max_distance", max_distance)
                .finish(),
            Self::Inverse {
                min_distance,
                max_distance,
                rolloff,
            } => f
                .debug_struct("Inverse")
                .field("min_distance", min_distance)
                .field("max_distance", max_distance)
                .field("rolloff", rolloff)
                .finish(),
            Self::Exponential {
                min_distance,
                max_distance,
                rolloff,
            } => f
                .debug_struct("Exponential")
                .field("min_distance", min_distance)
                .field("max_distance", max_distance)
                .field("rolloff", rolloff)
                .finish(),
            Self::Custom(_) => f.write_str("Custom(..)"),
        }
    }
}

/// Output of a spatial evaluation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialGain {
    /// Linear gain multiplier.
    pub gain: f32,
    /// Stereo pan in `[-1, 1]`, left to right.
    pub pan: f32,
}

/// Custom spatial evaluation. Implementations run on the audio thread and
/// must not block, allocate or perform I/O.
///
/// The mixer asks for gains once per voice and rendered block (at most
/// [`MIX_BLOCK_FRAMES`](crate::MIX_BLOCK_FRAMES) frames), not once per frame.
/// It uses the first of these that the model provides:
/// [`render_block`](Self::render_block), [`render`](Self::render),
/// [`speaker_gains`](Self::speaker_gains),
/// [`channel_gains`](Self::channel_gains), [`evaluate`](Self::evaluate).
pub trait SpatialModel: Send + Sync {
    /// Returns gain and pan for an emitter position.
    fn evaluate(&self, listener: &Listener, emitter: [f32; 3]) -> SpatialGain;
    /// Left and right gains for a mono source, distance included, replacing
    /// [`evaluate`](Self::evaluate) and the mixer's pan law (a game's own
    /// pan law, or another engine's). `None` (the default) uses
    /// `evaluate`. Each gain is limited to `-4..=4`; a surround output plays
    /// the pair on its front speakers.
    fn channel_gains(&self, listener: &Listener, emitter: [f32; 3]) -> Option<[f32; 2]> {
        let _ = (listener, emitter);
        None
    }
    /// Writes a gain for every output channel of `layout` for a mono
    /// source, distance included, and returns true. `gains` has one entry
    /// per channel and starts at zero; each gain is limited to `-4..=4`.
    /// False (the default) uses [`channel_gains`](Self::channel_gains) or
    /// [`evaluate`](Self::evaluate).
    ///
    /// This is how a game's own rule reaches surround speakers.
    /// [`ChannelLayout::pan`] gives the built-in directions to multiply by
    /// a distance gain.
    fn speaker_gains(
        &self,
        listener: &Listener,
        emitter: [f32; 3],
        layout: ChannelLayout,
        gains: &mut [f32],
    ) -> bool {
        let _ = (listener, emitter, layout, gains);
        false
    }
    /// Whether [`render`](Self::render) produces this model's output
    /// (default `false`).
    fn renders(&self) -> bool {
        false
    }
    /// Renders one output frame of a mono source (a stereo source is
    /// averaged first) from its last [`RENDER_HISTORY`] input samples,
    /// newest first, distance gain included: the hook for HRTF / binaural
    /// panners (convolve `history` with the left and right impulse
    /// responses for the emitter's direction). Called only when
    /// [`renders`](Self::renders) is true; the mixer then applies voice,
    /// bus and master volume.
    fn render(
        &self,
        listener: &Listener,
        emitter: [f32; 3],
        history: &[f32; RENDER_HISTORY],
        out: &mut [f32; 2],
    ) {
        let _ = (listener, emitter, history);
        *out = [0.0; 2];
    }
    /// Whether [`render_block`](Self::render_block) produces this model's
    /// output (default `false`).
    fn renders_blocks(&self) -> bool {
        false
    }
    /// Past input samples [`render_block`](Self::render_block) needs before
    /// its block: the longest impulse response plus the longest delay, at
    /// most [`MAX_RENDER_HISTORY`]. A voice that ends plays this many more
    /// frames of silence through the model, so that its tail is heard.
    fn history(&self) -> usize {
        0
    }
    /// What the model remembers about one voice between blocks, such as the
    /// direction and filters it last used. Made when the voice starts, on
    /// the thread that starts it. A voice that is moved to another model
    /// later gets its state on the mixing thread.
    fn voice_state(&self) -> Box<dyn Any + Send> {
        Box::new(())
    }
    /// Renders a block of one voice to two ears, distance gain included:
    /// the hook for HRTF and other filters that are too costly to choose
    /// for every frame. Unlike [`render`](Self::render) it receives both
    /// channels of a stereo source, `state` holds what
    /// [`voice_state`](Self::voice_state) made, and `left` and `right` (the
    /// length of the block, zeroed) can be filled in a tight loop. The mixer
    /// then applies voice, bus and master volume. Called only when
    /// [`renders_blocks`](Self::renders_blocks) is true. [`Hrtf`] is an
    /// implementation of it.
    ///
    /// Blocks vary in length, down to one frame.
    ///
    /// [`Hrtf`]: crate::Hrtf
    fn render_block(
        &self,
        input: &RenderInput<'_>,
        state: &mut (dyn Any + Send),
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let _ = (input, state, left, right);
    }
}

/// Quieter with distance as one expects it in a game, and silent from this
/// distance on: the model of the `Sound` component. A sound is at its loudest
/// within a twentieth of it. The nearer it is there, the less it is to one
/// side, and even one beside the listener is heard with both ears.
///
/// ```
/// use quasar_audio::{Reach, SpatialConfig, SpatialModelKind};
///
/// let spatial = SpatialConfig {
///     position: [3.0, 0.0, 0.0],
///     model: SpatialModelKind::Custom(std::sync::Arc::new(Reach(40.0))),
///     ..SpatialConfig::default()
/// };
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach(pub f32);

impl SpatialModel for Reach {
    fn evaluate(&self, listener: &Listener, emitter: [f32; 3]) -> SpatialGain {
        /// The part of the reach where it is at its loudest.
        const NEAR: f32 = 0.05;
        let near = self.0 * NEAR;
        let linear = SpatialModelKind::Linear {
            min_distance: near,
            max_distance: self.0,
        };
        let mut out = evaluate(listener, emitter, &linear, 1.0);
        out.gain *= out.gain;
        let distance = length(subtract(emitter, listener.position));
        out.pan *= 0.8 * (distance / near.max(1e-6)).min(1.0);
        out
    }
}

/// Default evaluation for built-in models.
pub fn evaluate(
    listener: &Listener,
    emitter: [f32; 3],
    model: &SpatialModelKind,
    pan_strength: f32,
) -> SpatialGain {
    let delta = subtract(emitter, listener.position);
    let distance = length(delta);
    let gain = match model {
        SpatialModelKind::None => 1.0,
        SpatialModelKind::Custom(custom) => {
            let result = custom.evaluate(listener, emitter);
            return SpatialGain {
                gain: if result.gain.is_finite() {
                    result.gain.clamp(0.0, 1.0)
                } else {
                    0.0
                },
                pan: if result.pan.is_finite() {
                    result.pan.clamp(-1.0, 1.0)
                } else {
                    0.0
                },
            };
        }
        SpatialModelKind::Linear {
            min_distance,
            max_distance,
        } => linear(distance, *min_distance, *max_distance),
        SpatialModelKind::Inverse {
            min_distance,
            max_distance,
            rolloff,
        } => inverse(distance, *min_distance, *max_distance, *rolloff),
        SpatialModelKind::Exponential {
            min_distance,
            max_distance,
            rolloff,
        } => exponential(distance, *min_distance, *max_distance, *rolloff),
    };
    let pan = if distance > f32::EPSILON {
        let direction = scale(delta, 1.0 / distance);
        let right = normalize(listener.right()).unwrap_or([0.0; 3]);
        (dot(direction, right) * pan_strength.clamp(-1.0, 1.0)).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    SpatialGain {
        gain: if gain.is_finite() {
            gain.clamp(0.0, 1.0)
        } else {
            0.0
        },
        pan: if pan.is_finite() { pan } else { 0.0 },
    }
}

fn linear(distance: f32, min: f32, max: f32) -> f32 {
    let (min, max) = ordered_range(min, max);
    if distance <= min {
        1.0
    } else if distance >= max {
        0.0
    } else {
        1.0 - (distance - min) / (max - min)
    }
}
fn inverse(distance: f32, min: f32, max: f32, rolloff: f32) -> f32 {
    let (min, max) = ordered_range(min, max);
    if distance <= min {
        1.0
    } else if distance >= max {
        0.0
    } else {
        (min / (min + rolloff.max(0.0) * (distance - min))).clamp(0.0, 1.0)
    }
}
fn exponential(distance: f32, min: f32, max: f32, rolloff: f32) -> f32 {
    let (min, max) = ordered_range(min, max);
    if distance <= min {
        1.0
    } else if distance >= max {
        0.0
    } else {
        (distance / min).powf(-rolloff.max(0.0)).clamp(0.0, 1.0)
    }
}
fn ordered_range(min: f32, max: f32) -> (f32, f32) {
    let min = min.max(0.0001);
    (min, max.max(min))
}
pub(crate) fn subtract(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub(crate) fn scale(a: [f32; 3], factor: f32) -> [f32; 3] {
    [a[0] * factor, a[1] * factor, a[2] * factor]
}
pub(crate) fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub(crate) fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub(crate) fn length(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}
pub(crate) fn normalize(a: [f32; 3]) -> Option<[f32; 3]> {
    let length = length(a);
    (length > f32::EPSILON).then(|| scale(a, 1.0 / length))
}
