//! Portable gamepad state, hotplug routing and player assignment.
//!
//! The core is backend independent: feed [`GamepadEvent`] values from any
//! platform API, a test, or the optional `gilrs` adapter. One
//! [`PlayerInput`] owns one [`InputState`] so keyboard, mouse and gamepad
//! bindings combine into the same named actions. [`GamepadHub`] owns device
//! discovery, stable session ids and player assignment.
mod config;
#[cfg(feature = "gilrs")]
mod native;

pub use config::{AxisCalibration, GamepadConfig, StickConfig, TriggerConfig};
#[cfg(feature = "gilrs")]
pub use native::GilrsGamepads;

use crate::{Bindings, DeviceActivity, InputState, most_recent_activity};
#[cfg(feature = "diagnostics")]
use quasar_diagnostics::{Diagnostics, Field, Level};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    error::Error,
    fmt,
    time::Duration,
};

/// A shake of a controller: how strongly each of its two motors runs, and for
/// how long. `GilrsGamepads::vibrate` plays it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Vibration {
    /// The heavy motor, a deep rumble: 0 is still, 1 is full strength.
    pub strong: f32,
    /// The light motor, a fine buzz: 0 is still, 1 is full strength.
    pub weak: f32,
    /// How long it lasts.
    pub duration: Duration,
}
impl Vibration {
    /// No shake: playing it ends the one that runs.
    pub const STOP: Self = Self {
        strong: 0.0,
        weak: 0.0,
        duration: Duration::ZERO,
    };
    /// Both motors at one strength, 0 to 1.
    pub const fn new(strength: f32, duration: Duration) -> Self {
        Self {
            strong: strength,
            weak: strength,
            duration,
        }
    }
}

/// Stable local player slot. Slots are assigned by the game, not by a device.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PlayerId(u8);
impl PlayerId {
    pub const fn new(index: u8) -> Self {
        Self(index)
    }
    pub const fn index(self) -> u8 {
        self.0
    }
}
impl From<u8> for PlayerId {
    fn from(index: u8) -> Self {
        Self::new(index)
    }
}
impl fmt::Display for PlayerId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// Stable gamepad id for the lifetime of a [`GamepadHub`] session.
///
/// Ids are never reused for a different device during a session. A backend that
/// reconnects the same device (including the bundled `gilrs` adapter) should
/// preserve its id through [`GamepadHub::connect_with_id`].
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GamepadId(u64);
impl GamepadId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }
    pub const fn value(self) -> u64 {
        self.0
    }
}
impl fmt::Display for GamepadId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// Layout-independent gamepad buttons. Triggers also have analog axes; the
/// digital variants represent a controller's native trigger button.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GamepadButton {
    South,
    East,
    North,
    West,
    C,
    Z,
    LeftBumper,
    RightBumper,
    LeftTrigger,
    RightTrigger,
    Select,
    Start,
    Mode,
    LeftStick,
    RightStick,
    DPadUp,
    DPadDown,
    DPadLeft,
    DPadRight,
    Unknown,
}

/// Processed analog axes. Sticks use \[-1,1\]; triggers use \[0,1\] after
/// [`GamepadConfig`] calibration and deadzone handling.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GamepadAxis {
    LeftStickX,
    LeftStickY,
    RightStickX,
    RightStickY,
    LeftTrigger,
    RightTrigger,
}

impl GamepadAxis {
    /// Every axis, for example to sample a gamepad's processed axes when
    /// capturing an analogue rebind.
    pub const ALL: [Self; 6] = [
        Self::LeftStickX,
        Self::LeftStickY,
        Self::RightStickX,
        Self::RightStickY,
        Self::LeftTrigger,
        Self::RightTrigger,
    ];
}

/// Stable per-device identity used for persisted player preferences.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GamepadFingerprint {
    pub name: String,
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
    /// Backend UUID when the platform exposes one. This is what lets a saved
    /// preference follow the same physical controller after reconnecting.
    pub uuid: Option<[u8; 16]>,
}
impl GamepadFingerprint {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            vendor_id: None,
            product_id: None,
            uuid: None,
        }
    }
    pub fn with_ids(mut self, vendor_id: Option<u16>, product_id: Option<u16>) -> Self {
        self.vendor_id = vendor_id;
        self.product_id = product_id;
        self
    }
    pub fn with_uuid(mut self, uuid: Option<[u8; 16]>) -> Self {
        self.uuid = uuid;
        self
    }
}

