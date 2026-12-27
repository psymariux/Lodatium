//! Converts datapack JSON item component patches into `ItemStack` component patches.
//!
//! Shared across recipe results, item modifiers (`set_components`), loot generation,
//! and protocol serialization (`CRecipeBookAdd` / `CUpdateRecipes`).

use lodatium_data::data_component::DataComponent;
use lodatium_data::data_component_impl::{
    CustomDataImpl, CustomNameImpl, DataComponentImpl, DyedColorImpl, EnchantmentsImpl,
    ItemNameImpl, LoreImpl, PotionContentsImpl, StoredEnchantmentsImpl, UnbreakableImpl, read_data,
};
use lodatium_data::item_stack::ItemStack;
use lodatium_data::potion::Potion;
use lodatium_nbt::compound::NbtCompound;
use lodatium_nbt::tag::NbtTag;
use lodatium_util::text::TextComponent;
use serde_json::{Map, Value};
use std::borrow::Cow;

/// Applies a Minecraft JSON component patch object (`"minecraft:foo": value`, `"!minecraft:bar": {}`)
/// onto `stack.patch`.
///
/// Returns the number of component entries applied (additions or removals).
pub fn apply_json_components_to_stack(
    stack: &mut ItemStack,
    components: &Map<String, Value>,
) -> usize {
    let mut applied = 0;
    for (raw_key, value) in components {
        if let Some(removed_key) = raw_key.strip_prefix('!') {
            let name = removed_key
                .strip_prefix("minecraft:")
                .unwrap_or(removed_key);
            if let Some(comp) = DataComponent::try_from_name(name) {
                stack.patch.retain(|(id, _)| *id != comp);
                stack.patch.push((comp, None));
                applied += 1;
            }
            continue;
        }
        let name = raw_key.strip_prefix("minecraft:").unwrap_or(raw_key);
        let Some(comp) = DataComponent::try_from_name(name) else {
            continue;
        };
        if let Some(parsed) = parse_component_from_json(comp, value) {
            stack.patch.retain(|(id, _)| *id != comp);
            stack.patch.push((comp, Some(parsed)));
            applied += 1;
        }
    }
    applied
}

/// Parses a single `DataComponent` from a datapack JSON value into a `Box<dyn DataComponentImpl>`.
#[must_use]
pub fn parse_component_from_json(
    comp: DataComponent,
    value: &Value,
) -> Option<Box<dyn DataComponentImpl>> {
    match comp {
        DataComponent::CustomName => {
            let text: TextComponent = serde_json::from_value(value.clone()).ok()?;
            Some(CustomNameImpl { name: text }.to_dyn())
        }
        DataComponent::ItemName => {
            let name = if let Some(s) = value.as_str() {
                s.to_owned()
            } else if let Some(t) = value.get("translate").and_then(Value::as_str) {
                t.to_owned()
            } else if let Some(t) = value.get("text").and_then(Value::as_str) {
                t.to_owned()
            } else {
                let text: TextComponent = serde_json::from_value(value.clone()).ok()?;
                text.to_pretty_console()
            };
            Some(
                ItemNameImpl {
                    name: Cow::Owned(name),
                }
                .to_dyn(),
            )
        }
        DataComponent::Lore => {
            let arr = value.as_array()?;
            let mut lines = Vec::with_capacity(arr.len());
            for item in arr {
                let text: TextComponent = serde_json::from_value(item.clone()).ok()?;
                lines.push(text);
            }
            Some(LoreImpl { lines }.to_dyn())
        }
        DataComponent::Unbreakable => Some(UnbreakableImpl.to_dyn()),
        DataComponent::CustomData => {
            let compound = match value {
                Value::Object(map) => json_map_to_nbt_compound(map),
                Value::String(s) => serde_json::from_str::<Map<String, Value>>(s)
                    .ok()
                    .map(|map| json_map_to_nbt_compound(&map))
                    .or_else(|| parse_simple_snbt_compound(s))?,
                _ => return None,
            };
            Some(CustomDataImpl { data: compound }.to_dyn())
        }
        DataComponent::Enchantments => {
            let list = parse_enchantments_json(value)?;
            Some(
                EnchantmentsImpl {
                    enchantment: Cow::Owned(list),
                }
                .to_dyn(),
            )
        }
        DataComponent::StoredEnchantments => {
            let list = parse_enchantments_json(value)?;
            Some(
                StoredEnchantmentsImpl {
                    enchantment: Cow::Owned(list),
                }
                .to_dyn(),
            )
        }
        DataComponent::PotionContents => parse_potion_contents_json(value),
        DataComponent::DyedColor => {
            let rgb = value
                .as_i64()
                .or_else(|| value.get("rgb").and_then(Value::as_i64))?;
            Some(DyedColorImpl { rgb: rgb as i32 }.to_dyn())
        }
        _ => {
            let nbt = json_value_to_nbt_tag(value)?;
            read_data(comp, &nbt)
        }
    }
}

fn parse_enchantments_json(
    value: &Value,
) -> Option<Vec<(&'static lodatium_data::Enchantment, i32)>> {
    let obj = value.as_object()?;
    let levels_obj = obj.get("levels").and_then(Value::as_object).unwrap_or(obj);
    let mut list = Vec::with_capacity(levels_obj.len());
    for (name, lvl) in levels_obj {
        let Some(level) = lvl.as_i64().and_then(|v| i32::try_from(v).ok()) else {
            continue;
        };
        let key = name.strip_prefix("minecraft:").unwrap_or(name);
        if let Some(enc) = lodatium_data::Enchantment::from_name(key)
            .or_else(|| lodatium_data::Enchantment::from_name(name))
        {
            list.push((enc, level));
        }
    }
    Some(list)
}

