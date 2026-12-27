//! Leaf JSON values of worldgen files: blocks, states, tags, numbers.
//!
//! Decoded features keep `&'static` slices and names like the generated built-in ones; they are
//! interned so each distinct value is leaked once, however many reloads decode it.

use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::LazyLock;

use dashmap::DashSet;
use lodatium_data::block_properties::Property;
use lodatium_data::tag::{self, RegistryKey};
use lodatium_data::{Block, BlockDirection, BlockId, BlockState};
use lodatium_util::HeightMap;
use lodatium_util::math::float_provider::FloatProvider;
use lodatium_util::math::int_provider::{
    BiasedToBottomIntProvider, ClampedIntProvider, ClampedNormalIntProvider, ConstantIntProvider,
    IntProvider, NormalIntProvider, TrapezoidIntProvider, UniformIntProvider,
    VeryBiasedToBottomIntProvider, WeightedEntry, WeightedListIntProvider,
};
use lodatium_util::math::vector3::Vector3;
use lodatium_util::y_offset::{AboveBottom, Absolute, BelowTop, RelativeToSeaLevel, YOffset};
use serde_json::Value;

use crate::block::BlockStateCodec;

pub type Decoded<T> = Result<T, String>;

pub fn strip(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

/// The `type` of a dispatched object, without the `minecraft:` namespace.
pub fn kind(value: &Value) -> &str {
    value.get("type").and_then(Value::as_str).map_or("", strip)
}

pub fn field<'a>(value: &'a Value, key: &str) -> Decoded<&'a Value> {
    value
        .get(key)
        .ok_or_else(|| format!("missing field '{key}'"))
}

pub fn string<'a>(value: &'a Value, key: &str) -> Decoded<&'a str> {
    field(value, key)?
        .as_str()
        .ok_or_else(|| format!("'{key}' must be a string"))
}

pub fn array<'a>(value: &'a Value, key: &str) -> Decoded<&'a Vec<Value>> {
    field(value, key)?
        .as_array()
        .ok_or_else(|| format!("'{key}' must be a list"))
}

/// Decodes every element of the list `key`, or an empty list when it is absent.
pub fn list_or_empty<T>(
    value: &Value,
    key: &str,
    decode: impl FnMut(&Value) -> Decoded<T>,
) -> Decoded<Vec<T>> {
    if value.get(key).is_none() {
        return Ok(Vec::new());
    }
    array(value, key)?.iter().map(decode).collect()
}

fn check_int(value: &Value, key: &str, range: &RangeInclusive<i32>) -> Decoded<i32> {
    value
        .as_i64()
        // Vanilla's int codec truncates a decimal number.
        .or_else(|| value.as_f64().map(|n| n as i64))
        .and_then(|n| i32::try_from(n).ok())
        .filter(|n| range.contains(n))
        .ok_or_else(|| format!("'{key}' must be an integer in {range:?}, got {value}"))
}

pub fn int(value: &Value, key: &str, range: RangeInclusive<i32>) -> Decoded<i32> {
    check_int(field(value, key)?, key, &range)
}

pub fn int_or(value: &Value, key: &str, default: i32, range: RangeInclusive<i32>) -> Decoded<i32> {
    value
        .get(key)
        .map_or(Ok(default), |v| check_int(v, key, &range))
}

pub fn double(value: &Value, key: &str) -> Decoded<f64> {
    field(value, key)?
        .as_f64()
        .ok_or_else(|| format!("'{key}' must be a number"))
}

pub fn double_or(value: &Value, key: &str, default: f64) -> Decoded<f64> {
    if value.get(key).is_some() {
        double(value, key)
    } else {
        Ok(default)
    }
}

pub fn float(value: &Value, key: &str) -> Decoded<f32> {
    Ok(double(value, key)? as f32)
}

pub fn float_or(value: &Value, key: &str, default: f32) -> Decoded<f32> {
    Ok(double_or(value, key, f64::from(default))? as f32)
}

pub fn bool_or(value: &Value, key: &str, default: bool) -> Decoded<bool> {
    value.get(key).map_or(Ok(default), |v| {
        v.as_bool()
            .ok_or_else(|| format!("'{key}' must be a boolean"))
    })
}

