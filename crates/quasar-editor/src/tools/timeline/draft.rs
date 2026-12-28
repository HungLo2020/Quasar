//! A clip being changed, and its text in a file.
use super::TOUCH;
use crate::tools::fields::tidy;
use quasar_animation::{
    Clip, ClipSet, Ease, Interpolation, Keyframe, Marker, Track, Value as AnimValue,
};
use serde_json::{Value, json};

/// A key, and how it goes on if not as its track does.
pub(super) type Key = (Keyframe, Option<Ease>);

/// The keys of a property.
#[derive(Clone, Debug)]
pub(super) struct Keys {
    pub property: String,
    pub interpolation: Interpolation,
    pub keys: Vec<Key>,
}

impl Keys {
    pub fn at(&self, time: f32) -> Option<usize> {
        (self.keys.iter()).position(|(k, _)| (k.time - time).abs() <= TOUCH)
    }

    /// Puts a key in its place, or instead of the one at its time.
    pub fn put(&mut self, key: Key) {
        self.keys
            .retain(|(k, _)| (k.time - key.0.time).abs() > TOUCH);
        let at = (self.keys).partition_point(|(k, _)| k.time < key.0.time);
        self.keys.insert(at, key);
    }

    fn build(self) -> Result<Track, String> {
        let bad = |e: quasar_animation::AnimationError| format!("{}: {e}", self.property);
        let keys = self.keys.iter().map(|(k, _)| *k).collect();
        let mut track = Track::new(self.property.clone(), self.interpolation, keys).map_err(bad)?;
        for (i, (_, ease)) in self.keys.iter().enumerate() {
            if let Some(ease) = ease {
                track = track.with_ease(i, *ease).map_err(bad)?;
            }
        }
        Ok(track)
    }
}

/// A clip in parts that can be wrong for a while.
#[derive(Clone, Debug)]
pub(super) struct Draft {
    pub name: String,
    pub duration: f32,
    pub tracks: Vec<Keys>,
    pub markers: Vec<Marker>,
}

impl Draft {
    pub fn new(name: &str, duration: f32) -> Self {
        Self {
            name: name.to_owned(),
            duration,
            tracks: Vec::new(),
            markers: Vec::new(),
        }
    }

    pub fn of(clip: &Clip) -> Self {
        let keys = |t: &Track| Keys {
            property: t.property().to_owned(),
            interpolation: t.interpolation(),
            keys: (t.keyframes().iter().enumerate())
                .map(|(i, k)| (*k, t.ease(i)))
                .collect(),
        };
        Self {
            name: clip.name().to_owned(),
            duration: clip.duration(),
            tracks: clip.tracks().iter().map(keys).collect(),
            markers: clip.markers().to_vec(),
        }
    }

    pub fn track(&mut self, property: &str) -> Result<&mut Keys, String> {
        let mut tracks = self.tracks.iter_mut();
        let track = tracks.find(|t| t.property == property);
        track.ok_or_else(|| format!("no track '{property}'"))
    }

    /// The value of a track at a time.
    pub fn value_at(&self, property: &str, time: f32) -> Option<AnimValue> {
        let track = self.tracks.iter().find(|t| t.property == property)?;
        Some(track.clone().build().ok()?.sample(time))
    }

    /// Adds a key, or gives the one at that time another value.
    pub fn key(&mut self, property: &str, time: f32, value: AnimValue) {
        self.duration = self.duration.max(time);
        if let Ok(track) = self.track(property) {
            let ease = track.at(time).and_then(|i| track.keys[i].1);
            track.put((Keyframe::new(time, value), ease));
            return;
        }
        let steps = matches!(value, AnimValue::Bool(_) | AnimValue::U32(_));
        self.tracks.push(Keys {
            property: property.to_owned(),
            interpolation: match steps {
                true => Interpolation::Step,
                false => Interpolation::Linear,
            },
            keys: vec![(Keyframe::new(time, value), None)],
        });
    }

    /// The clip, without tracks that have no keys.
    pub fn build(self) -> Result<Clip, String> {
        let tracks = self.tracks.into_iter().filter(|t| !t.keys.is_empty());
        let tracks = tracks.map(Keys::build).collect::<Result<Vec<_>, _>>()?;
        Clip::new(self.name, self.duration, tracks, self.markers).map_err(|e| e.to_string())
    }
}

/// A value as files and forms have it.
pub(super) fn value_json(value: AnimValue) -> Value {
    tidy(&match value {
        AnimValue::Bool(v) => json!(v),
        AnimValue::Float(v) => json!(v),
        AnimValue::U32(v) => json!(v),
        AnimValue::Vec2(v) => json!(v),
        AnimValue::Vec3(v) => json!(v),
        AnimValue::Vec4(v) | AnimValue::Quat(v) => json!(v),
    })
}

/// How a key goes on, as files have it.
pub(super) fn ease_json(ease: Ease) -> Value {
    tidy(&serde_json::to_value(ease).unwrap_or_default())
}

/// The clips as people write them: a line for each track, or for each key
/// when there are many.
pub(super) fn clips_text(set: &ClipSet) -> String {
    let clips: Vec<String> = set.iter().map(clip_text).collect();
    match clips.is_empty() {
        true => "{}\n".into(),
        false => format!("{{\n{}\n}}\n", clips.join(",\n")),
    }
}

fn clip_text(clip: &Clip) -> String {
    let mut lines = Vec::new();
    let tracks = clip.tracks().iter();
    let ends = tracks.filter_map(|t| t.keyframes().last().map(|k| k.time));
    let end = ends.chain(clip.markers().iter().map(|m| m.time));
    let end = end.fold(0.0, f32::max);
    // The last key or marker says it as well.
    if end != clip.duration() {
        let duration = tidy(&json!(clip.duration()));
        lines.push(format!("    \"duration\": {duration}"));
    }
    let tracks: Vec<String> = clip.tracks().iter().map(track_text).collect();
    lines.push(match tracks.is_empty() {
        true => "    \"tracks\": {}".into(),
        false => format!("    \"tracks\": {{\n{}\n    }}", tracks.join(",\n")),
    });
    if !clip.markers().is_empty() {
        let marker = |m: &Marker| {
            let time = tidy(&json!(m.time));
            format!("{{ \"time\": {time}, \"name\": {} }}", json!(m.name))
        };
        let markers: Vec<String> = clip.markers().iter().map(marker).collect();
        lines.push(format!("    \"markers\": [{}]", markers.join(", ")));
    }
    let name = json!(clip.name());
    format!("  {name}: {{\n{}\n  }}", lines.join(",\n"))
}

fn track_text(track: &Track) -> String {
    let bools = matches!(track.keyframes()[0].value, AnimValue::Bool(_));
    let how = match track.interpolation() {
        Interpolation::Step if !bools => "\"step\": true, ",
        Interpolation::Smooth => "\"smooth\": true, ",
        Interpolation::Cubic => "\"cubic\": true, ",
        Interpolation::Linear | Interpolation::Step => "",
    };
    let keys = track.keyframes().iter().enumerate();
    let keys = keys.map(|(i, key)| {
        let mut parts = vec![tidy(&json!(key.time)), value_json(key.value)];
        parts.extend(track.ease(i).map(ease_json));
        Value::Array(parts).to_string().replace(',', ", ")
    });
    let keys: Vec<String> = keys.collect();
    let start = format!("      {}: {{ {how}\"keys\": [", json!(track.property()));
    let line = format!("{start}{}] }}", keys.join(", "));
    if line.len() <= 120 {
        return line;
    }
    format!("{start}\n        {}\n      ] }}", keys.join(",\n        "))
}