/// Public information about one connected gamepad.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GamepadInfo {
    pub id: GamepadId,
    pub fingerprint: GamepadFingerprint,
}

/// Event accepted by [`GamepadHub::handle_event`] and produced by native
/// adapters. Connected events carry the fingerprint, not a gamepad handle.
#[derive(Clone, Debug, PartialEq)]
pub struct GamepadEvent {
    pub device: GamepadId,
    pub kind: GamepadEventKind,
}
impl GamepadEvent {
    pub fn connected(device: GamepadId, fingerprint: GamepadFingerprint) -> Self {
        Self {
            device,
            kind: GamepadEventKind::Connected(fingerprint),
        }
    }
    pub fn disconnected(device: GamepadId) -> Self {
        Self {
            device,
            kind: GamepadEventKind::Disconnected,
        }
    }
    pub fn button(device: GamepadId, button: GamepadButton, pressed: bool) -> Self {
        Self {
            device,
            kind: GamepadEventKind::Button { button, pressed },
        }
    }
    pub fn axis(device: GamepadId, axis: GamepadAxis, value: f32) -> Self {
        Self {
            device,
            kind: GamepadEventKind::Axis { axis, value },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum GamepadEventKind {
    Connected(GamepadFingerprint),
    Disconnected,
    Button {
        button: GamepadButton,
        pressed: bool,
    },
    Axis {
        axis: GamepadAxis,
        value: f32,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GamepadError {
    InvalidConfig(String),
    Backend(String),
    DuplicateGamepad(GamepadId),
    UnknownGamepad(GamepadId),
    UnknownPlayer(PlayerId),
    AlreadyAssigned { device: GamepadId, player: PlayerId },
    DuplicatePlayer(PlayerId),
}

impl fmt::Display for GamepadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) => write!(formatter, "invalid gamepad config: {message}"),
            Self::Backend(message) => write!(formatter, "gamepad backend: {message}"),
            Self::DuplicateGamepad(id) => {
                write!(formatter, "gamepad {} is already connected", id.value())
            }
            Self::UnknownGamepad(id) => {
                write!(formatter, "gamepad {} is not connected", id.value())
            }
            Self::UnknownPlayer(id) => write!(formatter, "player {} does not exist", id.index()),
            Self::AlreadyAssigned { device, player } => write!(
                formatter,
                "gamepad {} is already assigned to player {}",
                device.value(),
                player.index()
            ),
            Self::DuplicatePlayer(id) => {
                write!(formatter, "player {} is configured twice", id.index())
            }
        }
    }
}
impl Error for GamepadError {}

/// Raw and processed state for one assigned gamepad.
///
/// Backends feed normalized raw axes in \[-1,1\]. Stick calibration/deadzone and
/// trigger rest/pressed ranges are applied by the accessors below; a missing
/// trigger axis is treated as at rest.
#[derive(Clone, Debug, Default)]
pub struct GamepadState {
    buttons: HashSet<GamepadButton>,
    axes: BTreeMap<GamepadAxis, f32>,
    config: GamepadConfig,
}
impl GamepadState {
    pub fn new(config: GamepadConfig) -> Result<Self, GamepadError> {
        config.validate()?;
        Ok(Self {
            buttons: HashSet::new(),
            axes: BTreeMap::new(),
            config,
        })
    }
    pub fn config(&self) -> &GamepadConfig {
        &self.config
    }
    pub fn set_config(&mut self, config: GamepadConfig) -> Result<(), GamepadError> {
        config.validate()?;
        self.config = config;
        Ok(())
    }
    pub fn button(&self, button: GamepadButton) -> bool {
        self.buttons.contains(&button)
    }
    pub fn buttons(&self) -> impl Iterator<Item = GamepadButton> + '_ {
        self.buttons.iter().copied()
    }
    pub fn raw_axis(&self, axis: GamepadAxis) -> f32 {
        self.axes.get(&axis).copied().unwrap_or(0.0)
    }
    pub fn set_button(&mut self, button: GamepadButton, pressed: bool) -> bool {
        if pressed {
            self.buttons.insert(button)
        } else {
            self.buttons.remove(&button)
        }
    }
    pub fn set_axis(&mut self, axis: GamepadAxis, value: f32) -> bool {
        let value = if value.is_finite() {
            value.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        if self
            .axes
            .get(&axis)
            .is_none_or(|current| (*current - value).abs() > f32::EPSILON)
        {
            self.axes.insert(axis, value);
            true
        } else {
            false
        }
    }
    pub fn release_all(&mut self) {
        self.buttons.clear();
        self.axes.clear();
    }
    pub fn left_stick(&self) -> (f32, f32) {
        self.config.left_stick.apply(
            self.raw_axis(GamepadAxis::LeftStickX),
            self.raw_axis(GamepadAxis::LeftStickY),
        )
    }
    pub fn right_stick(&self) -> (f32, f32) {
        self.config.right_stick.apply(
            self.raw_axis(GamepadAxis::RightStickX),
            self.raw_axis(GamepadAxis::RightStickY),
        )
    }
    pub fn left_trigger(&self) -> f32 {
        self.config.left_trigger.apply(
            self.axes
                .get(&GamepadAxis::LeftTrigger)
                .copied()
                .unwrap_or(self.config.left_trigger.rest),
        )
    }
    pub fn right_trigger(&self) -> f32 {
        self.config.right_trigger.apply(
            self.axes
                .get(&GamepadAxis::RightTrigger)
                .copied()
                .unwrap_or(self.config.right_trigger.rest),
        )
    }
    pub fn processed_axis(&self, axis: GamepadAxis) -> f32 {
        match axis {
            GamepadAxis::LeftStickX => self.left_stick().0,
            GamepadAxis::LeftStickY => self.left_stick().1,
            GamepadAxis::RightStickX => self.right_stick().0,
            GamepadAxis::RightStickY => self.right_stick().1,
            GamepadAxis::LeftTrigger => self.left_trigger(),
            GamepadAxis::RightTrigger => self.right_trigger(),
        }
    }
}

/// Connected device registry. Ids are allocated monotonically and are never
/// reused for a different device in one session.
#[derive(Debug, Default)]
pub struct GamepadSet {
    next: u64,
    devices: BTreeMap<GamepadId, GamepadInfo>,
}
impl GamepadSet {
    pub fn connect(&mut self, fingerprint: GamepadFingerprint) -> GamepadId {
        loop {
            self.next = self.next.wrapping_add(1);
            if self.next == 0 {
                self.next = 1;
            }
            if !self.devices.contains_key(&GamepadId::new(self.next)) {
                break;
            }
        }
        let id = GamepadId::new(self.next);
        self.devices.insert(id, GamepadInfo { id, fingerprint });
        id
    }
    pub fn insert(&mut self, info: GamepadInfo) -> Result<(), GamepadError> {
        if self.devices.contains_key(&info.id) {
            return Err(GamepadError::DuplicateGamepad(info.id));
        }
        self.devices.insert(info.id, info);
        Ok(())
    }
    pub fn disconnect(&mut self, id: GamepadId) -> Option<GamepadInfo> {
        self.devices.remove(&id)
    }
    pub fn get(&self, id: GamepadId) -> Option<&GamepadInfo> {
        self.devices.get(&id)
    }
    pub fn contains(&self, id: GamepadId) -> bool {
        self.devices.contains_key(&id)
    }
    pub fn iter(&self) -> impl Iterator<Item = &GamepadInfo> {
        self.devices.values()
    }
    pub fn len(&self) -> usize {
        self.devices.len()
    }
    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }
}

