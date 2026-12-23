//! Sprite sheets: many frames in one picture, and the clips made of them.
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A sheet file (`.sprites.json`): a picture in the asset folder, how it is
/// cut into frames, and the clips a [`Sprite`](crate::render::Sprite) with
/// an [`Animation`](crate::render::Animation) can play.
///
/// ```json
/// {
///   "image": "hero.png",
///   "frame": [16, 24],
///   "clips": {
///     "idle": { "frames": [0, 1], "fps": 3 },
///     "run": { "frames": [4, 5, 6, 7], "events": { "1": "step", "3": "step" } }
///   }
/// }
/// ```
///
/// Frames are counted from 0 at the top left, row by row.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SpriteSheet {
    /// The picture, in the asset folder.
    pub image: String,
    /// The width and height of a frame, in pixels.
    pub frame: [u32; 2],
    /// Pixels around all frames.
    pub margin: u32,
    /// Pixels between frames.
    pub spacing: u32,
    /// Frames in a row; 0 is as many as fit in the picture.
    pub columns: u32,
    /// How many frames there are; 0 is as many as fit in the picture.
    pub count: u32,
    /// For frames of different sizes: left, top, width and height of each,
    /// in pixels. The fields above are not used then.
    pub areas: Vec<[u32; 4]>,
    /// By name, in the order of the file.
    #[serde(with = "in_order")]
    pub clips: Vec<(String, SpriteClip)>,
}

/// An animation in a [`SpriteSheet`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SpriteClip {
    /// The frames it shows, one after another.
    pub frames: Vec<u32>,
    /// How many it shows a second.
    pub fps: f32,
    /// How many seconds it shows each, instead of `fps`. The last number
    /// counts for the frames after it too.
    pub times: Vec<f32>,
    /// What to tell the game when it comes to a frame, by the frame's place
    /// in `frames`, from 0. See [`AnimationEvent`].
    pub events: BTreeMap<u32, String>,
}

impl Default for SpriteClip {
    fn default() -> Self {
        Self {
            frames: Vec::new(),
            fps: 10.0,
            times: Vec::new(),
            events: BTreeMap::new(),
        }
    }
}

/// A clip came to a frame with an event: a foot is on the ground, the sword
/// hits. Read it with a `MessageReader<AnimationEvent>`.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct AnimationEvent {
    pub entity: Entity,
    pub clip: String,
    /// What the sheet calls it.
    pub event: String,
}

impl SpriteClip {
    /// How many seconds the frame in place `i` shows.
    fn time_of(&self, i: usize) -> f32 {
        let time = match self.times.get(i).or(self.times.last()) {
            Some(time) => *time,
            None => 1.0 / self.fps,
        };
        if time.is_finite() {
            time.max(0.001)
        } else {
            1.0
        }
    }

    /// Its length in seconds.
    pub fn duration(&self) -> f32 {
        (0..self.frames.len()).map(|i| self.time_of(i)).sum()
    }

    /// The place in `frames` it is at after `time` seconds; the last one at
    /// the end.
    pub(crate) fn place_at(&self, time: f32) -> usize {
        let mut left = time;
        for i in 0..self.frames.len() {
            left -= self.time_of(i);
            if left < 0.0 {
                return i;
            }
        }
        self.frames.len().saturating_sub(1)
    }

    /// The frame it shows after `time` seconds; its last one at the end.
    pub fn frame_at(&self, time: f32) -> Option<u32> {
        self.frames.get(self.place_at(time)).copied()
    }
}

impl SpriteSheet {
    /// The clip called `name`, or the first one for an empty name.
    pub fn clip(&self, name: &str) -> Option<&SpriteClip> {
        let mut clips = self.clips.iter();
        let clip = clips.find(|(n, _)| name.is_empty() || n == name);
        clip.map(|(_, clip)| clip)
    }

    /// Where a frame is in the picture: left, top, width and height, in
    /// pixels. Needs [`columns`](Self::columns) unless it has `areas`, see
    /// [`fit`](Self::fit).
    pub fn area(&self, frame: u32) -> Option<[u32; 4]> {
        if !self.areas.is_empty() {
            return self.areas.get(frame as usize).copied();
        }
        if self.count > 0 && frame >= self.count {
            return None;
        }
        let columns = (self.columns > 0).then_some(self.columns)?;
        let [w, h] = self.frame;
        let at = |i: u32, size: u32| {
            let step = size.checked_add(self.spacing)?;
            i.checked_mul(step)?.checked_add(self.margin)
        };
        Some([at(frame % columns, w)?, at(frame / columns, h)?, w, h])
    }

