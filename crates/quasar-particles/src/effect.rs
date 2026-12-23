//! What particles look like and how they move.
use crate::{MOST, MOST_MANY};
use serde::{Deserialize, Serialize};

/// What particles look like and how they move. Pairs of numbers are a least
/// and a most; each particle gets something in between.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ParticleEffect {
    /// How many a second.
    pub rate: f32,
    /// How many at once when it starts.
    pub burst: u32,
    /// How many seconds it goes on; 0 is forever.
    pub duration: f32,
    /// Start again when `duration` is over.
    pub repeat: bool,
    /// Seconds to wait before it starts.
    pub delay: f32,
    /// How many seconds each lives.
    pub life: [f32; 2],
    /// The size of the box they appear in.
    pub area: [f32; 3],
    /// Which way they fly off.
    pub direction: [f32; 3],
    /// How far from `direction` they may go, in degrees: 0 is straight,
    /// 180 every way.
    pub spread: f32,
    /// Units a second.
    pub speed: [f32; 2],
    /// Speeds them up, in units a second each second: `[0, -9.8, 0]` falls.
    pub pull: [f32; 3],
    /// How much of its speed one loses each second.
    pub drag: f32,
    /// How strongly they waver, in units a second.
    pub sway: f32,
    /// How large they are at first and at the end.
    pub size: [f32; 2],
    /// How much larger or smaller than that one may be: 0.5 is by half.
    pub size_varies: f32,
    /// The colors they go through while they live.
    pub colors: Vec<[f32; 4]>,
    /// A PNG in the asset folder; soft round dots without one.
    pub image: String,
    /// Degrees a second they turn. Each starts at any angle unless both
    /// are 0.
    pub spin: [f32; 2],
    /// Makes fast ones long: how many seconds of their way they cover.
    pub stretch: f32,
    /// Add to what is behind them, as light does.
    pub glow: bool,
    /// Move along with the entity after they appeared.
    pub follow: bool,
    /// Stay in the plane of the entity, for 2D games.
    pub flat: bool,
    /// Drawn on the same layer as sprites with this number.
    pub layer: i32,
    /// Let the graphics card move them, for tens of thousands and more. They
    /// are not sorted, so ones that glow or are small look best, and don't
    /// light up a 2D scene.
    pub many: bool,
}

impl Default for ParticleEffect {
    fn default() -> Self {
        Self {
            rate: 20.0,
            burst: 0,
            duration: 0.0,
            repeat: false,
            delay: 0.0,
            life: [0.8, 1.2],
            area: [0.0; 3],
            direction: [0.0, 1.0, 0.0],
            spread: 20.0,
            speed: [1.0, 1.5],
            pull: [0.0; 3],
            drag: 0.0,
            sway: 0.0,
            size: [0.2, 0.0],
            size_varies: 0.0,
            colors: vec![[1.0; 4], [1.0, 1.0, 1.0, 0.0]],
            image: String::new(),
            spin: [0.0; 2],
            stretch: 0.0,
            glow: false,
            follow: false,
            flat: false,
            layer: 0,
            many: false,
        }
    }
}

impl ParticleEffect {
    /// The color after `part` (0 to 1) of a particle's life.
    pub fn color(&self, part: f32) -> [f32; 4] {
        let last = self.colors.len().saturating_sub(1);
        let Some(end) = self.colors.last() else {
            return [1.0; 4];
        };
        let at = part.clamp(0.0, 1.0) * last as f32;
        let i = at as usize;
        match self.colors.get(i..i + 2) {
            Some([a, b]) => std::array::from_fn(|c| a[c] + (b[c] - a[c]) * (at - i as f32)),
            _ => *end,
        }
    }

    /// How long one lives at most.
    pub fn longest_life(&self) -> f32 {
        self.life[0].max(self.life[1]).max(0.0)
    }

    /// About how many there are at once, at most.
    pub fn most(&self) -> usize {
        let limit = if self.many { MOST_MANY } else { MOST };
        let life = self.longest_life();
        let bursts = if self.repeat && self.duration > 0.0 {
            (life / self.duration).ceil().max(1.0)
        } else {
            1.0
        };
        let most = self.rate.max(0.0) * life + self.burst as f32 * bursts;
        (most.ceil() as usize).clamp(1, limit)
    }

    /// How many seconds until its last particle is gone, or `None` when it
    /// goes on forever.
    pub fn length(&self) -> Option<f32> {
        if self.rate > 0.0 && self.duration <= 0.0 || self.repeat {
            return None;
        }
        let lets_out = if self.rate > 0.0 { self.duration } else { 0.0 };
        Some(self.delay.max(0.0) + lets_out + self.longest_life())
    }
}

/// Reads an effect file: one effect or a list of them, as JSON.
pub fn read_effects(json: &str) -> Result<Vec<ParticleEffect>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let effects = if value.is_array() {
        serde_json::from_value(value)
    } else {
        serde_json::from_value(value).map(|effect| vec![effect])
    };
    effects.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_follow_one_another() {
        let effect = ParticleEffect {
            colors: vec![[1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0], [0.0; 4]],
            ..Default::default()
        };
        assert_eq!(effect.color(0.0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(effect.color(0.25), [0.5, 0.5, 0.0, 1.0]);
        assert_eq!(effect.color(0.5), [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(effect.color(1.0), [0.0; 4]);
        let none = ParticleEffect {
            colors: Vec::new(),
            ..Default::default()
        };
        assert_eq!(none.color(0.5), [1.0; 4]);
    }

    #[test]
    fn only_some_effects_end() {
        let burst = ParticleEffect {
            rate: 0.0,
            burst: 10,
            delay: 0.5,
            life: [1.0, 2.0],
            ..Default::default()
        };
        assert_eq!(burst.length(), Some(2.5));
        assert_eq!(ParticleEffect::default().length(), None);
        let rate = ParticleEffect {
            duration: 3.0,
            life: [1.0; 2],
            ..Default::default()
        };
        assert_eq!(rate.length(), Some(4.0));
    }
}
