//! Calibration, deadzones and inversion of sticks and triggers.
use super::GamepadError;
use serde::{Deserialize, Serialize};

/// Per-axis center/range calibration in raw backend units.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AxisCalibration {
    pub center: f32,
    pub min: f32,
    pub max: f32,
}
impl Default for AxisCalibration {
    fn default() -> Self {
        Self {
            center: 0.0,
            min: -1.0,
            max: 1.0,
        }
    }
}
impl AxisCalibration {
    pub(super) fn validate(&self) -> Result<(), GamepadError> {
        if !self.center.is_finite()
            || !self.min.is_finite()
            || !self.max.is_finite()
            || self.min >= self.center
            || self.center >= self.max
        {
            return Err(GamepadError::InvalidConfig(
                "axis calibration needs finite min < center < max".into(),
            ));
        }
        Ok(())
    }
    pub(super) fn apply(self, raw: f32) -> f32 {
        let raw = if raw.is_finite() {
            raw.clamp(self.min, self.max)
        } else {
            self.center
        };
        if raw >= self.center {
            ((raw - self.center) / (self.max - self.center)).clamp(0.0, 1.0)
        } else {
            -((self.center - raw) / (self.center - self.min)).clamp(0.0, 1.0)
        }
    }
}

/// Radial stick deadzone and optional inversion applied after calibration.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StickConfig {
    pub deadzone: f32,
    pub outer: f32,
    pub invert_x: bool,
    pub invert_y: bool,
    pub x: AxisCalibration,
    pub y: AxisCalibration,
}
impl Default for StickConfig {
    fn default() -> Self {
        Self {
            deadzone: 0.15,
            outer: 1.0,
            invert_x: false,
            invert_y: false,
            x: AxisCalibration::default(),
            y: AxisCalibration::default(),
        }
    }
}
impl StickConfig {
    pub(super) fn validate(&self) -> Result<(), GamepadError> {
        if !self.deadzone.is_finite()
            || !self.outer.is_finite()
            || self.deadzone < 0.0
            || self.outer <= self.deadzone
            || self.outer > 1.0
        {
            return Err(GamepadError::InvalidConfig(
                "stick deadzone/outer must satisfy 0 <= deadzone < outer <= 1".into(),
            ));
        }
        self.x.validate()?;
        self.y.validate()
    }
    pub(super) fn apply(self, raw_x: f32, raw_y: f32) -> (f32, f32) {
        let mut x = self.x.apply(raw_x);
        let mut y = self.y.apply(raw_y);
        if self.invert_x {
            x = -x;
        }
        if self.invert_y {
            y = -y;
        }
        let magnitude = x.hypot(y);
        if magnitude <= self.deadzone {
            return (0.0, 0.0);
        }
        let scale =
            ((magnitude - self.deadzone) / (self.outer - self.deadzone)).min(1.0) / magnitude;
        ((x * scale).clamp(-1.0, 1.0), (y * scale).clamp(-1.0, 1.0))
    }
}

/// Trigger rest/pressed range calibration plus a normalized deadzone. The
/// range is in raw backend units, where a released trigger is -1.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TriggerConfig {
    pub rest: f32,
    pub pressed: f32,
    pub deadzone: f32,
}
impl Default for TriggerConfig {
    fn default() -> Self {
        Self {
            rest: -1.0,
            pressed: 1.0,
            deadzone: 0.1,
        }
    }
}
impl TriggerConfig {
    pub(super) fn validate(&self) -> Result<(), GamepadError> {
        if !self.rest.is_finite()
            || !self.pressed.is_finite()
            || !self.deadzone.is_finite()
            || self.pressed <= self.rest
            || !(0.0..1.0).contains(&self.deadzone)
        {
            return Err(GamepadError::InvalidConfig(
                "trigger needs finite rest < pressed and 0 <= deadzone < 1".into(),
            ));
        }
        Ok(())
    }
    pub(super) fn apply(self, raw: f32) -> f32 {
        let raw = if raw.is_finite() { raw } else { self.rest };
        let value = ((raw - self.rest) / (self.pressed - self.rest)).clamp(0.0, 1.0);
        if value <= self.deadzone {
            0.0
        } else {
            (value - self.deadzone) / (1.0 - self.deadzone)
        }
    }
}

/// Per-player deadzone, calibration and trigger policy.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GamepadConfig {
    pub left_stick: StickConfig,
    pub right_stick: StickConfig,
    pub left_trigger: TriggerConfig,
    pub right_trigger: TriggerConfig,
    /// Processed trigger value at which the digital trigger button is held.
    pub trigger_button_threshold: f32,
}
impl Default for GamepadConfig {
    fn default() -> Self {
        Self {
            left_stick: StickConfig::default(),
            right_stick: StickConfig::default(),
            left_trigger: TriggerConfig::default(),
            right_trigger: TriggerConfig::default(),
            trigger_button_threshold: 0.5,
        }
    }
}
impl GamepadConfig {
    pub fn validate(&self) -> Result<(), GamepadError> {
        if !self.trigger_button_threshold.is_finite()
            || !(0.0..=1.0).contains(&self.trigger_button_threshold)
        {
            return Err(GamepadError::InvalidConfig(
                "trigger_button_threshold must be in [0,1]".into(),
            ));
        }
        self.left_stick.validate()?;
        self.right_stick.validate()?;
        self.left_trigger.validate()?;
        self.right_trigger.validate()
    }
}
