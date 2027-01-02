//! Output that nobody hears, at the pace of a device.

use super::{AudioBackend, DeviceInfo, Opened, Playing, Shared, Start};
use crate::error::AudioResult;
use crossbeam_channel::{Receiver, RecvTimeoutError};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// Used when the configuration leaves them open.
const SAMPLE_RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
/// Blocks per second unless `buffer_frames` is set.
const BLOCKS_PER_SECOND: u32 = 100;
/// Frames mixed at once.
const MIX_FRAMES: usize = 256;
/// How far it may fall behind and still catch up. After a longer stall (a
/// suspended machine) time is skipped, as on a device.
const CATCH_UP: Duration = Duration::from_millis(200);

pub(super) fn device() -> DeviceInfo {
    DeviceInfo {
        name: "Silent".into(),
        id: "silent".into(),
        is_default: true,
    }
}

pub(super) fn open(start: &Start<'_>) -> AudioResult<(Playing, Arc<Shared>)> {
    let sample_rate = start.config.sample_rate.unwrap_or(SAMPLE_RATE);
    start.begin(Opened {
        backend: AudioBackend::Silent,
        device: device(),
        sample_rate,
        channels: start.config.channels.unwrap_or(CHANNELS),
        buffer_frames: Some(
            start
                .config
                .buffer_frames
                .unwrap_or((sample_rate / BLOCKS_PER_SECOND).max(1)),
        ),
    })
}

/// Mixes one block after another in real time until `shutdown`.
pub(super) fn run(mut playing: Playing, shutdown: &Receiver<()>) {
    let shared = playing.shared.clone();
    let frames = shared.buffer_frames.unwrap_or(1) as usize;
    let mut mixed = vec![0.0; MIX_FRAMES * usize::from(shared.channels)];
    // Counting frames from a fixed start adds up no rounding errors.
    let mut start = Instant::now();
    let mut played = 0u64;
    loop {
        playing.begin(frames);
        let mut left = frames;
        while left > 0 {
            let now = left.min(MIX_FRAMES);
            playing.render(&mut mixed[..now * usize::from(shared.channels)]);
            left -= now;
        }
        playing.end();
        played += frames as u64;
        let due = start + time_of(played, shared.sample_rate);
        let now = Instant::now();
        if now > due + CATCH_UP {
            (start, played) = (now, 0);
        }
        match shutdown.recv_timeout(due.saturating_duration_since(now)) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn time_of(frames: u64, sample_rate: u32) -> Duration {
    let rate = u64::from(sample_rate);
    let nanos = frames % rate * 1_000_000_000 / rate;
    Duration::from_secs(frames / rate) + Duration::from_nanos(nanos)
}
