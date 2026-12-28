//! More than one clip on a model at once ([`AnimationLayers`]), and what its
//! clips tell the game ([`AnimationEvents`]).
use crate::render::{Animation, AnimationState};
use quasar_animation::Marker;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Clips that play on a part of a model, over its [`Animation`]: someone waves
/// while walking, or bites while running.
///
/// ```json
/// "Animation": {"clip": "Walk"},
/// "AnimationLayers": {"layers": {"spine": {"clip": "Wave"}}}
/// ```
///
/// The name is a bone in the model file. The clip moves that bone and all that
/// is on it, as far as the clip has keyframes for them; the rest goes on as
/// before. When one layer's bone is on another's, it wins there.
///
/// Each layer fades in and out over the `fade` seconds of its [`Animation`].
/// One without a clip does nothing.
///
/// ```
/// use quasar_components::AnimationLayers;
/// use quasar_ecs::prelude::*;
/// fn bite(mut animals: Query<&mut AnimationLayers>) {
///     for mut layers in &mut animals {
///         layers.play_once("neck", "Bite");
///     }
/// }
/// # let _ = bite;
/// ```
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[require(Animation)]
#[serde(default)]
pub struct AnimationLayers {
    /// What plays, by the bone it plays on.
    pub layers: BTreeMap<String, Animation>,
}

impl AnimationLayers {
    /// Plays `clip` over and over on `bone` and all that is on it.
    pub fn play(&mut self, bone: &str, clip: &str) {
        self.layers.entry(bone.to_owned()).or_default().play(clip);
    }

    /// Plays `clip` once. The layer then loses its clip and fades out.
    pub fn play_once(&mut self, bone: &str, clip: &str) {
        let layer = self.layers.entry(bone.to_owned()).or_default();
        layer.play_once(clip);
    }

    /// Fades out what plays on `bone`.
    pub fn stop(&mut self, bone: &str) {
        if let Some(layer) = self.layers.get_mut(bone) {
            layer.clip.clear();
        }
    }

    /// Whether a clip plays on `bone`.
    pub fn is_playing(&self, bone: &str) -> bool {
        self.layers.get(bone).is_some_and(|l| !l.clip.is_empty())
    }
}

/// Where one of the [`AnimationLayers`] is.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct LayerState {
    pub bone: String,
    pub state: AnimationState,
    /// How far it has faded in, 0 to 1.
    pub weight: f32,
    /// How much of that the last step did.
    #[serde(skip)]
    pub(crate) grew: f32,
}

impl AnimationState {
    /// Moves the layers on by `seconds`. `duration` finds a clip's length.
    /// Gives the bones whose clip played once and is over.
    pub fn advance_layers(
        &mut self,
        layers: &AnimationLayers,
        seconds: f32,
        duration: impl Fn(&str) -> Option<f32>,
    ) -> Vec<String> {
        for bone in layers.layers.keys() {
            if layers.is_playing(bone) && !self.layers.iter().any(|l| l.bone == *bone) {
                self.layers.push(LayerState {
                    bone: bone.clone(),
                    ..Default::default()
                });
            }
        }
        let mut over = Vec::new();
        self.layers.retain_mut(|layer| {
            let wanted = layers.layers.get(&layer.bone);
            let faded = seconds / wanted.map_or(0.2, |a| a.fade).max(1e-3);
            let Some(animation) = wanted.filter(|a| !a.clip.is_empty()) else {
                // The next clip is a new one, also if it is the same.
                (layer.state.again, layer.state.last) = (true, None);
                layer.grew = -faded;
                layer.weight -= faded;
                return layer.weight > 0.0;
            };
            let state = &mut layer.state;
            state.step(animation, seconds, animation.fade, &duration);
            let before = layer.weight;
            layer.weight = (before + faded).min(1.0);
            layer.grew = layer.weight - before;
            let ended = match animation.speed < 0.0 {
                true => state.duration > 0.0 && state.time <= 0.0,
                false => state.finished(),
            };
            if ended && !animation.looping && animation.playing {
                over.push(layer.bone.clone());
            }
            true
        });
        over
    }
}

