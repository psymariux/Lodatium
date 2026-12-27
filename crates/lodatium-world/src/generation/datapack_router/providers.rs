//! Number providers of worldgen JSON, checked like their Java codecs before they are used.

use lodatium_util::math::float_provider::FloatProvider;
use lodatium_util::math::int_provider::IntProvider;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::functions::strip_minecraft;
use super::{CompileError, Result};

pub fn int_provider(json: &Value, name: &str) -> Result<IntProvider> {
    provider(json, name)
}

pub fn float_provider(json: &Value, name: &str) -> Result<FloatProvider> {
    provider(json, name)
}

fn provider<T: DeserializeOwned>(json: &Value, name: &str) -> Result<T> {
    let mut json = json.clone();
    prepare(&mut json)?;
    serde_json::from_value(json)
        .map_err(|error| CompileError::new(format!("`{name}` is not a number provider: {error}")))
}

/// Spells out the namespaces of types, which the deserializers need, and refuses empty ranges,
/// which the samplers cannot draw from.
fn prepare(json: &mut Value) -> Result<()> {
    let Some(object) = json.as_object_mut() else {
        return Ok(());
    };
    if let Some(Value::String(kind)) = object.get_mut("type") {
        *kind = format!("minecraft:{}", strip_minecraft(kind));
    }
    let bound = |name: &str| object.get(name).and_then(Value::as_f64);
    let min = bound("min_inclusive").or_else(|| bound("min"));
    let max = bound("max_inclusive").or_else(|| bound("max"));
    let plateau = bound("plateau").unwrap_or(0.0);
    let is_empty = min.zip(max).is_some_and(|(min, max)| max - min < plateau)
        || min
            .zip(bound("max_exclusive"))
            .is_some_and(|(min, max)| max <= min);
    if is_empty || plateau < 0.0 {
        return Err(CompileError::new(format!("empty range {json}")));
    }
    if let Some(source) = object.get_mut("source") {
        prepare(source)?;
    }
    if let Some(distribution) = object.get_mut("distribution") {
        for entry in distribution.as_array_mut().into_iter().flatten() {
            if let Some(data) = entry.get_mut("data") {
                prepare(data)?;
            }
        }
        total_weight(distribution)?;
    }
    Ok(())
}

/// The sum of a weighted list's weights, which Java wants positive.
pub fn total_weight(distribution: &Value) -> Result<i32> {
    distribution
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            let weight = entry.get("weight")?.as_i64()?;
            i32::try_from(weight).ok().filter(|weight| *weight >= 0)
        })
        .try_fold(0i32, |total, weight| total.checked_add(weight?))
        .filter(|total| *total > 0)
        .ok_or_else(|| CompileError::new(format!("invalid weights in {distribution}")))
}
