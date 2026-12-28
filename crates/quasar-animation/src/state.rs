use crate::error::finite;
use crate::{AnimationError, AnimationResult, Blend, Clip, LoopMode, Mix, Playback, Player, Pose};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ParameterValue {
    Bool(bool),
    Float(f32),
}

impl From<bool> for ParameterValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<f32> for ParameterValue {
    fn from(value: f32) -> Self {
        Self::Float(value)
    }
}

/// What a game tells its [`Condition`]s, by name.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Parameters(BTreeMap<String, ParameterValue>);

impl Parameters {
    pub fn get(&self, name: &str) -> Option<ParameterValue> {
        self.0.get(name).copied()
    }

    pub fn set(&mut self, name: &str, value: impl Into<ParameterValue>) {
        let value = value.into();
        match self.0.get_mut(name) {
            Some(known) => *known = value,
            None => {
                self.0.insert(name.to_owned(), value);
            }
        }
    }

    /// `name` as a number: 0 if it isn't set, and 1 if it is true.
    pub fn number(&self, name: &str) -> f32 {
        match self.get(name) {
            Some(ParameterValue::Float(value)) if value.is_finite() => value,
            Some(ParameterValue::Bool(true)) => 1.0,
            _ => 0.0,
        }
    }

    /// Sets `name` until a transition uses it.
    pub fn trigger(&mut self, name: &str) {
        self.set(name, true);
    }

    pub fn clear_trigger(&mut self, name: &str) {
        if let Some(value) = self.0.get_mut(name) {
            *value = ParameterValue::Bool(false);
        }
    }

