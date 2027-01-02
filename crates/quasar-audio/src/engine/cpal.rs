//! Output through CPAL.

use super::{AudioBackend, DeviceInfo, EngineConfig, Opened, Playing, Shared, Start};
use crate::error::{AudioError, AudioResult};
use crate::layout::{ChannelLayout, MAX_OUTPUT_CHANNELS};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::Arc;

/// Frames mixed before they are converted to the device's format.
const CONVERT_FRAMES: usize = 256;

fn device_error(error: impl std::fmt::Display) -> AudioError {
    AudioError::Device(error.to_string())
}

pub(super) fn devices() -> AudioResult<Vec<DeviceInfo>> {
    let host = cpal::default_host();
    let default = host
        .default_output_device()
        .and_then(|device| device.name().ok());
    host.output_devices()
        .map_err(device_error)?
        .map(|device| {
            let name = device.name().map_err(device_error)?;
            Ok(info(name, default.as_deref()))
        })
        .collect()
}

pub(super) fn default_device() -> Option<DeviceInfo> {
    let name = cpal::default_host().default_output_device()?.name().ok()?;
    Some(info(name.clone(), Some(&name)))
}

fn info(name: String, default: Option<&str>) -> DeviceInfo {
    DeviceInfo {
        is_default: default == Some(name.as_str()),
        id: name.clone(),
        name,
    }
}

pub(super) fn open(
    device_name: Option<&str>,
    start: &Start<'_>,
) -> AudioResult<(cpal::Stream, Arc<Shared>)> {
    let host = cpal::default_host();
    let default = host.default_output_device();
    let default_name = default.as_ref().and_then(|device| device.name().ok());
    let device = match device_name {
        Some(name) => host
            .output_devices()
            .map_err(device_error)?
            .find(|device| device.name().ok().as_deref() == Some(name))
            .ok_or(AudioError::NotFound)?,
        None => default.ok_or(AudioError::NoDevice)?,
    };
    let (stream_config, sample_format) = select_config(&device, start.config)?;
    let (playing, shared) = start.begin(Opened {
        backend: AudioBackend::Cpal,
        device: info(device.name().unwrap_or_default(), default_name.as_deref()),
        sample_rate: stream_config.sample_rate.0,
        channels: stream_config.channels,
        buffer_frames: match stream_config.buffer_size {
            cpal::BufferSize::Fixed(frames) => Some(frames),
            cpal::BufferSize::Default => None,
        },
    })?;
    // One stream builder per CPAL sample format; `playing` moves into the
    // callback of whichever arm runs.
    macro_rules! build {
        ($sample:ty) => {
            build_stream::<$sample>(&device, &stream_config, playing, shared.clone())?
        };
    }
    let stream = match sample_format {
        cpal::SampleFormat::F32 => build!(f32),
        cpal::SampleFormat::I16 => build!(i16),
        cpal::SampleFormat::U16 => build!(u16),
        cpal::SampleFormat::I32 => build!(i32),
        cpal::SampleFormat::U32 => build!(u32),
        cpal::SampleFormat::I8 => build!(i8),
        cpal::SampleFormat::U8 => build!(u8),
        cpal::SampleFormat::F64 => build!(f64),
        other => {
            return Err(AudioError::Unsupported(format!(
                "CPAL sample format {other:?}"
            )));
        }
    };
    stream.play().map_err(device_error)?;
    Ok((stream, shared))
}

fn select_config(
    device: &cpal::Device,
    config: &EngineConfig,
) -> AudioResult<(cpal::StreamConfig, cpal::SampleFormat)> {
    let default = device.default_output_config().map_err(device_error)?;
    let channels = config.channels.unwrap_or_else(|| {
        // A layout the mixer does not have plays as stereo.
        ChannelLayout::from_channels(default.channels()).map_or(2, |_| default.channels())
    });
    let rate = config.sample_rate.unwrap_or(default.sample_rate().0);
    let supported = if default.channels() == channels
        && default.sample_rate().0 == rate
        && is_supported_format(default.sample_format())
    {
        default
    } else {
        device
            .supported_output_configs()
            .map_err(device_error)?
            .find(|range| {
                range.channels() == channels
                    && range.min_sample_rate().0 <= rate
                    && rate <= range.max_sample_rate().0
                    && is_supported_format(range.sample_format())
            })
            .map(|range| range.with_sample_rate(cpal::SampleRate(rate)))
            .ok_or_else(|| {
                AudioError::Unsupported(format!(
                    "no output configuration for {channels} channels at {rate} Hz"
                ))
            })?
    };
    let sample_format = supported.sample_format();
    let mut stream_config: cpal::StreamConfig = supported.config();
    if let Some(frames) = config.buffer_frames {
        stream_config.buffer_size = cpal::BufferSize::Fixed(frames);
    }
    Ok((stream_config, sample_format))
}

fn is_supported_format(format: cpal::SampleFormat) -> bool {
    matches!(
        format,
        cpal::SampleFormat::F32
            | cpal::SampleFormat::I16
            | cpal::SampleFormat::U16
            | cpal::SampleFormat::I32
            | cpal::SampleFormat::U32
            | cpal::SampleFormat::I8
            | cpal::SampleFormat::U8
            | cpal::SampleFormat::F64
    )
}

/// The mixer's channel for each of the device's. ALSA puts the back speakers
/// before the centre; the other systems use the mixer's order.
fn channel_order(alsa: bool) -> [usize; MAX_OUTPUT_CHANNELS] {
    if alsa {
        [0, 1, 4, 5, 2, 3, 6, 7]
    } else {
        [0, 1, 2, 3, 4, 5, 6, 7]
    }
}

fn build_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut playing: Playing,
    shared: Arc<Shared>,
) -> AudioResult<cpal::Stream>
where
    T: cpal::Sample + cpal::SizedSample + cpal::FromSample<f32> + 'static,
{
    let channels = config.channels as usize;
    let alsa = cfg!(any(target_os = "linux", target_os = "freebsd"));
    let order = channel_order(alsa && channels > 4);
    let mut mixed = vec![0.0f32; CONVERT_FRAMES * channels];
    device
        .build_output_stream::<T, _, _>(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                playing.begin(data.len() / channels);
                for data in data.chunks_mut(mixed.len()) {
                    let whole = data.len() / channels * channels;
                    let (data, rest) = data.split_at_mut(whole);
                    let mixed = &mut mixed[..whole];
                    playing.render(mixed);
                    for (output, frame) in data
                        .chunks_exact_mut(channels)
                        .zip(mixed.chunks_exact(channels))
                    {
                        for (output, channel) in output.iter_mut().zip(order) {
                            *output = T::from_sample(frame[channel]);
                        }
                    }
                    rest.fill(T::from_sample(0.0));
                }
                playing.end();
            },
            move |error: cpal::StreamError| shared.lose_device(error.to_string()),
            None,
        )
        .map_err(device_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alsa_gets_the_back_speakers_before_the_centre() {
        // FL FR C LFE BL BR SL SR becomes FL FR BL BR C LFE SL SR.
        let frame = ["FL", "FR", "C", "LFE", "BL", "BR", "SL", "SR"];
        let alsa = channel_order(true).map(|channel| frame[channel]);
        assert_eq!(alsa, ["FL", "FR", "BL", "BR", "C", "LFE", "SL", "SR"]);
        assert_eq!(channel_order(false).map(|channel| frame[channel]), frame);
    }
}