fn parse_potion_contents_json(value: &Value) -> Option<Box<dyn DataComponentImpl>> {
    if let Some(potion_name) = value.as_str() {
        let key = potion_name
            .strip_prefix("minecraft:")
            .unwrap_or(potion_name);
        let potion = Potion::from_name(key)?;
        return Some(
            PotionContentsImpl {
                potion_id: Some(i32::from(potion.id)),
                custom_color: None,
                custom_effects: Vec::new(),
                custom_name: None,
            }
            .to_dyn(),
        );
    }
    let obj = value.as_object()?;
    let mut nbt = json_map_to_nbt_compound(obj);
    if let Some(potion_name) = obj.get("potion").and_then(Value::as_str) {
        let key = potion_name
            .strip_prefix("minecraft:")
            .unwrap_or(potion_name);
        if let Some(potion) = Potion::from_name(key) {
            nbt.put_int("potion", i32::from(potion.id));
        }
    }
    PotionContentsImpl::read_data(&NbtTag::Compound(nbt)).map(DataComponentImpl::to_dyn)
}

/// Converts a JSON value into an [`NbtTag`] suitable for component deserialization.
#[must_use]
pub fn json_value_to_nbt_tag(value: &Value) -> Option<NbtTag> {
    match value {
        Value::Null => None,
        Value::Bool(b) => Some(NbtTag::Byte(i8::from(*b))),
        Value::Number(n) => n.as_i64().map_or_else(
            || {
                n.as_u64().map_or_else(
                    || n.as_f64().map(|f| NbtTag::Float(f as f32)),
                    |u| Some(i32::try_from(u).map_or(NbtTag::Long(u as i64), NbtTag::Int)),
                )
            },
            |i| Some(i32::try_from(i).map_or(NbtTag::Long(i), NbtTag::Int)),
        ),
        Value::String(s) => Some(NbtTag::String(s.clone().into_boxed_str())),
        Value::Array(arr) => {
            let items: Vec<NbtTag> = arr.iter().filter_map(json_value_to_nbt_tag).collect();
            Some(NbtTag::List(items))
        }
        Value::Object(map) => Some(NbtTag::Compound(json_map_to_nbt_compound(map))),
    }
}

/// Converts a JSON object map into an [`NbtCompound`].
#[must_use]
pub fn json_map_to_nbt_compound(map: &Map<String, Value>) -> NbtCompound {
    let mut compound = NbtCompound::new();
    for (k, v) in map {
        if let Some(tag) = json_value_to_nbt_tag(v) {
            compound.put(k, tag);
        }
    }
    compound
}

/// Minimal fallback parser for simple flat SNBT compounds like `{CustomTag:1b,name:"foo"}`.
fn parse_simple_snbt_compound(raw: &str) -> Option<NbtCompound> {
    let inner = raw.trim().strip_prefix('{')?.strip_suffix('}')?.trim();
    let mut compound = NbtCompound::new();
    if inner.is_empty() {
        return Some(compound);
    }
    for part in inner.split(',') {
        let (k, v) = part.split_once(':')?;
        let key = k.trim().trim_matches('"').trim_matches('\'');
        let val = v.trim();
        if val.eq_ignore_ascii_case("true") {
            compound.put_byte(key, 1);
        } else if val.eq_ignore_ascii_case("false") {
            compound.put_byte(key, 0);
        } else if let Some(b) = val
            .strip_suffix(['b', 'B'])
            .and_then(|s| s.parse::<i8>().ok())
        {
            compound.put_byte(key, b);
        } else if let Some(s) = val
            .strip_suffix(['s', 'S'])
            .and_then(|s| s.parse::<i16>().ok())
        {
            compound.put_short(key, s);
        } else if let Some(l) = val
            .strip_suffix(['l', 'L'])
            .and_then(|s| s.parse::<i64>().ok())
        {
            compound.put_long(key, l);
        } else if let Some(f) = val
            .strip_suffix(['f', 'F'])
            .and_then(|s| s.parse::<f32>().ok())
        {
            compound.put_float(key, f);
        } else if let Some(d) = val
            .strip_suffix(['d', 'D'])
            .and_then(|s| s.parse::<f64>().ok())
        {
            compound.put_double(key, d);
        } else if let Ok(i) = val.parse::<i32>() {
            compound.put_int(key, i);
        } else if let Ok(f) = val.parse::<f64>() {
            compound.put_double(key, f);
        } else {
            let unquoted = val.trim_matches('"').trim_matches('\'');
            compound.put_string(key, unquoted.to_owned());
        }
    }
    Some(compound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lodatium_data::item::Item;

    #[test]
    fn applies_components_and_removals_to_item_stack() {
        let mut stack = ItemStack::new(1, &Item::DIAMOND_SWORD);
        let json = serde_json::json!({
            "minecraft:custom_name": {"text": "Excalibur", "color": "gold"},
            "minecraft:enchantments": {"minecraft:sharpness": 5},
            "minecraft:unbreakable": {},
            "minecraft:custom_data": {"legendary": 1},
            "!minecraft:attribute_modifiers": {}
        });
        let applied = apply_json_components_to_stack(&mut stack, json.as_object().unwrap());
        assert_eq!(applied, 5);
        assert!(stack.get_data_component::<CustomNameImpl>().is_some());
        assert!(stack.get_data_component::<UnbreakableImpl>().is_some());
        assert!(stack.get_data_component::<CustomDataImpl>().is_some());
        assert_eq!(
            stack.get_enchantment_level(&lodatium_data::Enchantment::SHARPNESS),
            5
        );
        assert!(
            stack
                .patch
                .iter()
                .any(|(id, val)| *id == DataComponent::AttributeModifiers && val.is_none())
        );
    }
}