pub fn vec3(value: &Value, limit: i32) -> Decoded<Vector3<i32>> {
    let parts = value
        .as_array()
        .filter(|a| a.len() == 3)
        .ok_or_else(|| format!("expected [x, y, z], got {value}"))?;
    let at = |i: usize| check_int(&parts[i], "offset", &(-limit..=limit));
    Ok(Vector3::new(at(0)?, at(1)?, at(2)?))
}

pub fn direction(value: &Value) -> Decoded<BlockDirection> {
    match value.as_str() {
        Some("down") => Ok(BlockDirection::Down),
        Some("up") => Ok(BlockDirection::Up),
        Some("north") => Ok(BlockDirection::North),
        Some("south") => Ok(BlockDirection::South),
        Some("west") => Ok(BlockDirection::West),
        Some("east") => Ok(BlockDirection::East),
        _ => Err(format!("unknown direction {value}")),
    }
}

pub fn heightmap(value: &Value) -> Decoded<HeightMap> {
    match value.as_str() {
        Some("WORLD_SURFACE_WG") => Ok(HeightMap::WorldSurfaceWg),
        Some("WORLD_SURFACE") => Ok(HeightMap::WorldSurface),
        Some("OCEAN_FLOOR_WG") => Ok(HeightMap::OceanFloorWg),
        Some("OCEAN_FLOOR") => Ok(HeightMap::OceanFloor),
        Some("MOTION_BLOCKING") => Ok(HeightMap::MotionBlocking),
        Some("MOTION_BLOCKING_NO_LEAVES") => Ok(HeightMap::MotionBlockingNoLeaves),
        _ => Err(format!("unknown heightmap {value}")),
    }
}

pub fn intern_str(text: &str) -> &'static str {
    static INTERNED: LazyLock<DashSet<&'static str>> = LazyLock::new(DashSet::new);
    if let Some(found) = INTERNED.get(text) {
        return *found;
    }
    let leaked: &'static str = Box::leak(text.into());
    INTERNED.insert(leaked);
    leaked
}

pub fn intern_ids(ids: Vec<u16>) -> &'static [u16] {
    static INTERNED: LazyLock<DashSet<&'static [u16]>> = LazyLock::new(DashSet::new);
    if let Some(found) = INTERNED.get(ids.as_slice()) {
        return *found;
    }
    let leaked: &'static [u16] = Box::leak(ids.into_boxed_slice());
    INTERNED.insert(leaked);
    leaked
}

/// A block tag by name. Tags only a datapack defines have no static entries and are looked up by
/// name in the runtime tags.
pub fn block_tag(name: &str) -> Decoded<tag::Tag> {
    let name = name.strip_prefix('#').unwrap_or(name);
    let full = if name.contains(':') {
        intern_str(name)
    } else {
        intern_str(&format!("minecraft:{name}"))
    };
    let names = tag::get_tag_values(RegistryKey::Block, full);
    let ids = tag::get_tag_ids(RegistryKey::Block, full);
    if ids.is_none()
        && lodatium_data::tag_runtime::get_tag_ids_resolved(RegistryKey::Block, full).is_none()
    {
        return Err(format!("unknown block tag #{full}"));
    }
    Ok(tag::Tag(names.unwrap_or(&[]), ids.unwrap_or(&[]), full))
}

pub fn block(name: &str) -> Decoded<&'static Block> {
    Block::from_name(name).ok_or_else(|| format!("unknown block {name}"))
}

/// A block set: an id, a `#tag`, or a list of them.
pub fn block_list(value: &Value) -> Decoded<Vec<&'static Block>> {
    match value {
        Value::String(name) if name.starts_with('#') => {
            let tag = block_tag(name)?;
            let ids = lodatium_data::tag_runtime::get_tag_ids_resolved(RegistryKey::Block, tag.2)
                .unwrap_or_else(|| tag.1.to_vec());
            Ok(ids
                .into_iter()
                .filter_map(BlockId::new)
                .map(Block::from_id)
                .collect())
        }
        Value::String(name) => Ok(vec![block(name)?]),
        Value::Array(entries) => {
            let mut blocks = Vec::new();
            for entry in entries {
                // A list inside a list is not a block set, and would recurse without limit.
                if !entry.is_string() {
                    return Err(format!("expected a block, got {}", entry_kind(entry)));
                }
                blocks.extend(block_list(entry)?);
            }
            Ok(blocks)
        }
        _ => Err(format!("expected a block list, got {value}")),
    }
}