/// Persisted player-to-device preference. Session ids are deliberately absent;
/// fingerprints are matched against future connections.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GamepadPreferences {
    pub players: Vec<PlayerGamepadPreference>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlayerGamepadPreference {
    pub player: PlayerId,
    pub fingerprint: GamepadFingerprint,
}

/// One player's input state and assigned gamepad.
#[derive(Debug)]
pub struct PlayerInput {
    pub id: PlayerId,
    pub input: InputState,
    gamepad: Option<GamepadId>,
    state: GamepadState,
}
impl PlayerInput {
    pub fn new(id: PlayerId) -> Self {
        Self {
            id,
            input: InputState::default(),
            gamepad: None,
            state: GamepadState::default(),
        }
    }
    pub fn with_config(id: PlayerId, config: GamepadConfig) -> Result<Self, GamepadError> {
        config.validate()?;
        Ok(Self {
            state: GamepadState::new(config)?,
            ..Self::new(id)
        })
    }
    pub fn gamepad(&self) -> Option<GamepadId> {
        self.gamepad
    }
    pub fn gamepad_state(&self) -> &GamepadState {
        &self.state
    }
    pub fn set_config(&mut self, config: GamepadConfig) -> Result<(), GamepadError> {
        self.state.set_config(config)?;
        self.refresh_axes();
        Ok(())
    }
    /// Clears keyboard, mouse and gamepad state for this player. Use on focus
    /// loss so stale held buttons cannot survive a focus transition.
    pub fn release_all(&mut self) {
        self.input.release_all();
        self.state.release_all();
    }
    fn refresh_axes(&mut self) {
        let (left_x, left_y) = self.state.left_stick();
        let (right_x, right_y) = self.state.right_stick();
        let left_trigger = self.state.left_trigger();
        let right_trigger = self.state.right_trigger();
        let threshold = self.state.config().trigger_button_threshold;
        self.input.gamepad_axes([
            (GamepadAxis::LeftStickX, left_x),
            (GamepadAxis::LeftStickY, left_y),
            (GamepadAxis::RightStickX, right_x),
            (GamepadAxis::RightStickY, right_y),
            (GamepadAxis::LeftTrigger, left_trigger),
            (GamepadAxis::RightTrigger, right_trigger),
        ]);
        self.input
            .gamepad_button(GamepadButton::LeftTrigger, left_trigger >= threshold);
        self.input
            .gamepad_button(GamepadButton::RightTrigger, right_trigger >= threshold);
    }
    /// Assigns or clears the controller. Clearing releases only gamepad-derived
    /// input, preserving keyboard and mouse held state.
    pub fn assign(&mut self, gamepad: Option<GamepadId>) {
        if self.gamepad != gamepad {
            self.input.release_gamepad();
            self.state.release_all();
            self.gamepad = gamepad;
        }
    }
    pub fn button(&mut self, button: GamepadButton, pressed: bool) {
        self.state.set_button(button, pressed);
        self.input.gamepad_button(button, pressed);
    }
    pub fn axis(&mut self, axis: GamepadAxis, raw: f32) {
        if !self.state.set_axis(axis, raw) {
            return;
        }
        match axis {
            GamepadAxis::LeftStickX | GamepadAxis::LeftStickY => {
                let (x, y) = self.state.left_stick();
                self.input
                    .gamepad_axes([(GamepadAxis::LeftStickX, x), (GamepadAxis::LeftStickY, y)]);
            }
            GamepadAxis::RightStickX | GamepadAxis::RightStickY => {
                let (x, y) = self.state.right_stick();
                self.input
                    .gamepad_axes([(GamepadAxis::RightStickX, x), (GamepadAxis::RightStickY, y)]);
            }
            GamepadAxis::LeftTrigger => {
                let value = self.state.left_trigger();
                let threshold = self.state.config().trigger_button_threshold;
                self.input.gamepad_axis(GamepadAxis::LeftTrigger, value);
                self.input
                    .gamepad_button(GamepadButton::LeftTrigger, value >= threshold);
            }
            GamepadAxis::RightTrigger => {
                let value = self.state.right_trigger();
                let threshold = self.state.config().trigger_button_threshold;
                self.input.gamepad_axis(GamepadAxis::RightTrigger, value);
                self.input
                    .gamepad_button(GamepadButton::RightTrigger, value >= threshold);
            }
        }
    }
    /// Applies an event when it belongs to this player's assigned device.
    pub fn handle_event(&mut self, event: &GamepadEvent) -> bool {
        if self.gamepad != Some(event.device) {
            return false;
        }
        match &event.kind {
            GamepadEventKind::Button { button, pressed } => self.button(*button, *pressed),
            GamepadEventKind::Axis { axis, value } => self.axis(*axis, *value),
            GamepadEventKind::Disconnected => self.assign(None),
            GamepadEventKind::Connected(_) => {}
        }
        true
    }
}