    /// Finds out how many frames are in a row of a picture this large, and
    /// checks that every frame of every clip is in it.
    pub fn fit(&mut self, [width, height]: [u32; 2]) -> Result<(), String> {
        let count = if self.areas.is_empty() {
            let [w, h] = self.frame;
            if w == 0 || h == 0 {
                return Err("`frame` needs the width and height of a frame".into());
            }
            let along = |size: u32, frame: u32| {
                let [size, frame, spacing, margin] =
                    [size, frame, self.spacing, self.margin].map(u64::from);
                // Never more than `size`.
                ((size + spacing).saturating_sub(2 * margin) / (frame + spacing)) as u32
            };
            let (across, down) = (along(width, w), along(height, h));
            if self.columns == 0 {
                self.columns = across;
            }
            if self.columns == 0 || self.columns > across || down == 0 {
                return Err(format!(
                    "the picture has {width} by {height} pixels, too few for its frames"
                ));
            }
            let most = self.columns.saturating_mul(down);
            if self.count == 0 {
                self.count = most;
            }
            if self.count > most {
                return Err(format!("the picture has room for {most} frames"));
            }
            self.count
        } else {
            let inside = |[x, y, w, h]: &[u32; 4]| {
                x.checked_add(*w).is_some_and(|r| r <= width)
                    && y.checked_add(*h).is_some_and(|b| b <= height)
            };
            if let Some(i) = self.areas.iter().position(|a| !inside(a)) {
                return Err(format!("area {i} is outside the picture"));
            }
            self.areas.len() as u32
        };
        for (name, clip) in &self.clips {
            if clip.frames.is_empty() {
                return Err(format!("clip {name} has no frames"));
            }
            if let Some(frame) = clip.frames.iter().find(|f| **f >= count) {
                return Err(format!(
                    "clip {name} has frame {frame}, but the last one is {}",
                    count - 1
                ));
            }
        }
        Ok(())
    }
}

/// A JSON object whose fields keep their order.
mod in_order {
    use super::SpriteClip;
    use serde::de::{MapAccess, Visitor};
    use serde::ser::SerializeMap;
    use serde::{Deserializer, Serializer};

    type Clips = Vec<(String, SpriteClip)>;

    pub fn serialize<S: Serializer>(clips: &Clips, to: S) -> Result<S::Ok, S::Error> {
        let mut map = to.serialize_map(Some(clips.len()))?;
        for (name, clip) in clips {
            map.serialize_entry(name, clip)?;
        }
        map.end()
    }

    struct Reader;

    impl<'de> Visitor<'de> for Reader {
        type Value = Clips;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("clips by name")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Clips, A::Error> {
            let mut clips = Vec::new();
            while let Some(clip) = map.next_entry()? {
                clips.push(clip);
            }
            Ok(clips)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Clips, D::Error> {
        from.deserialize_map(Reader)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hero() -> SpriteSheet {
        serde_json::from_str(
            r#"{
                "image": "hero.png", "frame": [16, 24], "margin": 1, "spacing": 2,
                "clips": {
                    "run": { "frames": [4, 5, 6], "fps": 4, "events": { "0": "step", "2": "step" } },
                    "idle": { "frames": [0, 1], "times": [2, 0.5] }
                }
            }"#,
        )
        .unwrap()
    }

    #[test]
    fn frames_are_found_in_the_picture() {
        let mut sheet = hero();
        assert_eq!(sheet.area(0), None);
        // Four across: 1 + 4 * 16 + 3 * 2 + 1.
        sheet.fit([72, 100]).unwrap();
        assert_eq!(sheet.columns, 4);
        assert_eq!(sheet.area(0), Some([1, 1, 16, 24]));
        assert_eq!(sheet.area(6), Some([37, 27, 16, 24]));
        assert_eq!((sheet.count, sheet.area(12)), (12, None));
        assert!(hero().fit([71, 26]).unwrap_err().contains("clip run"));
        assert!(hero().fit([10, 10]).unwrap_err().contains("too few"));
        let mut packed = SpriteSheet {
            areas: vec![[0, 0, 8, 8], [8, 0, 30, 8]],
            ..Default::default()
        };
        assert_eq!(packed.area(1), Some([8, 0, 30, 8]));
        assert!(packed.fit([38, 8]).is_ok());
        assert!(packed.fit([37, 8]).is_err());
        // Numbers no picture has are an error too.
        for (margin, spacing) in [(0, u32::MAX), (u32::MAX, 0), (u32::MAX, u32::MAX)] {
            let mut odd = SpriteSheet {
                frame: [2, 2],
                margin,
                spacing,
                ..Default::default()
            };
            assert!(odd.fit([1, 1]).is_err());
        }
    }

    #[test]
    fn clips_show_their_frames_in_time() {
        let sheet = hero();
        // The first one is the first in the file.
        let run = sheet.clip("").unwrap();
        assert_eq!(run, sheet.clip("run").unwrap());
        assert_eq!(run.duration(), 0.75);
        let shown = [0.0, 0.24, 0.26, 0.6, 9.0].map(|t| run.frame_at(t).unwrap());
        assert_eq!(shown, [4, 4, 5, 6, 6]);
        let idle = sheet.clip("idle").unwrap();
        assert_eq!((idle.duration(), idle.frame_at(1.9)), (2.5, Some(0)));
        assert_eq!(sheet.clip("fly"), None);
    }

    #[test]
    fn a_sheet_can_be_saved() {
        let sheet = hero();
        let json = serde_json::to_string(&sheet).unwrap();
        assert_eq!(serde_json::from_str::<SpriteSheet>(&json).unwrap(), sheet);
        // A typing mistake is found.
        assert!(serde_json::from_str::<SpriteSheet>(r#"{"frames": [1, 1]}"#).is_err());
    }
}