const fn entry_kind(value: &Value) -> &'static str {
    match value {
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
        _ => "another value",
    }
}

pub fn block_ids(value: &Value) -> Decoded<Vec<BlockId>> {
    Ok(block_list(value)?.into_iter().map(|b| b.id).collect())
}

pub fn static_block_ids(value: &Value) -> Decoded<&'static [u16]> {
    Ok(intern_ids(
        block_list(value)?
            .into_iter()
            .map(|b| b.id.as_u16())
            .collect(),
    ))
}

/// A state written as an id, `{id, properties}` or the older `{Name, Properties}`.
pub fn state_codec(value: &Value) -> Decoded<BlockStateCodec> {
    let name = value
        .as_str()
        .or_else(|| {
            value
                .get("id")
                .or_else(|| value.get("Name"))
                .and_then(Value::as_str)
        })
        .ok_or_else(|| format!("expected a block state, got {value}"))?;
    let block = block(name)?;
    let mut properties = HashMap::new();
    if let Some(map) = value
        .get("properties")
        .or_else(|| value.get("Properties"))
        .and_then(Value::as_object)
        // `from_properties` panics on a block without any.
        && block.properties(block.default_state.id).is_some()
    {
        for (key, entry) in map {
            let text = entry
                .as_str()
                .ok_or_else(|| format!("property '{key}' of {name} must be a string"))?;
            if Property::from_str_pair(key, text).is_none() {
                return Err(format!("unknown property {key}={text} of {name}"));
            }
            properties.insert(key.clone(), text.to_owned());
        }
    }
    Ok(BlockStateCodec {
        name: block,
        properties: (!properties.is_empty()).then_some(properties),
    })
}

pub fn block_state(value: &Value) -> Decoded<&'static BlockState> {
    Ok(state_codec(value)?.get_state())
}

pub fn block_states(value: &Value, key: &str) -> Decoded<Vec<&'static BlockState>> {
    let states: Vec<_> = array(value, key)?
        .iter()
        .map(block_state)
        .collect::<Decoded<_>>()?;
    if states.is_empty() {
        return Err(format!("'{key}' must not be empty"));
    }
    Ok(states)
}

pub fn y_offset(value: &Value) -> Decoded<YOffset> {
    let read = |key: &str| value.get(key).and_then(Value::as_i64);
    let narrow = || format!("vertical anchor out of range: {value}");
    if let Some(n) = read("absolute") {
        let absolute = i16::try_from(n).map_err(|_| narrow())?;
        Ok(YOffset::Absolute(Absolute { absolute }))
    } else if let Some(n) = read("above_bottom") {
        let above_bottom = i8::try_from(n).map_err(|_| narrow())?;
        Ok(YOffset::AboveBottom(AboveBottom { above_bottom }))
    } else if let Some(n) = read("below_top") {
        let below_top = i8::try_from(n).map_err(|_| narrow())?;
        Ok(YOffset::BelowTop(BelowTop { below_top }))
    } else if let Some(n) = read("relative_to_sea_level") {
        let relative_to_sea_level = i16::try_from(n).map_err(|_| narrow())?;
        Ok(YOffset::RelativeToSeaLevel(RelativeToSeaLevel {
            relative_to_sea_level,
        }))
    } else {
        Err(format!("expected a vertical anchor, got {value}"))
    }
}

/// An int provider whose whole output fits `range`, like vanilla's `IntProviders.codec`.
pub fn int_provider(value: &Value, range: RangeInclusive<i32>) -> Decoded<IntProvider> {
    let provider = unchecked_int_provider(value, 0)?;
    if !range.contains(&provider.get_min()) || !range.contains(&provider.get_max()) {
        return Err(format!("int provider outside {range:?}: {value}"));
    }
    Ok(provider)
}

pub fn int_provider_field(
    value: &Value,
    key: &str,
    range: RangeInclusive<i32>,
) -> Decoded<IntProvider> {
    int_provider(field(value, key)?, range).map_err(|e| format!("'{key}': {e}"))
}