#[derive(Debug, Default)]
struct PlayerAssignments {
    preferences: BTreeMap<PlayerId, GamepadFingerprint>,
    active: BTreeMap<PlayerId, GamepadId>,
}

/// Device discovery, player assignment and event routing.
#[derive(Debug, Default)]
pub struct GamepadHub {
    devices: GamepadSet,
    players: BTreeMap<PlayerId, PlayerInput>,
    assignments: PlayerAssignments,
    #[cfg(feature = "diagnostics")]
    diagnostics: Option<Diagnostics>,
}
impl GamepadHub {
    pub fn new() -> Self {
        Self::default()
    }
    /// Attaches an explicit diagnostics handle for hotplug/assignment events.
    #[cfg(feature = "diagnostics")]
    pub fn set_diagnostics(&mut self, diagnostics: Option<Diagnostics>) {
        self.diagnostics = diagnostics;
    }
    #[cfg(feature = "diagnostics")]
    pub fn diagnostics(&self) -> Option<&Diagnostics> {
        self.diagnostics.as_ref()
    }
    pub fn devices(&self) -> &GamepadSet {
        &self.devices
    }
    pub fn players(&self) -> impl Iterator<Item = &PlayerInput> {
        self.players.values()
    }
    /// The most recent activity of any player's input state.
    pub fn last_activity(&self) -> Option<DeviceActivity> {
        most_recent_activity(self.players.values().map(|p| p.input.last_activity()))
    }
    /// The player whose input state saw the most recent activity.
    pub fn last_active_player(&self) -> Option<PlayerId> {
        self.players
            .values()
            .filter_map(|p| p.input.last_activity().map(|a| (a, p.id)))
            .max_by_key(|(a, _)| *a)
            .map(|(_, id)| id)
    }
    pub fn players_mut(&mut self) -> impl Iterator<Item = &mut PlayerInput> {
        self.players.values_mut()
    }
    pub fn player(&self, id: PlayerId) -> Option<&PlayerInput> {
        self.players.get(&id)
    }
    pub fn player_mut(&mut self, id: PlayerId) -> Option<&mut PlayerInput> {
        self.players.get_mut(&id)
    }
    pub fn add_player(&mut self, id: PlayerId) -> Result<(), GamepadError> {
        self.add_player_with(id, InputState::default())
    }
    pub fn add_player_with_bindings(
        &mut self,
        id: PlayerId,
        bindings: Bindings,
    ) -> Result<(), GamepadError> {
        if self.players.contains_key(&id) {
            return Err(GamepadError::DuplicatePlayer(id));
        }
        let mut input = InputState::default();
        input
            .set_bindings(bindings)
            .map_err(|error| GamepadError::InvalidConfig(error.to_string()))?;
        self.players.insert(
            id,
            PlayerInput {
                input,
                ..PlayerInput::new(id)
            },
        );
        Ok(())
    }
    fn add_player_with(&mut self, id: PlayerId, input: InputState) -> Result<(), GamepadError> {
        if self.players.contains_key(&id) {
            return Err(GamepadError::DuplicatePlayer(id));
        }
        self.players.insert(
            id,
            PlayerInput {
                input,
                ..PlayerInput::new(id)
            },
        );
        Ok(())
    }
    pub fn remove_player(&mut self, id: PlayerId) -> Option<PlayerInput> {
        self.assignments.active.remove(&id);
        self.assignments.preferences.remove(&id);
        self.players.remove(&id)
    }

