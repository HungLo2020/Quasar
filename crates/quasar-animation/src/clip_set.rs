//! Clips in a file that people can write ([`ClipSet`]).
use crate::error::finite;
use crate::{
    AnimationError, AnimationResult, Clip, Ease, Interpolation, Keyframe, Marker, Track, Value,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Named clips, as a file has them:
///
/// ```
/// let door = r#"{
///   "open": {
///     "duration": 1.5,
///     "tracks": {
///       "Transform.rotation": {"smooth": true, "keys": [[0, [0, 0, 0]], [1.5, [0, 110, 0]]]},
///       "lamp:Light.intensity": {"keys": [[0, 0], [0.5, 3]]}
///     },
///     "markers": [{"time": 0.1, "name": "creak"}]
///   }
/// }"#;
/// let door: quasar_animation::ClipSet = serde_json::from_str(door)?;
/// let halfway = door.get("open").unwrap().sample(0.25);
/// assert_eq!(halfway.f32("lamp:Light.intensity"), Some(1.5));
/// # Ok::<(), serde_json::Error>(())
/// ```
///
/// A value is a number, `true` or `false`, or two to four numbers. Four
/// numbers for a property whose name ends with `rotation` are a quaternion,
/// and three are degrees around X, Y and Z, which can go round more than
/// once.
///
/// Values go in a straight line from key to key. With `"smooth": true` they
/// start and stop gently at every key, with `"cubic": true` they run through
/// the keys in a curve, and with `"step": true` they stay until the next one.
/// A third part of a key says how it goes on from this one alone: `"step"`,
/// `"linear"`, `"smooth"` or the four numbers of an [`Ease::Curve`], as in
/// `[0.5, [0, 90, 0], [0.3, 0, 0.4, 1.6]]`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Lines", into = "Lines")]
pub struct ClipSet {
    clips: BTreeMap<String, Clip>,
}

impl ClipSet {
    /// Clips by their own names; the last of several with the same one.
    pub fn new(clips: impl IntoIterator<Item = Clip>) -> Self {
        let named = clips.into_iter().map(|c| (c.name().to_owned(), c));
        Self {
            clips: named.collect(),
        }
    }

    /// The clip called `name`, or the first one by name when it is empty.
    pub fn get(&self, name: &str) -> Option<&Clip> {
        if name.is_empty() {
            return self.clips.values().next();
        }
        self.clips.get(name)
    }

    /// All of them, by name.
    pub fn iter(&self) -> impl Iterator<Item = &Clip> {
        self.clips.values()
    }

    /// Adds a clip, or puts it in the place of the one with its name.
    pub fn insert(&mut self, clip: Clip) {
        self.clips.insert(clip.name().to_owned(), clip);
    }

    pub fn remove(&mut self, name: &str) -> Option<Clip> {
        self.clips.remove(name)
    }
}

type Lines = BTreeMap<String, ClipLines>;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipLines {
    /// The last key or marker, if it isn't there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    duration: Option<f32>,
    #[serde(default)]
    tracks: BTreeMap<String, TrackLines>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    markers: Vec<Marker>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TrackLines {
    #[serde(default, skip_serializing_if = "is_false")]
    smooth: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    step: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    cubic: bool,
    keys: Vec<KeyLine>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(untagged)]
enum KeyLine {
    Plain(f32, KeyValue),
    Eased(f32, KeyValue, Ease),
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(untagged)]
enum KeyValue {
    Bool(bool),
    Number(f32),
    Two([f32; 2]),
    Three([f32; 3]),
    Four([f32; 4]),
}

fn clip(name: String, lines: ClipLines) -> AnimationResult<Clip> {
    let mut tracks = Vec::with_capacity(lines.tracks.len());
    let mut end = 0.0f32;
    for (property, track) in lines.tracks {
        let turns = property.ends_with("rotation");
        let mut only_steps = track.step;
        let mut eases = Vec::new();
        let mut key = |(at, line)| {
            let (time, value) = match line {
                KeyLine::Plain(time, value) => (time, value),
                KeyLine::Eased(time, value, ease) => {
                    eases.push((at, ease));
                    (time, value)
                }
            };
            let value = match value {
                KeyValue::Bool(value) => {
                    only_steps = true;
                    Value::Bool(value)
                }
                KeyValue::Number(value) => Value::Float(value),
                KeyValue::Two(value) => Value::Vec2(value),
                KeyValue::Three(value) => Value::Vec3(value),
                KeyValue::Four(value) if turns => Value::Quat(value),
                KeyValue::Four(value) => Value::Vec4(value),
            };
            Keyframe::new(time, value)
        };
        let keys: Vec<Keyframe> = track.keys.into_iter().enumerate().map(&mut key).collect();
        end = keys.iter().fold(end, |end, k| end.max(k.time));
        let interpolation = match (only_steps, track.smooth, track.cubic) {
            (true, ..) => Interpolation::Step,
            (_, true, _) => Interpolation::Smooth,
            (.., true) => Interpolation::Cubic,
            _ => Interpolation::Linear,
        };
        let mut track = Track::new(property, interpolation, keys)?;
        for (key, ease) in eases {
            track = track.with_ease(key, ease)?;
        }
        tracks.push(track);
    }
    end = lines.markers.iter().fold(end, |end, m| end.max(m.time));
    let duration = finite(lines.duration.unwrap_or(end))?;
    // One that only sets values still takes a moment.
    let duration = match lines.duration {
        None if duration == 0.0 => 1e-3,
        _ => duration,
    };
    Clip::new(name, duration, tracks, lines.markers)
}

impl TryFrom<Lines> for ClipSet {
    type Error = AnimationError;

    fn try_from(lines: Lines) -> AnimationResult<Self> {
        let clips = lines.into_iter().map(|(name, lines)| {
            let clip = clip(name.clone(), lines);
            clip.map_err(|e| AnimationError::Adapter(format!("clip {name:?}: {e}")))
        });
        Ok(Self::new(clips.collect::<AnimationResult<Vec<_>>>()?))
    }
}

impl From<ClipSet> for Lines {
    fn from(set: ClipSet) -> Self {
        let track = |track: &Track| {
            let key = |(at, k): (usize, &Keyframe)| {
                let value = match k.value {
                    Value::Bool(value) => KeyValue::Bool(value),
                    Value::Float(value) => KeyValue::Number(value),
                    Value::U32(value) => KeyValue::Number(value as f32),
                    Value::Vec2(value) => KeyValue::Two(value),
                    Value::Vec3(value) => KeyValue::Three(value),
                    Value::Vec4(value) | Value::Quat(value) => KeyValue::Four(value),
                };
                match track.ease(at) {
                    Some(ease) => KeyLine::Eased(k.time, value, ease),
                    None => KeyLine::Plain(k.time, value),
                }
            };
            let is_bool = matches!(track.keyframes()[0].value, Value::Bool(_));
            TrackLines {
                smooth: track.interpolation() == Interpolation::Smooth,
                step: track.interpolation() == Interpolation::Step && !is_bool,
                cubic: track.interpolation() == Interpolation::Cubic,
                keys: track.keyframes().iter().enumerate().map(key).collect(),
            }
        };
        let clip = |clip: Clip| {
            let tracks = clip.tracks().iter();
            let lines = ClipLines {
                duration: Some(clip.duration()),
                tracks: tracks.map(|t| (t.property().into(), track(t))).collect(),
                markers: clip.markers().to_vec(),
            };
            (clip.name().to_owned(), lines)
        };
        set.clips.into_values().map(clip).collect()
    }
}
