//! Output channel layouts and the panner that places a source on them.

use crate::error::{AudioError, AudioResult};
use crate::spatial::{Listener, cross, dot, length, normalize, scale, subtract};

/// Most output channels a mixer can have (7.1).
pub const MAX_OUTPUT_CHANNELS: usize = 8;

/// The speakers of an output, in the order of their samples in a frame
/// (the order WAV files use).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ChannelLayout {
    /// One channel.
    Mono,
    /// Front left, front right (the default).
    #[default]
    Stereo,
    /// Front left, front right, back left, back right.
    Quad,
    /// Front left, front right, centre, LFE, back left, back right.
    Surround51,
    /// Front left, front right, centre, LFE, back left, back right, side
    /// left, side right.
    Surround71,
}

/// One speaker of the panner's ring: its channel, and its angle in radians
/// clockwise from the front.
type Speaker = (usize, f32);

const fn degrees(value: f32) -> f32 {
    value * std::f32::consts::PI / 180.0
}

// Speakers in clockwise order, starting at the back left.
const QUAD: [Speaker; 4] = [
    (2, degrees(-135.0)),
    (0, degrees(-45.0)),
    (1, degrees(45.0)),
    (3, degrees(135.0)),
];
const SURROUND_51: [Speaker; 5] = [
    (4, degrees(-110.0)),
    (0, degrees(-30.0)),
    (2, 0.0),
    (1, degrees(30.0)),
    (5, degrees(110.0)),
];
const SURROUND_71: [Speaker; 7] = [
    (4, degrees(-150.0)),
    (6, degrees(-90.0)),
    (0, degrees(-30.0)),
    (2, 0.0),
    (1, degrees(30.0)),
    (7, degrees(90.0)),
    (5, degrees(150.0)),
];

impl ChannelLayout {
    /// The layout with `channels` channels: 1, 2, 4, 6 or 8.
    pub fn from_channels(channels: u16) -> Option<Self> {
        Some(match channels {
            1 => Self::Mono,
            2 => Self::Stereo,
            4 => Self::Quad,
            6 => Self::Surround51,
            8 => Self::Surround71,
            _ => return None,
        })
    }
    /// Samples per frame.
    pub fn channels(self) -> usize {
        match self {
            Self::Mono => 1,
            Self::Stereo => 2,
            Self::Quad => 4,
            Self::Surround51 => 6,
            Self::Surround71 => 8,
        }
    }
    /// The low-frequency channel, which positioned sounds leave silent.
    pub fn lfe(self) -> Option<usize> {
        matches!(self, Self::Surround51 | Self::Surround71).then_some(3)
    }
    /// Whether the layout has speakers behind the listener.
    pub fn is_surround(self) -> bool {
        self.channels() > 2
    }
    pub(crate) fn require(channels: u16) -> AudioResult<Self> {
        Self::from_channels(channels).ok_or_else(|| {
            AudioError::Unsupported(format!(
                "{channels} output channels; use 1, 2, 4 (quad), 6 (5.1) or 8 (7.1)"
            ))
        })
    }
    fn ring(self) -> &'static [Speaker] {
        match self {
            Self::Quad => &QUAD,
            Self::Surround51 => &SURROUND_51,
            Self::Surround71 => &SURROUND_71,
            Self::Mono | Self::Stereo => &[],
        }
    }

    /// The built-in surround panner: writes a gain per channel for a sound
    /// at `emitter`, without distance gain. The two speakers around the
    /// sound's direction share it at constant power, and a sound above,
    /// below or at the listener spreads over every speaker. `strength`
    /// (`0..=1`) narrows that: at 0 the sound comes from everywhere. A
    /// negative strength swaps left and right.
    ///
    /// Use it from [`SpatialModel::speaker_gains`] to combine a game's own
    /// distance rule with it. Returns false, leaving `gains` alone, for
    /// mono and stereo, which use [`PanLaw`] instead.
    ///
    /// [`SpatialModel::speaker_gains`]: crate::SpatialModel::speaker_gains
    /// [`PanLaw`]: crate::PanLaw
    pub fn pan(
        self,
        listener: &Listener,
        emitter: [f32; 3],
        strength: f32,
        gains: &mut [f32],
    ) -> bool {
        self.pan_turned(listener, emitter, strength, 0.0, gains)
    }

    /// [`pan`](Self::pan) with the direction turned `turn` radians
    /// clockwise.
    pub(crate) fn pan_turned(
        self,
        listener: &Listener,
        emitter: [f32; 3],
        strength: f32,
        turn: f32,
        gains: &mut [f32],
    ) -> bool {
        let ring = self.ring();
        if ring.is_empty() || gains.len() < self.channels() {
            return false;
        }
        gains.fill(0.0);
        let [right, _, front] = local_direction(listener, emitter);
        let strength = if strength.is_finite() {
            strength.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        // How far the sound is from straight above, below or at the
        // listener, where it has no direction on the ring.
        let focus = right.hypot(front).min(1.0) * strength.abs();
        let azimuth = (right * strength.signum()).atan2(front) + turn;
        let spread = (1.0 - focus) / ring.len() as f32;
        for &(channel, _) in ring {
            gains[channel] = spread;
        }
        let (a, b, t) = neighbours(ring, azimuth);
        let (sin, cos) = (t * std::f32::consts::FRAC_PI_2).sin_cos();
        gains[a] += focus * cos * cos;
        gains[b] += focus * sin * sin;
        for &(channel, _) in ring {
            gains[channel] = gains[channel].sqrt();
        }
        true
    }
}

/// The speakers on either side of `azimuth` and how far it is from the first
/// to the second.
fn neighbours(ring: &[Speaker], azimuth: f32) -> (usize, usize, f32) {
    let turn = std::f32::consts::TAU;
    for (index, &(channel, angle)) in ring.iter().enumerate() {
        let (next, next_angle) = ring[(index + 1) % ring.len()];
        let span = (next_angle - angle).rem_euclid(turn);
        let offset = (azimuth - angle).rem_euclid(turn);
        if offset <= span {
            return (channel, next, offset / span);
        }
    }
    (ring[0].0, ring[0].0, 0.0)
}

/// The unit direction from the listener to `emitter` as right, up and front
/// parts, or zeros at the listener.
pub(crate) fn local_direction(listener: &Listener, emitter: [f32; 3]) -> [f32; 3] {
    let delta = subtract(emitter, listener.position);
    let distance = length(delta);
    let (Some(front), Some(right)) = (normalize(listener.forward), normalize(listener.right()))
    else {
        return [0.0; 3];
    };
    if !distance.is_finite() || distance <= f32::EPSILON {
        return [0.0; 3];
    }
    let direction = scale(delta, 1.0 / distance);
    [
        dot(direction, right),
        dot(direction, cross(right, front)),
        dot(direction, front),
    ]
}