    /// The first of `transitions` that leads out of the state `current` now,
    /// after `state_time` seconds in it. Call [`used`](Self::used) for one
    /// that is taken.
    pub fn choose<'t>(
        &self,
        transitions: &'t [Transition],
        current: &str,
        state_time: f32,
    ) -> Option<&'t Transition> {
        transitions.iter().find(|t| {
            t.from.as_deref().is_none_or(|from| from == current)
                && t.to != current
                && t.condition.matches(self, state_time)
        })
    }

    /// Clears the triggers that made `transition` happen.
    pub fn used(&mut self, transition: &Transition) {
        let mut names = Vec::new();
        transition.condition.triggers(&mut names);
        for name in names {
            self.clear_trigger(&name);
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Compare {
    Less,
    LessOrEqual,
    Equal,
    GreaterOrEqual,
    Greater,
}

impl Compare {
    fn test(self, left: f32, right: f32) -> bool {
        match self {
            Self::Less => left < right,
            Self::LessOrEqual => left <= right,
            Self::Equal => (left - right).abs() <= f32::EPSILON,
            Self::GreaterOrEqual => left >= right,
            Self::Greater => left > right,
        }
    }
}

/// Explicit transition condition. Parameters are global to one state machine.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Condition {
    Always,
    Bool {
        parameter: String,
        equals: bool,
    },
    Float {
        parameter: String,
        compare: Compare,
        value: f32,
    },
    Trigger(String),
    StateTimeGreater(f32),
    All(Vec<Condition>),
    Any(Vec<Condition>),
}

impl Condition {
    fn triggers(&self, names: &mut Vec<String>) {
        match self {
            Self::Trigger(name) => names.push(name.clone()),
            Self::All(conditions) | Self::Any(conditions) => {
                for condition in conditions {
                    condition.triggers(names);
                }
            }
            _ => {}
        }
    }

    pub fn is_valid(&self) -> bool {
        match self {
            Self::Always => true,
            Self::Bool { parameter, .. } | Self::Trigger(parameter) => !parameter.is_empty(),
            Self::Float {
                parameter, value, ..
            } => !parameter.is_empty() && value.is_finite(),
            Self::StateTimeGreater(value) => value.is_finite() && *value >= 0.0,
            Self::All(conditions) | Self::Any(conditions) => {
                !conditions.is_empty() && conditions.iter().all(Self::is_valid)
            }
        }
    }

    fn matches(&self, parameters: &Parameters, state_time: f32) -> bool {
        match self {
            Self::Always => true,
            Self::Bool { parameter, equals } => {
                parameters.get(parameter) == Some(ParameterValue::Bool(*equals))
            }
            Self::Float {
                parameter,
                compare,
                value,
            } => match parameters.get(parameter) {
                Some(ParameterValue::Float(current)) => compare.test(current, *value),
                _ => false,
            },
            Self::Trigger(parameter) => {
                parameters.get(parameter) == Some(ParameterValue::Bool(true))
            }
            Self::StateTimeGreater(value) => state_time > *value,
            Self::All(conditions) => conditions
                .iter()
                .all(|condition| condition.matches(parameters, state_time)),
            Self::Any(conditions) => conditions
                .iter()
                .any(|condition| condition.matches(parameters, state_time)),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Transition {
    /// `None` means from any state.
    pub from: Option<String>,
    pub to: String,
    /// Crossfade duration. Zero switches immediately.
    pub duration: f32,
    pub condition: Condition,
}

impl Transition {
    pub fn new(
        from: Option<String>,
        to: impl Into<String>,
        duration: f32,
        condition: Condition,
    ) -> AnimationResult<Self> {
        let to = to.into();
        finite(duration)?;
        if duration < 0.0
            || to.is_empty()
            || from.as_ref().is_some_and(|from| from.is_empty())
            || !condition.is_valid()
        {
            return Err(AnimationError::InvalidTransition);
        }
        Ok(Self {
            from,
            to,
            duration,
            condition,
        })
    }

    /// Creates a transition that may fire from any current state.
    pub fn from_any(
        to: impl Into<String>,
        duration: f32,
        condition: Condition,
    ) -> AnimationResult<Self> {
        Self::new(None, to, duration, condition)
    }
}

#[derive(Clone)]
struct StateDefinition {
    /// One, or those of the blend's parts.
    clips: Vec<Arc<Clip>>,
    blend: Option<Arc<Blend>>,
    loop_mode: LoopMode,
    speed: f32,
}

/// Which state a set of [`Transition`]s is in, without the clips it plays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CurrentState {
    /// Its name; empty before the first [`enter`](Self::enter).
    pub state: String,
    /// Seconds in it.
    pub time: f32,
    /// Seconds it fades in.
    fade: f32,
}

impl CurrentState {
    /// Goes to `state`, which fades in for `fade` seconds.
    pub fn enter(&mut self, state: &str, fade: f32) {
        state.clone_into(&mut self.state);
        self.time = 0.0;
        self.fade = fade.max(0.0);
    }

    /// Moves on by `seconds` and gives the transition that leads out of the
    /// state now; none before it has faded in. To take it, call
    /// [`enter`](Self::enter) and [`Parameters::used`].
    pub fn advance<'t>(
        &mut self,
        seconds: f32,
        transitions: &'t [Transition],
        parameters: &Parameters,
    ) -> Option<&'t Transition> {
        self.time += seconds;
        if self.is_fading() {
            return None;
        }
        parameters.choose(transitions, &self.state, self.time)
    }

    pub fn is_fading(&self) -> bool {
        self.time < self.fade
    }

    /// How much of the state shows over the one before it, from 0 to 1.
    pub fn weight(&self) -> f32 {
        if !self.is_fading() {
            return 1.0;
        }
        let t = self.time / self.fade;
        t * t * (3.0 - 2.0 * t)
    }
}

/// Plays the clip of a state, or all those of its blend in step.
struct StatePlayer {
    players: Vec<Player>,
    /// The blend, what it plays now, and how fast.
    blend: Option<(Arc<Blend>, Mix, f32)>,
}

impl StatePlayer {
    fn new(
        states: &BTreeMap<String, StateDefinition>,
        name: &str,
        parameters: &Parameters,
    ) -> AnimationResult<Self> {
        let state = states.get(name).ok_or(AnimationError::UnknownState)?;
        let mix = state.blend.as_ref().map(|blend| {
            let mix = Mix::new(blend, parameters, |clip| length(&state.clips, clip));
            (blend.clone(), mix, state.speed)
        });
        let player = |clip: &Arc<Clip>| Player::new(clip.clone(), state.loop_mode);
        let mut out = Self {
            players: state.clips.iter().map(player).collect(),
            blend: mix,
        };
        out.set_speeds()?;
        if state.blend.is_none() {
            out.players[0].set_speed(state.speed)?;
        }
        out.players.iter_mut().for_each(Player::reset);
        Ok(out)
    }

    /// Lets the clips of a blend all take as long as a round of it.
    fn set_speeds(&mut self) -> AnimationResult<()> {
        let Some((_, mix, speed)) = &self.blend else {
            return Ok(());
        };
        let round = mix.duration();
        for (player, part) in self.players.iter_mut().zip(mix.parts()) {
            player.set_speed(speed * part.speed().signum() * part.length() / round)?;
        }
        Ok(())
    }

    fn advance(&mut self, seconds: f32, parameters: &Parameters) -> AnimationResult<Playback> {
        if let Some((blend, mix, _)) = &mut self.blend {
            let players = &self.players;
            let clips = players.iter().map(Player::clip);
            mix.update(blend, parameters, |clip| {
                let found = clips.clone().find(|c| c.name() == clip);
                found.map(|c| c.duration())
            });
        }
        self.set_speeds()?;
        let main = self.blend.as_ref().and_then(|(_, mix, _)| {
            let main = mix.main()?;
            mix.parts().iter().position(|p| p == main)
        });
        let mut told = Playback::default();
        for (i, player) in self.players.iter_mut().enumerate() {
            let playback = player.advance(seconds)?;
            if i == main.unwrap_or(0) {
                told = playback;
            }
        }
        Ok(told)
    }

    fn pose(&self) -> Pose {
        let Some((_, mix, _)) = &self.blend else {
            return self.players[0].sample();
        };
        let mut pose = Pose::new();
        let mut sum = 0.0;
        for (player, part) in self.players.iter().zip(mix.parts()) {
            if part.weight() > 0.0 {
                sum += part.weight();
                pose = pose.blend(&player.sample(), part.weight() / sum);
            }
        }
        pose
    }
}

fn length(clips: &[Arc<Clip>], name: &str) -> Option<f32> {
    let clip = clips.iter().find(|c| c.name() == name)?;
    Some(clip.duration())
}

/// What a layer plays.
struct Playing {
    now: CurrentState,
    player: StatePlayer,
    /// Plays on while the state fades in.
    before: Option<StatePlayer>,
}

struct Layer {
    name: String,
    states: BTreeMap<String, StateDefinition>,
    transitions: Vec<Transition>,
    playing: Option<Playing>,
    weight: f32,
}

impl Layer {
    fn new(name: String) -> Self {
        Self {
            name,
            states: BTreeMap::new(),
            transitions: Vec::new(),
            playing: None,
            weight: 1.0,
        }
    }

    fn start(&mut self, name: &str, parameters: &Parameters) -> AnimationResult<()> {
        let mut now = CurrentState::default();
        now.enter(name, 0.0);
        self.playing = Some(Playing {
            now,
            player: StatePlayer::new(&self.states, name, parameters)?,
            before: None,
        });
        Ok(())
    }
}

impl Playing {
    fn pose(&self) -> Pose {
        let pose = self.player.pose();
        match &self.before {
            Some(before) => before.pose().blend(&pose, self.now.weight()),
            None => pose,
        }
    }
}

/// Layered state machine. Each layer has independent states/transitions and a
/// blend weight; all layers share the parameter map. A game owns one machine per
/// character or object and advances it from its simulation tick.
pub struct StateMachine {
    layers: Vec<Layer>,
    parameters: Parameters,
}

impl Default for StateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl StateMachine {
    pub fn new() -> Self {
        Self {
            layers: Vec::new(),
            parameters: Parameters::default(),
        }
    }

    pub fn add_layer(&mut self, name: impl Into<String>) -> usize {
        let index = self.layers.len();
        self.layers.push(Layer::new(name.into()));
        index
    }

    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    pub fn add_state(
        &mut self,
        layer: usize,
        name: impl Into<String>,
        clip: Arc<Clip>,
        loop_mode: LoopMode,
        speed: f32,
    ) -> AnimationResult<()> {
        let state = StateDefinition {
            clips: vec![clip],
            blend: None,
            loop_mode,
            speed,
        };
        self.add(layer, name.into(), state)
    }

    /// A state that plays a mix of clips, along the parameters of the
    /// machine. `clips` are those that `blend` names.
    pub fn add_blend(
        &mut self,
        layer: usize,
        name: impl Into<String>,
        blend: Blend,
        clips: &[Arc<Clip>],
        loop_mode: LoopMode,
        speed: f32,
    ) -> AnimationResult<()> {
        if let Some(why) = blend.problem() {
            return Err(AnimationError::InvalidBlend(why));
        }
        let find = |name: &&str| clips.iter().find(|c| c.name() == *name).cloned();
        let found = blend.clips().iter().map(find).collect::<Option<Vec<_>>>();
        let missing = || AnimationError::InvalidBlend("a blend names a clip it isn't given".into());
        let state = StateDefinition {
            clips: found.ok_or_else(missing)?,
            blend: Some(Arc::new(blend)),
            loop_mode,
            speed,
        };
        self.add(layer, name.into(), state)
    }

    fn add(&mut self, layer: usize, name: String, state: StateDefinition) -> AnimationResult<()> {
        let layer = self
            .layers
            .get_mut(layer)
            .ok_or(AnimationError::InvalidLayer)?;
        finite(state.speed)?;
        if name.is_empty() {
            return Err(AnimationError::InvalidLayer);
        }
        if layer.states.contains_key(&name) {
            return Err(AnimationError::DuplicateState);
        }
        layer.states.insert(name.clone(), state);
        if layer.playing.is_none() {
            layer.start(&name, &self.parameters)?;
        }
        Ok(())
    }

    pub fn set_initial(&mut self, layer: usize, state: impl Into<String>) -> AnimationResult<()> {
        self.layers
            .get_mut(layer)
            .ok_or(AnimationError::InvalidLayer)?
            .start(&state.into(), &self.parameters)
    }

    pub fn add_transition(&mut self, layer: usize, transition: Transition) -> AnimationResult<()> {
        let layer = self
            .layers
            .get_mut(layer)
            .ok_or(AnimationError::InvalidLayer)?;
        if !layer.states.contains_key(&transition.to)
            || transition
                .from
                .as_ref()
                .is_some_and(|from| !layer.states.contains_key(from))
        {
            return Err(AnimationError::UnknownState);
        }
        layer.transitions.push(transition);
        Ok(())
    }

    pub fn set_parameter(&mut self, name: &str, value: impl Into<ParameterValue>) {
        self.parameters.set(name, value);
    }

    pub fn parameter(&self, name: &str) -> Option<ParameterValue> {
        self.parameters.get(name)
    }

    pub fn trigger(&mut self, name: &str) {
        self.parameters.trigger(name);
    }

    pub fn clear_trigger(&mut self, name: &str) {
        self.parameters.clear_trigger(name);
    }

    pub fn set_layer_weight(&mut self, layer: usize, weight: f32) -> AnimationResult<()> {
        finite(weight)?;
        let layer = self
            .layers
            .get_mut(layer)
            .ok_or(AnimationError::InvalidLayer)?;
        layer.weight = weight.clamp(0.0, 1.0);
        Ok(())
    }

    pub fn layer_weight(&self, layer: usize) -> Option<f32> {
        self.layers.get(layer).map(|layer| layer.weight)
    }

    pub fn layer_name(&self, layer: usize) -> Option<&str> {
        self.layers.get(layer).map(|layer| layer.name.as_str())
    }

    pub fn current_state(&self, layer: usize) -> Option<&str> {
        Some(&self.layers.get(layer)?.playing.as_ref()?.now.state)
    }

    /// Seconds since the layer went to its state, whatever the length and
    /// speed of the clip.
    pub fn state_time(&self, layer: usize) -> Option<f32> {
        Some(self.layers.get(layer)?.playing.as_ref()?.now.time)
    }

    pub fn is_fading(&self, layer: usize) -> bool {
        self.layers
            .get(layer)
            .and_then(|layer| layer.playing.as_ref())
            .is_some_and(|playing| playing.before.is_some())
    }

    pub fn update(&mut self, delta_seconds: f32) -> AnimationResult<Playback> {
        finite(delta_seconds)?;
        if delta_seconds < 0.0 {
            return Err(AnimationError::InvalidDuration);
        }
        let mut result = Playback::default();
        let mut used = Vec::new();
        for layer in &mut self.layers {
            let Some(playing) = &mut layer.playing else {
                continue;
            };
            merge_playback(
                &mut result,
                playing.player.advance(delta_seconds, &self.parameters)?,
            );
            if let Some(before) = &mut playing.before {
                merge_playback(
                    &mut result,
                    before.advance(delta_seconds, &self.parameters)?,
                );
            }
            let now = &mut playing.now;
            let next = now.advance(delta_seconds, &layer.transitions, &self.parameters);
            if !now.is_fading() {
                playing.before = None;
            }
            if let Some(next) = next {
                now.enter(&next.to, next.duration);
                let player = StatePlayer::new(&layer.states, &next.to, &self.parameters)?;
                let before = std::mem::replace(&mut playing.player, player);
                playing.before = (next.duration > 0.0).then_some(before);
                used.push(next);
            }
        }
        for transition in used {
            self.parameters.used(transition);
        }
        Ok(result)
    }

    /// Blended pose of all layers. Layers are combined in insertion order.
    pub fn pose(&self) -> Pose {
        let mut pose = Pose::new();
        let mut total_weight = 0.0f32;
        for layer in &self.layers {
            let Some(playing) = layer.playing.as_ref().filter(|_| layer.weight > 0.0) else {
                continue;
            };
            let layer_pose = playing.pose();
            if total_weight <= f32::EPSILON {
                pose = layer_pose;
                total_weight = layer.weight;
            } else {
                let weight = layer.weight / (total_weight + layer.weight);
                pose = pose.blend(&layer_pose, weight);
                total_weight += layer.weight;
            }
        }
        pose
    }

    /// Convenience for a single-property machine output.
    pub fn value(&self, property: &str) -> Option<crate::Value> {
        self.pose().get(property)
    }
}

fn merge_playback(target: &mut Playback, source: Playback) {
    target.events.extend(source.events);
    target.wraps = target.wraps.saturating_add(source.wraps);
    target.skipped_loops = target.skipped_loops.saturating_add(source.skipped_loops);
    target.truncated |= source.truncated;
}
