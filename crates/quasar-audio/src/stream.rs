//! Streaming playback of compressed sound.
//!
//! Decoding runs on a bounded producer thread; the mixing callback only drains
//! decoded stereo chunks. Whole-file loops and sample-frame regions are decoded
//! and trimmed in the worker, so the mixer never seeks or reads files.
//!
//! Streaming WAV is deliberately rejected: WAV is uncompressed and is loaded as
//! a [`Clip`](crate::Clip); converting one into a stream would not save memory.

use crate::decode::{AudioFormat, validate_format};
use crate::error::{AudioError, AudioResult};
use crate::mixer::LoopMode;
use crate::packets::{self, Packets, Source};
use crossbeam_channel::{Receiver, Sender};
use std::{
    fs::File,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

const STREAM_CHUNK_FRAMES: usize = 1024;
const STREAM_QUEUE_DEPTH: usize = 4;

#[derive(Clone)]
enum Input {
    File(PathBuf),
    Memory(Arc<[u8]>),
}
impl Input {
    fn open(&self) -> AudioResult<Box<dyn Source>> {
        match self {
            Self::File(path) => Ok(Box::new(std::io::BufReader::new(File::open(path)?))),
            Self::Memory(bytes) => Ok(Box::new(Cursor::new(bytes.clone()))),
        }
    }
}

#[derive(Clone)]
struct StreamSpec {
    input: Input,
    format: AudioFormat,
    channels: u16,
    sample_rate: u32,
    label: Arc<str>,
}
/// A file- or memory-backed stream of any enabled [`AudioFormat`] but WAV. Starting a voice spawns a
/// bounded decoder thread; dropping the last stream voice closes the channel and
/// lets the thread exit.
#[derive(Clone)]
pub struct StreamSource {
    spec: Arc<StreamSpec>,
}
impl StreamSource {
    /// Opens a file for streaming. The container is detected from bytes,
    /// not the filename extension.
    pub fn from_path(path: impl AsRef<Path>) -> AudioResult<Self> {
        let path = path.as_ref().to_path_buf();
        let mut file = File::open(&path)?;
        let mut start = Vec::new();
        file.by_ref().take(64).read_to_end(&mut start)?;
        drop(file);
        let label = path.to_string_lossy().into();
        Self::new(Input::File(path), AudioFormat::detect(&start), label)
    }
    /// Opens an in-memory stream.
    pub fn from_bytes(
        bytes: impl Into<Arc<[u8]>>,
        label: impl Into<Arc<str>>,
    ) -> AudioResult<Self> {
        let bytes = bytes.into();
        let format = AudioFormat::detect(&bytes);
        Self::new(Input::Memory(bytes), format, label.into())
    }
    fn new(input: Input, format: Option<AudioFormat>, label: Arc<str>) -> AudioResult<Self> {
        let format = match format {
            None => {
                return Err(AudioError::Decode(format!(
                    "{label} is not in a known sound format"
                )));
            }
            Some(AudioFormat::Wav) => {
                return Err(AudioError::Unsupported(
                    "streaming WAV is not supported; load WAV with Clip::load".into(),
                ));
            }
            Some(format) => format,
        };
        let packets = packets::open(format, input.open()?)?;
        let (channels, sample_rate) = (packets.channels(), packets.sample_rate());
        validate_format(channels, sample_rate)?;
        Ok(Self {
            spec: Arc::new(StreamSpec {
                input,
                format,
                channels,
                sample_rate,
                label,
            }),
        })
    }
    /// Source channel count.
    pub fn channels(&self) -> u16 {
        self.spec.channels
    }
    /// Source sample rate.
    pub fn sample_rate(&self) -> u32 {
        self.spec.sample_rate
    }
    /// Diagnostic label.
    pub fn label(&self) -> &str {
        &self.spec.label
    }
    pub(crate) fn reader(&self, looping: LoopMode) -> AudioResult<StreamReader> {
        if let LoopMode::Region(region) = looping
            && region.start >= region.end
        {
            return Err(AudioError::InvalidArgument(
                "stream loop region must have start < end".into(),
            ));
        }
        let (sender, receiver) = crossbeam_channel::bounded(STREAM_QUEUE_DEPTH);
        let input = self.spec.input.clone();
        let format = self.spec.format;
        let channels = self.spec.channels;
        let sample_rate = self.spec.sample_rate;
        std::thread::Builder::new()
            .name("quasar-audio-stream".into())
            .spawn(move || stream_worker(input, format, looping, channels, sender))
            .map_err(|error| AudioError::Device(format!("start stream decoder: {error}")))?;
        Ok(StreamReader {
            receiver,
            // Reserve the entire bounded queue so the mixing callback never
            // grows this buffer for ordinary playback.
            frames: Vec::with_capacity(STREAM_QUEUE_DEPTH * STREAM_CHUNK_FRAMES * 2),
            base: 0,
            channels,
            sample_rate,
            done: false,
            error: None,
        })
    }
}

fn stream_worker(
    input: Input,
    format: AudioFormat,
    looping: LoopMode,
    channels: u16,
    sender: Sender<Result<Vec<[f32; 2]>, AudioError>>,
) {
    let mut skip_after_loop = false;
    loop {
        let mut decoder = match ChunkDecoder::open(&input, format, channels) {
            Ok(decoder) => decoder,
            Err(error) => {
                let _ = sender.send(Err(error));
                return;
            }
        };
        let mut emitted = 0u64;
        if skip_after_loop {
            let skip = match looping {
                LoopMode::Region(region) => region.start,
                _ => 0,
            };
            if let Err(error) = decoder.skip(skip) {
                let _ = sender.send(Err(error));
                return;
            }
            emitted = skip;
        }
        let first = emitted;
        loop {
            let chunk = match decoder.next_chunk(STREAM_CHUNK_FRAMES) {
                Ok(Some(chunk)) => chunk,
                Ok(None) => break,
                Err(error) => {
                    let _ = sender.send(Err(error));
                    return;
                }
            };
            let mut chunk = chunk;
            if let LoopMode::Region(region) = looping {
                if emitted >= region.end {
                    break;
                }
                let room = usize::try_from(region.end - emitted).unwrap_or(usize::MAX);
                if chunk.len() > room {
                    chunk.truncate(room);
                }
            }
            emitted = emitted.saturating_add(chunk.len() as u64);
            if sender.send(Ok(chunk)).is_err() {
                return;
            }
            if let LoopMode::Region(region) = looping
                && emitted >= region.end
            {
                break;
            }
        }
        if emitted == first {
            // Nothing to play: the stream is empty, or its loop starts at its
            // end. Another pass would not send anything either.
            return;
        }
        match looping {
            LoopMode::None => return,
            LoopMode::Whole => {}
            LoopMode::Region(_) => skip_after_loop = true,
        }
    }
}

struct ChunkDecoder {
    packets: Box<dyn Packets>,
    channels: u16,
    pending: Vec<f32>,
    eof: bool,
}
impl ChunkDecoder {
    fn open(input: &Input, format: AudioFormat, channels: u16) -> AudioResult<Self> {
        let packets = packets::open(format, input.open()?)?;
        if packets.channels() != channels {
            return Err(AudioError::Decode(
                "stream channel layout changed while reopening".into(),
            ));
        }
        Ok(Self {
            packets,
            channels,
            pending: Vec::new(),
            eof: false,
        })
    }
    fn next_chunk(&mut self, max_frames: usize) -> AudioResult<Option<Vec<[f32; 2]>>> {
        let wanted = max_frames
            .checked_mul(self.channels as usize)
            .ok_or_else(|| AudioError::Decode("stream frame count overflow".into()))?;
        while self.pending.len() < wanted && !self.eof {
            self.eof = !self.packets.next(&mut self.pending)?;
            if self.pending.len() > 64 * 1024 * 1024 {
                return Err(AudioError::Decode("stream chunk exceeds budget".into()));
            }
        }
        if self.pending.is_empty() {
            return Ok(None);
        }
        let take = self.pending.len().min(wanted);
        let take = take - (take % self.channels as usize);
        if take == 0 {
            return Ok(None);
        }
        let samples: Vec<f32> = self.pending.drain(..take).collect();
        let frames = samples
            .chunks_exact(self.channels as usize)
            .map(|frame| {
                if frame.len() == 2 {
                    [frame[0], frame[1]]
                } else {
                    [frame[0], frame[0]]
                }
            })
            .collect::<Vec<_>>();
        Ok(Some(frames))
    }
    fn skip(&mut self, frames: u64) -> AudioResult<()> {
        let mut left = frames;
        while left > 0 {
            let take = usize::try_from(left.min(STREAM_CHUNK_FRAMES as u64))
                .unwrap_or(STREAM_CHUNK_FRAMES);
            let Some(chunk) = self.next_chunk(take)? else {
                return Err(AudioError::Decode(
                    "stream loop start is beyond the decoded stream".into(),
                ));
            };
            left = left.saturating_sub(chunk.len() as u64);
        }
        Ok(())
    }
}

pub(crate) struct StreamReader {
    receiver: Receiver<Result<Vec<[f32; 2]>, AudioError>>,
    /// Decoded frames that are still needed, starting at frame `base`.
    frames: Vec<[f32; 2]>,
    base: u64,
    channels: u16,
    sample_rate: u32,
    done: bool,
    error: Option<String>,
}
/// Frames that a voice can read now, from [`StreamReader::window`].
pub(crate) struct StreamWindow<'a> {
    /// Decoded frames.
    pub(crate) frames: &'a [[f32; 2]],
    /// Source frame of `frames[0]`.
    pub(crate) base: u64,
    /// No more frames will come.
    pub(crate) done: bool,
}
impl StreamReader {
    pub(crate) fn sample_rate(&self) -> u32 {
        self.sample_rate
    }
    /// Source channels. A mono stream decodes to two equal channels.
    pub(crate) fn channels(&self) -> u16 {
        self.channels
    }
    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    /// The decoded frames around source frame `index`, after receiving what
    /// the decoder has ready until the window reaches `end`.
    pub(crate) fn window(&mut self, index: u64, end: u64) -> StreamWindow<'_> {
        while self.base + (self.frames.len() as u64) < end && !self.done {
            match self.receiver.try_recv() {
                Ok(Ok(frames)) => {
                    // Drop what was played first, keeping the frame before
                    // `index` for interpolation, so the reserved buffer is
                    // never outgrown in ordinary playback.
                    let played = index.saturating_sub(self.base + 1);
                    let played = (played as usize).min(self.frames.len());
                    if played >= STREAM_CHUNK_FRAMES {
                        self.frames.drain(..played);
                        self.base += played as u64;
                    }
                    self.frames.extend_from_slice(&frames);
                }
                Ok(Err(error)) => {
                    self.error = Some(error.to_string());
                    self.done = true;
                }
                Err(crossbeam_channel::TryRecvError::Empty) => break,
                Err(crossbeam_channel::TryRecvError::Disconnected) => self.done = true,
            }
        }
        StreamWindow {
            frames: &self.frames,
            base: self.base,
            done: self.done,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mixer::LoopRegion;
    use std::time::Duration;

    #[test]
    fn a_loop_that_starts_at_the_end_plays_the_stream_once() {
        const TONE: &[u8] = include_bytes!("../test-data/tone.ogg");
        let channels = StreamSource::from_bytes(TONE, "tone").unwrap().channels();
        let play = |looping| {
            let (sender, receiver) = crossbeam_channel::bounded(STREAM_QUEUE_DEPTH);
            std::thread::spawn(move || {
                let input = Input::Memory(TONE.into());
                stream_worker(input, AudioFormat::Ogg, looping, channels, sender);
            });
            let mut frames = 0;
            loop {
                match receiver.recv_timeout(Duration::from_secs(10)) {
                    Ok(chunk) => frames += chunk.unwrap().len() as u64,
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return frames,
                    Err(error) => panic!("the decoder never ends: {error}"),
                }
            }
        };
        let frames = play(LoopMode::None);
        assert!(frames > 0);
        let end = LoopRegion::new(frames, frames + 1).unwrap();
        assert_eq!(play(LoopMode::Region(end)), frames);
    }
}