    /// Registers a device and allocates a fresh session id.
    pub fn connect(&mut self, fingerprint: GamepadFingerprint) -> GamepadId {
        let id = self.devices.connect(fingerprint);
        self.reconcile_assignments();
        #[cfg(feature = "diagnostics")]
        if let Some(diagnostics) = &self.diagnostics
            && let Some(info) = self.devices.get(id)
        {
            diagnostics.event_with(
                Level::Info,
                "quasar.input",
                "gamepad_connected",
                [
                    Field::new("gamepad", id.value()),
                    Field::new("name", info.fingerprint.name.as_str()),
                    Field::new(
                        "vendor",
                        info.fingerprint.vendor_id.map_or(u64::MAX, u64::from),
                    ),
                    Field::new(
                        "product",
                        info.fingerprint.product_id.map_or(u64::MAX, u64::from),
                    ),
                ],
            );
        }
        id
    }
    /// Registers a device with a backend-preserved session id. This is how a
    /// reconnect keeps the same [`GamepadId`].
    pub fn connect_with_id(
        &mut self,
        id: GamepadId,
        fingerprint: GamepadFingerprint,
    ) -> Result<(), GamepadError> {
        self.devices.insert(GamepadInfo { id, fingerprint })?;
        self.reconcile_assignments();
        #[cfg(feature = "diagnostics")]
        if let Some(diagnostics) = &self.diagnostics
            && let Some(info) = self.devices.get(id)
        {
            diagnostics.event_with(
                Level::Info,
                "quasar.input",
                "gamepad_connected",
                [
                    Field::new("gamepad", id.value()),
                    Field::new("name", info.fingerprint.name.as_str()),
                ],
            );
        }
        Ok(())
    }
    pub fn disconnect(&mut self, id: GamepadId) -> bool {
        if self.devices.disconnect(id).is_none() {
            return false;
        }
        #[cfg(feature = "diagnostics")]
        if let Some(diagnostics) = &self.diagnostics {
            diagnostics.event_with(
                Level::Info,
                "quasar.input",
                "gamepad_disconnected",
                [Field::new("gamepad", id.value())],
            );
        }
        let players: Vec<PlayerId> = self
            .assignments
            .active
            .iter()
            .filter_map(|(player, device)| (*device == id).then_some(*player))
            .collect();
        for player in players {
            self.assignments.active.remove(&player);
            if let Some(input) = self.players.get_mut(&player) {
                input.assign(None);
            }
        }
        true
    }
    pub fn device(&self, id: GamepadId) -> Option<&GamepadInfo> {
        self.devices.get(id)
    }
    /// Releases input for every player while preserving device assignments and
    /// reconnect preferences. Intended for window focus loss.
    pub fn release_all(&mut self) {
        for player in self.players.values_mut() {
            player.release_all();
        }
    }
    pub fn assignment(&self, player: PlayerId) -> Option<GamepadId> {
        self.assignments.active.get(&player).copied()
    }
    /// Assigns a connected device and remembers its fingerprint for reconnect.
    pub fn assign(&mut self, player: PlayerId, device: GamepadId) -> Result<(), GamepadError> {
        let Some(info) = self.devices.get(device) else {
            return Err(GamepadError::UnknownGamepad(device));
        };
        let fingerprint = info.fingerprint.clone();
        let Some(input) = self.players.get_mut(&player) else {
            return Err(GamepadError::UnknownPlayer(player));
        };
        if let Some((other, _)) = self
            .assignments
            .active
            .iter()
            .find(|(other, assigned)| **assigned == device && **other != player)
        {
            return Err(GamepadError::AlreadyAssigned {
                device,
                player: *other,
            });
        }
        self.assignments.active.insert(player, device);
        self.assignments.preferences.insert(player, fingerprint);
        input.assign(Some(device));
        #[cfg(feature = "diagnostics")]
        if let Some(diagnostics) = &self.diagnostics {
            diagnostics.event_with(
                Level::Info,
                "quasar.input",
                "gamepad_assigned",
                [
                    Field::new("player", u64::from(player.index())),
                    Field::new("gamepad", device.value()),
                ],
            );
        }
        Ok(())
    }
    /// Remembers a preferred device without requiring it to be connected now.
    pub fn prefer(
        &mut self,
        player: PlayerId,
        fingerprint: GamepadFingerprint,
    ) -> Result<(), GamepadError> {
        if !self.players.contains_key(&player) {
            return Err(GamepadError::UnknownPlayer(player));
        }
        self.assignments.preferences.insert(player, fingerprint);
        self.reconcile_assignments();
        Ok(())
    }
    /// Clears both the active assignment and the reconnect preference.
    pub fn clear_assignment(&mut self, player: PlayerId) -> Option<GamepadId> {
        self.assignments.preferences.remove(&player);
        let device = self.assignments.active.remove(&player);
        if let Some(input) = self.players.get_mut(&player) {
            input.assign(None);
        }
        device
    }
    pub fn preferences(&self) -> GamepadPreferences {
        GamepadPreferences {
            players: self
                .assignments
                .preferences
                .iter()
                .map(|(player, fingerprint)| PlayerGamepadPreference {
                    player: *player,
                    fingerprint: fingerprint.clone(),
                })
                .collect(),
        }
    }
    pub fn apply_preferences(
        &mut self,
        preferences: GamepadPreferences,
    ) -> Result<(), GamepadError> {
        let mut seen = HashSet::new();
        for preference in &preferences.players {
            if !seen.insert(preference.player) {
                return Err(GamepadError::DuplicatePlayer(preference.player));
            }
            if !self.players.contains_key(&preference.player) {
                return Err(GamepadError::UnknownPlayer(preference.player));
            }
        }
        let players: Vec<PlayerId> = self.players.keys().copied().collect();
        for player in players {
            self.assignments.preferences.remove(&player);
            self.assignments.active.remove(&player);
            if let Some(input) = self.players.get_mut(&player) {
                input.assign(None);
            }
        }
        for preference in preferences.players {
            self.assignments
                .preferences
                .insert(preference.player, preference.fingerprint);
        }
        self.reconcile_assignments();
        Ok(())
    }

