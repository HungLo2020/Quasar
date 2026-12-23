//! Optional `quasar-config` value bridge. Games own persistence and validation.
use crate::UiValue;
use quasar_config::ConfigValue;

/// Whole numbers up to this size are exact in an `f64`.
const EXACT: f64 = 9_007_199_254_740_992.0;

/// [`value_to_config`] gives the value back as it was, except for whole
/// numbers beyond 2^53, which are rounded, and JSON, which comes back as a
/// string. Whole numbers are a [`UiValue::Number`] (a
/// [`UiValue::UInt`] if they are unsigned and small enough), and other
/// numbers a [`UiValue::Float`] unless they have more digits than fit there.
pub fn config_to_value(value: &ConfigValue) -> UiValue {
    match value {
        ConfigValue::Bool(value) => UiValue::Bool(*value),
        ConfigValue::Integer(value) => UiValue::Number(*value as f64),
        ConfigValue::Unsigned(value) => {
            u32::try_from(*value).map_or(UiValue::Number(*value as f64), UiValue::UInt)
        }
        ConfigValue::Float(value) => {
            let short = *value as f32;
            if widened(short) == *value {
                UiValue::Float(short)
            } else {
                UiValue::Number(*value)
            }
        }
        ConfigValue::String(value) | ConfigValue::Json(value) => UiValue::Text(value.clone()),
    }
}

/// A [`UiValue::Number`] without a fraction becomes an integer.
pub fn value_to_config(value: &UiValue) -> ConfigValue {
    match value {
        UiValue::Float(value) => ConfigValue::Float(widened(*value)),
        UiValue::Number(value) if value.fract() == 0.0 && value.abs() <= EXACT => {
            ConfigValue::Integer(*value as i64)
        }
        UiValue::Number(value) => ConfigValue::Float(*value),
        UiValue::Bool(value) => ConfigValue::Bool(*value),
        UiValue::UInt(value) => ConfigValue::Unsigned(u64::from(*value)),
        UiValue::Text(value) => ConfigValue::String(value.clone()),
    }
}

/// The number as it is written: 0.1 and not 0.10000000149.
fn widened(value: f32) -> f64 {
    value.to_string().parse().unwrap_or(f64::from(value))
}