/// What the clips of a model tell the game, and when: a foot is on the
/// ground, the jaws close. Each sends an [`AnimationEvent`](crate::AnimationEvent)
/// when the [`Animation`] or one of the [`AnimationLayers`] comes past it.
///
/// ```json
/// "AnimationEvents": {"clips": {"Run": [{"time": 0.1, "name": "step"}, {"time": 0.4, "name": "step"}]}}
/// ```
///
/// Sprite sheets have the events of their clips in the sheet's file instead.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimationEvents {
    /// By the clip's name: the events, with their time in seconds.
    pub clips: BTreeMap<String, Vec<Marker>>,
}

impl AnimationEvents {
    /// The clip and the name of each event that the last step of `state` came
    /// past. `first` is the clip that plays when none is named.
    pub fn passed<'a>(&'a self, state: &AnimationState, first: &str) -> Vec<(&'a str, &'a str)> {
        let layers = state.layers.iter().map(|l| &l.state);
        let all = std::iter::once(state).chain(layers).flat_map(|state| {
            let name = if state.clip.is_empty() {
                first
            } else {
                &state.clip
            };
            let marks = self.clips.get_key_value(name);
            marks.into_iter().flat_map(|(clip, markers)| {
                let passed = state.passed(markers).into_iter();
                passed.map(|m| (clip.as_str(), m.name.as_str()))
            })
        });
        all.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one_second(_: &str) -> Option<f32> {
        Some(1.0)
    }

    #[test]
    fn a_layer_fades_in_ends_and_plays_again() {
        let mut layers = AnimationLayers::default();
        let mut state = AnimationState::default();
        layers.play_once("neck", "Bite");
        let step = |state: &mut AnimationState, layers: &mut AnimationLayers, seconds| {
            for bone in state.advance_layers(layers, seconds, one_second) {
                layers.stop(&bone);
            }
        };
        step(&mut state, &mut layers, 0.1);
        assert!((state.layers[0].weight - 0.5).abs() < 1e-5);
        step(&mut state, &mut layers, 1.0);
        assert!(!layers.is_playing("neck"), "over");
        assert_eq!(state.layers[0].weight, 1.0);
        step(&mut state, &mut layers, 0.1);
        assert!((state.layers[0].weight - 0.5).abs() < 1e-5);
        // Again before it is gone: from its start, out of the pose it is in.
        layers.play_once("neck", "Bite");
        step(&mut state, &mut layers, 0.05);
        let now = &state.layers[0].state;
        assert!((now.time - 0.05).abs() < 1e-5);
        assert_eq!(now.previous, Some(("Bite".into(), 1.0)));
        layers.stop("neck");
        step(&mut state, &mut layers, 0.3);
        assert!(state.layers.is_empty());
    }

    #[test]
    fn events_come_once_each_time_round() {
        let marks = r#"{"clips": {"Run": [{"time": 0.6, "name": "right"}, {"time": 0, "name": "left"}],
            "Bite": [{"time": 1, "name": "snap"}]}}"#;
        let marks: AnimationEvents = serde_json::from_str(marks).unwrap();
        let mut state = AnimationState::default();
        let mut layers = AnimationLayers::default();
        layers.play_once("neck", "Bite");
        let mut animation = Animation::default();
        let mut names = Vec::new();
        for _ in 0..25 {
            state.advance(&animation, 0.1, one_second);
            for bone in state.advance_layers(&layers, 0.1, one_second) {
                layers.stop(&bone);
            }
            names.extend(marks.passed(&state, "Run").iter().map(|(_, name)| *name));
        }
        assert_eq!(names, ["left", "right", "left", "snap", "right", "left"]);
        // Nothing while it stands still.
        animation.playing = false;
        state.advance(&animation, 0.1, one_second);
        assert!(marks.passed(&state, "Run").is_empty());
    }
}
