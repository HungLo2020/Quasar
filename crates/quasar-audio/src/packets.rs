//! Compressed sound, decoded piece by piece. Whole clips and streams both read
//! it through [`open`].
use crate::decode::AudioFormat;
use crate::error::{AudioError, AudioResult};
use lewton::{inside_ogg::OggStreamReader, samples::InterleavedSamples};
use std::io::{Read, Seek};

/// What a sound is read from.
pub(crate) trait Source: Read + Seek + Send + Sync {}
impl<T: Read + Seek + Send + Sync> Source for T {}

/// A decoder of one sound.
pub(crate) trait Packets {
    fn channels(&self) -> u16;
    fn sample_rate(&self) -> u32;
    /// Adds the next interleaved samples to `out`, possibly none; `false` at
    /// the end.
    fn next(&mut self, out: &mut Vec<f32>) -> AudioResult<bool>;
}

pub(crate) fn open(format: AudioFormat, input: Box<dyn Source>) -> AudioResult<Box<dyn Packets>> {
    if !format.is_enabled() {
        return Err(AudioError::Unsupported(format!(
            "{format:?} needs the feature `{}` of quasar-audio",
            format!("{format:?}").to_lowercase()
        )));
    }
    match format {
        AudioFormat::Wav => Err(AudioError::Unsupported("WAV is read whole".into())),
        AudioFormat::Ogg => Ok(Box::new(Vorbis(OggStreamReader::new(input)?))),
        #[cfg(any(feature = "mp3", feature = "flac", feature = "aac"))]
        AudioFormat::Mp3 | AudioFormat::Flac | AudioFormat::Aac => {
            Ok(Box::new(tracks::Track::open(input)?))
        }
        #[cfg(not(any(feature = "mp3", feature = "flac", feature = "aac")))]
        _ => unreachable!("checked above"),
    }
}

struct Vorbis(OggStreamReader<Box<dyn Source>>);

impl Packets for Vorbis {
    fn channels(&self) -> u16 {
        self.0.ident_hdr.audio_channels.into()
    }
    fn sample_rate(&self) -> u32 {
        self.0.ident_hdr.audio_sample_rate
    }
    fn next(&mut self, out: &mut Vec<f32>) -> AudioResult<bool> {
        let packet = self
            .0
            .read_dec_packet_generic::<InterleavedSamples<f32>>()?;
        if let Some(packet) = &packet {
            out.extend_from_slice(&packet.samples);
        }
        Ok(packet.is_some())
    }
}

#[cfg(any(feature = "mp3", feature = "flac", feature = "aac"))]
mod tracks {
    use super::*;
    use std::io::{self, SeekFrom};
    use symphonia::core::{
        codecs::audio::{AudioDecoder, AudioDecoderOptions},
        errors::Error,
        formats::{FormatReader, TrackType, probe::Hint},
        io::{MediaSource, MediaSourceStream},
    };

    /// The first audio track of an MP3, FLAC, AAC or MP4 file.
    pub(super) struct Track {
        file: Box<dyn FormatReader>,
        decoder: Box<dyn AudioDecoder>,
        id: u32,
        channels: u16,
        sample_rate: u32,
        /// Samples decoded to learn the format.
        first: Vec<f32>,
    }

    struct Input {
        source: Box<dyn Source>,
        len: u64,
    }
    impl Read for Input {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.source.read(buffer)
        }
    }
    impl Seek for Input {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.source.seek(to)
        }
    }
    impl MediaSource for Input {
        fn is_seekable(&self) -> bool {
            true
        }
        fn byte_len(&self) -> Option<u64> {
            Some(self.len)
        }
    }

    fn bad(error: Error) -> AudioError {
        match error {
            Error::Unsupported(what) => AudioError::Unsupported(what.into()),
            error => AudioError::Decode(error.to_string()),
        }
    }

    impl Track {
        pub(super) fn open(mut source: Box<dyn Source>) -> AudioResult<Self> {
            let len = source.seek(SeekFrom::End(0))?;
            source.seek(SeekFrom::Start(0))?;
            let input = MediaSourceStream::new(Box::new(Input { source, len }), Default::default());
            let file = symphonia::default::get_probe()
                .probe(&Hint::new(), input, Default::default(), Default::default())
                .map_err(bad)?;
            let track = file
                .default_track(TrackType::Audio)
                .ok_or_else(|| AudioError::Decode("the file has no sound".into()))?;
            let id = track.id;
            let codec = track
                .codec_params
                .as_ref()
                .and_then(|codec| codec.audio())
                .ok_or_else(|| AudioError::Unsupported("an unknown codec".into()))?;
            let decoder = symphonia::default::get_codecs()
                .make_audio_decoder(codec, &AudioDecoderOptions::default())
                .map_err(bad)?;
            let mut track = Self {
                file,
                decoder,
                id,
                channels: 0,
                sample_rate: 0,
                first: Vec::new(),
            };
            // The header can be silent about the channels, or wrong.
            let mut first = Vec::new();
            while first.is_empty() && track.next(&mut first)? {}
            if first.is_empty() {
                return Err(AudioError::Decode("the file has no sound".into()));
            }
            track.first = first;
            Ok(track)
        }
    }

    impl Packets for Track {
        fn channels(&self) -> u16 {
            self.channels
        }
        fn sample_rate(&self) -> u32 {
            self.sample_rate
        }
        fn next(&mut self, out: &mut Vec<f32>) -> AudioResult<bool> {
            if !self.first.is_empty() {
                out.append(&mut self.first);
                return Ok(true);
            }
            let Some(packet) = self.file.next_packet().map_err(bad)? else {
                return Ok(false);
            };
            if packet.track_id != self.id {
                return Ok(true);
            }
            let sound = self.decoder.decode(&packet).map_err(bad)?;
            let rate = sound.spec().rate();
            let channels = u16::try_from(sound.spec().channels().count()).unwrap_or(u16::MAX);
            if self.channels == 0 {
                (self.channels, self.sample_rate) = (channels, rate);
            } else if (self.channels, self.sample_rate) != (channels, rate) {
                return Err(AudioError::Unsupported(
                    "sound that changes its channels or rate on the way".into(),
                ));
            }
            let start = out.len();
            out.resize(start + sound.samples_interleaved(), 0.0);
            sound.copy_to_slice_interleaved(&mut out[start..]);
            Ok(true)
        }
    }
}