    /// Sends a button event to the player currently assigned to `device`.
    /// Unassigned devices are valid but events are ignored until assigned.
    pub fn button(&mut self, device: GamepadId, button: GamepadButton, pressed: bool) -> bool {
        let Some(player) = self.player_for_device(device) else {
            return false;
        };
        if let Some(input) = self.players.get_mut(&player) {
            input.button(button, pressed);
            return true;
        }
        false
    }
    pub fn axis(&mut self, device: GamepadId, axis: GamepadAxis, value: f32) -> bool {
        let Some(player) = self.player_for_device(device) else {
            return false;
        };
        if let Some(input) = self.players.get_mut(&player) {
            input.axis(axis, value);
            return true;
        }
        false
    }
    pub fn handle_event(&mut self, event: &GamepadEvent) -> Result<bool, GamepadError> {
        let result = match &event.kind {
            GamepadEventKind::Connected(fingerprint) => {
                if self.devices.contains(event.device) {
                    Err(GamepadError::DuplicateGamepad(event.device))
                } else {
                    self.connect_with_id(event.device, fingerprint.clone())
                        .map(|()| true)
                }
            }
            GamepadEventKind::Disconnected => Ok(self.disconnect(event.device)),
            GamepadEventKind::Button { button, pressed } => {
                Ok(self.button(event.device, *button, *pressed))
            }
            GamepadEventKind::Axis { axis, value } => Ok(self.axis(event.device, *axis, *value)),
        };
        #[cfg(feature = "diagnostics")]
        if let Err(error) = &result
            && let Some(diagnostics) = &self.diagnostics
        {
            diagnostics.failure_with_fields(
                "quasar.input",
                "gamepad_event",
                error,
                [Field::new("gamepad", event.device.value())],
            );
        }
        result
    }
    fn player_for_device(&self, device: GamepadId) -> Option<PlayerId> {
        self.assignments
            .active
            .iter()
            .find_map(|(player, assigned)| (*assigned == device).then_some(*player))
    }
    fn reconcile_assignments(&mut self) {
        let active: HashSet<GamepadId> = self.assignments.active.values().copied().collect();
        let mut used = active;
        let mut assignments = Vec::new();
        for (player, fingerprint) in &self.assignments.preferences {
            if self.assignments.active.contains_key(player) {
                continue;
            }
            if let Some(info) = self
                .devices
                .iter()
                .find(|info| info.fingerprint == *fingerprint && !used.contains(&info.id))
            {
                used.insert(info.id);
                assignments.push((*player, info.id));
            }
        }
        for (player, device) in assignments {
            self.assignments.active.insert(player, device);
            if let Some(input) = self.players.get_mut(&player) {
                input.assign(Some(device));
            }
        }
    }
}
