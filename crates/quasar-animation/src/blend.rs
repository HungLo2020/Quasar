//! Clips that play at once, mixed by parameters ([`Blend`]).
use crate::Parameters;

/// A mix of clips that parameters decide: from standing over walking to
/// running along the `speed`, or steps to every side along two of them.
///
/// ```
/// use quasar_animation::{Blend, Mix, Parameters};
///
/// let walking = Blend::new(["speed"])
///     .with([0.0], "Idle")
///     .with([1.5], "Walk")
///     .with([5.0], "Run");
/// let mut parameters = Parameters::default();
/// parameters.set("speed", 0.75);
/// let mix = Mix::new(&walking, &parameters, |_| Some(1.0));
/// let weights: Vec<_> = mix.parts().iter().map(|p| (p.clip(), p.weight())).collect();
/// assert_eq!(weights, [("Idle", 0.5), ("Walk", 0.5), ("Run", 0.0)]);
/// ```
///
/// Each point has a place along the parameters. At its place it plays alone,
/// between points they mix, and beyond the outermost ones those go on. The
/// clips play in step: all are at the same part of their length, which fits
/// walking and running if both start with the same foot.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct Blend {
    /// The parameters it goes along, mostly one or two. One that isn't set
    /// is 0, and one that is true is 1.
    pub along: Vec<String>,
    pub points: Vec<BlendPoint>,
}

/// What plays at one place of a [`Blend`].
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BlendPoint {
    /// The place: a number for each parameter in [`Blend::along`]. Missing
    /// ones are 0.
    pub at: Vec<f32>,
    pub plays: Plays,
    /// How fast its clip was made to play; 2 is twice as fast. Less than 0
    /// plays it backwards.
    #[cfg_attr(feature = "serde", serde(default = "one"))]
    pub speed: f32,
}

#[cfg(feature = "serde")]
fn one() -> f32 {
    1.0
}

/// The clip of a [`BlendPoint`], or another blend.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(untagged))]
pub enum Plays {
    Clip(String),
    Blend(Blend),
}

impl From<&str> for Plays {
    fn from(clip: &str) -> Self {
        Self::Clip(clip.to_owned())
    }
}

impl From<String> for Plays {
    fn from(clip: String) -> Self {
        Self::Clip(clip)
    }
}

impl From<Blend> for Plays {
    fn from(blend: Blend) -> Self {
        Self::Blend(blend)
    }
}

impl BlendPoint {
    /// How much it counts at the place `now` next to `others`, before the
    /// sum is made 1.
    ///
    /// It counts less the further `now` is on the way to another point, and
    /// not at all from there on; the point that takes the most decides. Along
    /// one parameter, that is a straight line between neighbours.
    fn counts(&self, now: &[f32], others: &[&Self]) -> f32 {
        let on = |at: &[f32], i: usize| at.get(i).copied().unwrap_or(0.0);
        others.iter().fold(1.0, |least: f32, other| {
            let (mut way, mut length) = (0.0, 0.0);
            for (i, now) in now.iter().enumerate() {
                let to = on(&other.at, i) - on(&self.at, i);
                way += (now - on(&self.at, i)) * to;
                length += to * to;
            }
            if length <= 0.0 {
                return least; // Itself, or at the same place.
            }
            least.min((1.0 - way / length).clamp(0.0, 1.0))
        })
    }

    fn has_clip(&self, length: &impl Fn(&str) -> Option<f32>) -> bool {
        self.speed.is_finite()
            && self.speed != 0.0
            && match &self.plays {
                Plays::Clip(clip) => length(clip).is_some_and(|l| l > 0.0),
                Plays::Blend(blend) => blend.points.iter().any(|p| p.has_clip(length)),
            }
    }
}

