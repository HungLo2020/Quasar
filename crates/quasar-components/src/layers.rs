//! More than one clip on a model at once ([`AnimationLayers`]), and what its
//! clips tell the game ([`AnimationEvents`]).
use crate::animator::Animator;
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
    /// Moves the layers on by `seconds`. `animator` has the blends they can
    /// name, and `duration` finds a clip's length.
    /// Gives the bones whose clip played once and is over.
    pub fn advance_layers(
        &mut self,
        layers: &AnimationLayers,
        seconds: f32,
        animator: Option<&Animator>,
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
            state.step(animation, seconds, animation.fade, animator, &duration);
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
            let name = match state.main_clip() {
                "" => first,
                name => name,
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
    use crate::animator::Blend;

    fn one_second(_: &str) -> Option<f32> {
        Some(1.0)
    }

    #[test]
    fn a_layer_fades_in_ends_and_plays_again() {
        let mut layers = AnimationLayers::default();
        let mut state = AnimationState::default();
        layers.play_once("neck", "Bite");
        let step = |state: &mut AnimationState, layers: &mut AnimationLayers, seconds| {
            for bone in state.advance_layers(layers, seconds, None, one_second) {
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
            state.advance(&animation, 0.1, None, one_second);
            for bone in state.advance_layers(&layers, 0.1, None, one_second) {
                layers.stop(&bone);
            }
            names.extend(marks.passed(&state, "Run").iter().map(|(_, name)| *name));
        }
        assert_eq!(names, ["left", "right", "left", "snap", "right", "left"]);
        // Nothing while it stands still.
        animation.playing = false;
        state.advance(&animation, 0.1, None, one_second);
        assert!(marks.passed(&state, "Run").is_empty());
    }

    #[test]
    fn a_blend_stays_in_step_when_it_changes_and_tells_once() {
        // Both start with the left foot, but one was made backwards.
        let length = |clip: &str| match clip {
            "Walk" => Some(1.0),
            "Run" => Some(0.5),
            _ => None,
        };
        let blend = Blend::new(["speed"])
            .with([0.0], "Walk")
            .with_speed([1.0], "Run", -1.0);
        let mut animator = Animator::default().with_blend("move", blend);
        let marks = r#"{"clips": {"Walk": [{"time": 0.25, "name": "step"}], "Run": [{"time": 0.375, "name": "step"}]}}"#;
        let marks: AnimationEvents = serde_json::from_str(marks).unwrap();
        let animation = Animation::new("move");
        let mut state = AnimationState::default();
        state.advance(&animation, 0.2, Some(&animator), length);
        assert!(marks.passed(&state, "").is_empty());
        animator.set("speed", 0.8);
        state.advance(&animation, 0.0, Some(&animator), length);
        let part = |state: &AnimationState| state.time / state.duration;
        assert!((state.duration - 0.6).abs() < 1e-5 && (part(&state) - 0.2).abs() < 1e-5);
        state.advance(&animation, 0.06, Some(&animator), length);
        assert_eq!(marks.passed(&state, ""), [("Run", "step")]);
        let clips: Vec<_> = state.clips().collect();
        assert!((clips[0].to - 0.3).abs() < 1e-5 && (clips[1].to - 0.35).abs() < 1e-5);
        assert!((clips.iter().map(|c| c.weight).sum::<f32>() - 1.0).abs() < 1e-5);
        // Half a step earlier, for a picture between two ticks.
        assert!((part(&state.before(0.5)) - 0.25).abs() < 1e-5);
        // It fades out like a clip.
        let next = Animation::new("Walk");
        state.advance(&next, 0.1, Some(&animator), length);
        assert!(state.mix.is_empty());
        assert_eq!(state.clips().count(), 3);
        let sum: f32 = state.clips().map(|c| c.weight).sum();
        assert!((sum - 1.0).abs() < 1e-5);
    }
}