fn unchecked_int_provider(value: &Value, depth: u8) -> Decoded<IntProvider> {
    const ANY: RangeInclusive<i32> = i32::MIN..=i32::MAX;
    if value.is_number() {
        return Ok(IntProvider::Constant(check_int(value, "value", &ANY)?));
    }
    if depth > 8 {
        return Err("int provider nested too deeply".to_owned());
    }
    // Packs before 1.20.5 nest the bounds under `value`.
    let body = value
        .get("value")
        .filter(|v| v.is_object())
        .unwrap_or(value);
    let bounds = |min_key: &str, max_key: &str| -> Decoded<(i32, i32)> {
        let min = int(body, min_key, ANY)?;
        let max = int(body, max_key, ANY)?;
        if min > max {
            return Err(format!("empty int range {min}..{max}"));
        }
        // Sampling takes `max - min + 1` and may negate `min`, which both have to fit in an int.
        if min == i32::MIN || max.checked_sub(min).is_none_or(|span| span == i32::MAX) {
            return Err(format!("int range {min}..{max} is too wide"));
        }
        Ok((min, max))
    };
    let provider = match kind(value) {
        "constant" => NormalIntProvider::Constant(ConstantIntProvider {
            value: int(value, "value", ANY)?,
        }),
        "uniform" => {
            let (min_inclusive, max_inclusive) = bounds("min_inclusive", "max_inclusive")?;
            NormalIntProvider::Uniform(UniformIntProvider {
                min_inclusive,
                max_inclusive,
            })
        }
        "biased_to_bottom" => {
            let (min_inclusive, max_inclusive) = bounds("min_inclusive", "max_inclusive")?;
            NormalIntProvider::BiasedToBottom(BiasedToBottomIntProvider {
                min_inclusive,
                max_inclusive,
            })
        }
        "very_biased_to_bottom" => {
            let (min_inclusive, max_inclusive) = bounds("min_inclusive", "max_inclusive")?;
            NormalIntProvider::VeryBiasedToBottom(VeryBiasedToBottomIntProvider {
                min_inclusive,
                max_inclusive,
                inner: int_or(body, "inner", 1, 1..=i32::MAX)?,
            })
        }
        "clamped" => {
            let (min_inclusive, max_inclusive) = bounds("min_inclusive", "max_inclusive")?;
            NormalIntProvider::Clamped(ClampedIntProvider {
                source: Box::new(unchecked_int_provider(field(body, "source")?, depth + 1)?),
                min_inclusive,
                max_inclusive,
            })
        }
        "trapezoid" => {
            let (min_inclusive, max_inclusive) = bounds("min", "max")?;
            NormalIntProvider::Trapezoid(TrapezoidIntProvider {
                min_inclusive,
                max_inclusive,
                plateau: int(body, "plateau", 0..=i32::MAX)?,
            })
        }
        "clamped_normal" => {
            let (min_inclusive, max_inclusive) = bounds("min_inclusive", "max_inclusive")?;
            NormalIntProvider::ClampedNormal(ClampedNormalIntProvider {
                mean: float(body, "mean")?,
                deviation: float(body, "deviation")?,
                min_inclusive,
                max_inclusive,
            })
        }
        "weighted_list" => {
            let mut total = 0i32;
            let distribution = array(value, "distribution")?
                .iter()
                .map(|entry| {
                    let weight = int(entry, "weight", 0..=i32::MAX)?;
                    total = total
                        .checked_add(weight)
                        .ok_or_else(|| "weights overflow".to_owned())?;
                    Ok(WeightedEntry {
                        data: unchecked_int_provider(field(entry, "data")?, depth + 1)?,
                        weight,
                    })
                })
                .collect::<Decoded<Vec<_>>>()?;
            if total == 0 {
                return Err("empty weighted list".to_owned());
            }
            NormalIntProvider::WeightedList(WeightedListIntProvider { distribution })
        }
        other => return Err(format!("unknown int provider '{other}'")),
    };
    Ok(IntProvider::Object(provider))
}

pub fn float_provider_field(value: &Value, key: &str) -> Decoded<FloatProvider> {
    let raw = field(value, key)?;
    let mut json = raw.clone();
    if raw.is_object()
        && let Some(map) = json.as_object_mut()
    {
        map.insert(
            "type".to_owned(),
            Value::String(format!("minecraft:{}", kind(raw))),
        );
    }
    let provider: FloatProvider =
        serde_json::from_value(json).map_err(|e| format!("'{key}': {e}"))?;
    if provider.get_min() > provider.get_max() {
        return Err(format!("'{key}': empty float range"));
    }
    Ok(provider)
}