impl Blend {
    /// A blend along `parameters`, without any points.
    pub fn new(parameters: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            along: parameters.into_iter().map(Into::into).collect(),
            points: Vec::new(),
        }
    }

    /// Plays a clip, or another blend, at a place.
    pub fn with(self, at: impl Into<Vec<f32>>, plays: impl Into<Plays>) -> Self {
        self.with_speed(at, plays, 1.0)
    }

    /// The same, faster or slower than the clip was made.
    pub fn with_speed(
        mut self,
        at: impl Into<Vec<f32>>,
        plays: impl Into<Plays>,
        speed: f32,
    ) -> Self {
        self.points.push(BlendPoint {
            at: at.into(),
            plays: plays.into(),
            speed,
        });
        self
    }

    /// The names of all its clips, also those of blends in it.
    pub fn clips(&self) -> Vec<&str> {
        let points = self.points.iter().flat_map(|p| match &p.plays {
            Plays::Clip(clip) => vec![clip.as_str()],
            Plays::Blend(blend) => blend.clips(),
        });
        points.collect()
    }

    /// The first thing that can't work in it.
    pub fn problem(&self) -> Option<String> {
        if self.points.is_empty() {
            return Some("a blend has no points".into());
        }
        self.points.iter().find_map(|p| {
            if p.at.len() > self.along.len() {
                let (at, along) = (&p.at, &self.along);
                return Some(format!("a blend along {along:?} has a point at {at:?}"));
            }
            if !p.at.iter().all(|at| at.is_finite()) || !p.speed.is_finite() || p.speed == 0.0 {
                return Some("a point of a blend has a place or speed that can't be".into());
            }
            match &p.plays {
                Plays::Blend(blend) => blend.problem(),
                Plays::Clip(_) => None,
            }
        })
    }

    fn mix(
        &self,
        parameters: &Parameters,
        length: &impl Fn(&str) -> Option<f32>,
        (weight, speed): (f32, f32),
        add: &mut impl FnMut(&str, f32, f32, f32),
    ) {
        let now = self.along.iter().map(|name| parameters.number(name));
        let now: Vec<f32> = now.collect();
        // What isn't there leaves its place to the others.
        let points = self.points.iter().filter(|p| p.has_clip(length));
        let points: Vec<&BlendPoint> = points.collect();
        let counts = points.iter().map(|p| p.counts(&now, &points));
        let counts: Vec<f32> = counts.collect();
        // The nearest point always counts at least a half.
        let sum = counts.iter().sum::<f32>();
        for (point, counts) in points.iter().zip(counts) {
            let (weight, speed) = (weight * counts / sum, speed * point.speed);
            match &point.plays {
                Plays::Clip(clip) => {
                    add(clip, length(clip).unwrap_or(0.0), speed, weight);
                }
                Plays::Blend(blend) => blend.mix(parameters, length, (weight, speed), add),
            }
        }
    }
}

/// What a [`Blend`] plays with the parameters as they are now. Its parts are
/// always the same and in the same order, also those that don't count.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Mix {
    parts: Vec<MixPart>,
}

/// A clip in a [`Mix`].
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct MixPart {
    clip: String,
    length: f32,
    speed: f32,
    weight: f32,
    /// The weight before the last update.
    #[cfg_attr(feature = "serde", serde(skip))]
    before: f32,
}

impl MixPart {
    pub fn clip(&self) -> &str {
        &self.clip
    }

    /// How long the clip is in seconds.
    pub fn length(&self) -> f32 {
        self.length
    }

    /// How fast the clip was made to play, less than 0 when backwards.
    pub fn speed(&self) -> f32 {
        self.speed
    }

    /// How much of the mix it is, from 0 to 1. All together are 1.
    pub fn weight(&self) -> f32 {
        self.weight
    }

    /// The time in the clip when the mix is at `part` of a round, 0 to 1.
    pub fn time(&self, part: f32) -> f32 {
        self.length * if self.speed < 0.0 { 1.0 - part } else { part }
    }
}

impl Mix {
    /// `length` finds how long a clip is in seconds, and gives nothing for
    /// one that isn't there: the others fill its place.
    pub fn new(
        blend: &Blend,
        parameters: &Parameters,
        length: impl Fn(&str) -> Option<f32>,
    ) -> Self {
        let mut mix = Self::default();
        mix.update(blend, parameters, length);
        mix
    }

    /// Finds the weights again, after parameters have changed.
    pub fn update(
        &mut self,
        blend: &Blend,
        parameters: &Parameters,
        length: impl Fn(&str) -> Option<f32>,
    ) {
        let mut count = 0;
        blend.mix(
            parameters,
            &length,
            (1.0, 1.0),
            &mut |clip, length, speed, weight| {
                match self.parts.get_mut(count) {
                    Some(part) if part.clip == clip => {
                        part.before = part.weight;
                        (part.length, part.speed, part.weight) = (length, speed, weight);
                    }
                    // Another blend than before.
                    _ => {
                        self.parts.truncate(count);
                        self.parts.push(MixPart {
                            clip: clip.to_owned(),
                            length,
                            speed,
                            weight,
                            before: weight,
                        });
                    }
                }
                count += 1;
            },
        );
        self.parts.truncate(count);
    }

    /// Forgets everything.
    pub fn clear(&mut self) {
        self.parts.clear();
    }

    /// Whether there is nothing to play.
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    pub fn parts(&self) -> &[MixPart] {
        &self.parts
    }

    /// How many seconds a round of all its clips takes: more of a slow clip
    /// makes it longer.
    pub fn duration(&self) -> f32 {
        let each = |p: &MixPart| p.weight * p.length / p.speed.abs();
        self.parts.iter().map(each).sum()
    }

    /// The part that counts most; the first of several. Only its events
    /// should be heard, or every step sounds twice.
    pub fn main(&self) -> Option<&MixPart> {
        (self.parts.iter()).reduce(|best, p| if p.weight > best.weight { p } else { best })
    }

    /// Goes back by a part of the last [`update`](Self::update), from 0 (it
    /// stays) to 1, to draw it smoothly between two ticks.
    pub fn go_back(&mut self, part: f32) {
        for p in &mut self.parts {
            p.weight += (p.before - p.weight) * part;
        }
    }
}
