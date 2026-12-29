//! Full datapack `item_modifier` and `slot_source` evaluation engine.
//!
//! Consumed by `/item modify`, loot table functions (`LootFunctionKind::RawModifier`),
//! and villager trade modifiers. Supports all vanilla JE 26.4 item modifier types,
//! modifier chaining (`sequence`, JSON arrays), cross-pack `reference` with cycle protection,
//! `conditions`, `filtered`, and `slot_source` resolution.

use std::borrow::Cow;
use std::collections::HashSet;

use lodatium_data::Enchantment;
use lodatium_data::banner_pattern::BannerPattern;
use lodatium_data::data_component::DataComponent;
use lodatium_data::data_component_impl::{
    AttributeModifiersImpl, BannerPatternHolder, BannerPatternLayer, BannerPatternsImpl,
    BundleContentsImpl, ContainerImpl, ContainerLootImpl, CustomDataImpl, CustomModelDataImpl,
    CustomNameImpl, DamageImpl, EnchantmentsImpl, FireworkExplosionImpl, FireworkExplosionShape,
    FireworksImpl, InstrumentImpl, ItemNameImpl, LoreImpl, MaxDamageImpl, Modifier,
    ModifierDisplay, OminousBottleAmplifierImpl, Operation, PotionContentsImpl, ProfileImpl,
    StoredEnchantmentsImpl, TooltipDisplayImpl, WritableBookContentImpl, WrittenBookContentImpl,
    attribute_from_name, slot_from_name,
};
use lodatium_data::dye_color::DyeColor;
use lodatium_data::item::Item;
use lodatium_data::item_stack::ItemStack;
use lodatium_data::potion::Potion;
use lodatium_data::tag::RegistryKey;
use lodatium_nbt::compound::NbtCompound;
use lodatium_protocol::codec::item_components::{
    apply_json_components_to_stack, json_map_to_nbt_compound,
};
use lodatium_util::loot_table::LootNumberProvider;
use lodatium_util::random::RandomImpl;
use lodatium_util::text::TextComponent;
use serde_json::Value;

use super::{LootContextParameters, evaluate_predicate_value, predicates, smelt};

const MAX_MODIFIER_DEPTH: usize = 64;
const MAX_SLOT_SOURCE_DEPTH: usize = 64;

/// Applies a registered datapack `item_modifier` by resource ID onto `stack`.
///
/// Returns `Ok(true)` if the modifier existed and was executed (even if conditions skipped it),
/// `Err(msg)` if the modifier ID is unknown or invalid.
pub fn apply_item_modifier_by_id(
    stack: &mut ItemStack,
    modifier_id: &str,
    params: &LootContextParameters<'_>,
) -> Result<bool, String> {
    let Some(world) = params.world else {
        return Err("Item modifier requires world context".to_owned());
    };
    let Some(server) = world.server.upgrade() else {
        return Err("Server is not available".to_owned());
    };
    let Some(value) = server.datapack_manager.get_item_modifier(modifier_id) else {
        return Err(format!("Unknown item modifier '{modifier_id}'"));
    };
    let mut visited = HashSet::new();
    if let Ok(sequence) = lodatium_util::identifier::Identifier::parse(modifier_id) {
        let world_seed = server.level_info.load().world_gen_settings.seed;
        let mut sequences = server
            .random_sequences
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        apply_modifier_inner(
            stack,
            &value,
            params,
            &mut sequences.get_or_create(&sequence, world_seed).rng,
            &mut visited,
            0,
        )?;
    } else {
        let mut rng = super::context_rng(params);
        apply_modifier_inner(stack, &value, params, &mut rng, &mut visited, 0)?;
    }
    Ok(true)
}

/// Applies an inline or loaded `item_modifier` JSON value (single object or array of modifiers)
/// onto `stack`.
pub fn apply_item_modifier_json(
    stack: &mut ItemStack,
    value: &Value,
    params: &LootContextParameters<'_>,
) -> Result<(), String> {
    let mut rng = super::context_rng(params);
    let mut visited = HashSet::new();
    apply_modifier_inner(stack, value, params, &mut rng, &mut visited, 0)
}

pub(super) fn apply_item_modifier_with_rng(
    stack: &mut ItemStack,
    value: &Value,
    params: &LootContextParameters<'_>,
    rng: &mut impl RandomImpl,
) -> Result<(), String> {
    let mut visited = HashSet::new();
    apply_modifier_inner(stack, value, params, rng, &mut visited, 0)
}

#[allow(clippy::too_many_lines)]
fn apply_modifier_inner(
    stack: &mut ItemStack,
    value: &Value,
    params: &LootContextParameters<'_>,
    rng: &mut impl RandomImpl,
    visited: &mut HashSet<String>,
    depth: usize,
) -> Result<(), String> {
    if depth >= MAX_MODIFIER_DEPTH {
        return Err("Item modifier recursion limit exceeded".to_owned());
    }
    if stack.is_empty() {
        return Ok(());
    }

    if let Some(arr) = value.as_array() {
        for item in arr {
            apply_modifier_inner(stack, item, params, rng, visited, depth + 1)?;
            if stack.is_empty() {
                break;
            }
        }
        return Ok(());
    }

    let obj = value
        .as_object()
        .ok_or_else(|| "Item modifier must be a JSON object or array".to_owned())?;

    // Check optional `conditions` gate before applying this modifier.
    if let Some(conditions) = obj.get("conditions").or_else(|| obj.get("condition"))
        && !evaluate_predicate_value(conditions, params)
    {
        return Ok(());
    }

    let raw_fn = obj
        .get("function")
        .or_else(|| obj.get("type"))
        .and_then(Value::as_str)
        .ok_or_else(|| "Item modifier missing 'function' field".to_owned())?;
    let kind = raw_fn.strip_prefix("minecraft:").unwrap_or(raw_fn);

    match kind {
        "sequence" => {
            if let Some(functions) = obj.get("functions").and_then(Value::as_array) {
                for func in functions {
                    apply_modifier_inner(stack, func, params, rng, visited, depth + 1)?;
                    if stack.is_empty() {
                        break;
                    }
                }
            }
        }
        "reference" => {
            let name = obj
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| "reference modifier missing 'name'".to_owned())?;
            let full_id = if name.contains(':') {
                name.to_owned()
            } else {
                format!("minecraft:{name}")
            };
            if !visited.insert(full_id.clone()) {
                return Err(format!("Circular item modifier reference '{full_id}'"));
            }
            let target = params
                .world
                .and_then(|w| w.server.upgrade())
                .and_then(|s| s.datapack_manager.get_item_modifier(&full_id));
            let res = target.map_or_else(
                || Err(format!("Unknown referenced item modifier '{full_id}'")),
                |ref_val| apply_modifier_inner(stack, &ref_val, params, rng, visited, depth + 1),
            );
            visited.remove(&full_id);
            res?;
        }
        "filtered" => {
            let matches = obj
                .get("item_filter")
                .is_none_or(|filter| predicates::item_matches(stack, filter));
            let branch = if matches {
                obj.get("modifier").or_else(|| obj.get("on_pass"))
            } else {
                obj.get("on_fail")
            };
            if let Some(branch_val) = branch {
                apply_modifier_inner(stack, branch_val, params, rng, visited, depth + 1)?;
            }
        }
        "discard" => {
            *stack = ItemStack::EMPTY.clone();
        }
        "set_item" => {
            if let Some(raw_item) = obj.get("item").and_then(Value::as_str) {
                let key = raw_item.strip_prefix("minecraft:").unwrap_or(raw_item);
                if let Some(new_item) = Item::from_registry_key(key) {
                    let count = stack.item_count;
                    let patch = std::mem::take(&mut stack.patch);
                    let mut next = ItemStack::new(count, new_item);
                    next.patch = patch;
                    *stack = next;
                }
            }
        }
        "set_components" => {
            if let Some(components) = obj.get("components").and_then(Value::as_object) {
                apply_json_components_to_stack(stack, components);
            }
        }
        "set_count" => {
            if let Some(count_val) = obj.get("count")
                && let Some(delta) = eval_number_provider_int(count_val, params, rng)
            {
                let add = obj.get("add").and_then(Value::as_bool).unwrap_or(false);
                let next = if add {
                    i32::from(stack.item_count).saturating_add(delta)
                } else {
                    delta
                };
                if next <= 0 {
                    *stack = ItemStack::EMPTY.clone();
                } else {
                    stack.item_count =
                        next.min(i32::from(stack.get_max_stack_size().max(99))) as u8;
                }
            }
        }
        "limit_count" => {
            if let Some(limit) = obj.get("limit") {
                let mut count = i32::from(stack.item_count);
                if let Some(fixed) = limit.as_i64() {
                    count = fixed as i32;
                } else if let Some(lim_obj) = limit.as_object() {
                    if let Some(min_v) = lim_obj
                        .get("min")
                        .and_then(|v| eval_number_provider_int(v, params, rng))
                    {
                        count = count.max(min_v);
                    }
                    if let Some(max_v) = lim_obj
                        .get("max")
                        .and_then(|v| eval_number_provider_int(v, params, rng))
                    {
                        count = count.min(max_v);
                    }
                }
                if count <= 0 {
                    *stack = ItemStack::EMPTY.clone();
                } else {
                    stack.item_count = count.min(99) as u8;
                }
            }
        }
        "set_name" => {
            if let Some(name_val) = obj.get("name") {
                let target_item_name = obj
                    .get("target")
                    .and_then(Value::as_str)
                    .is_some_and(|t| t == "item_name");
                if target_item_name {
                    let text = name_val.as_str().map_or_else(
                        || {
                            name_val
                                .get("translate")
                                .and_then(Value::as_str)
                                .or_else(|| name_val.get("text").and_then(Value::as_str))
                                .map_or_else(
                                    || {
                                        serde_json::from_value::<TextComponent>(name_val.clone())
                                            .map_or_else(
                                                |_| name_val.to_string(),
                                                TextComponent::to_pretty_console,
                                            )
                                    },
                                    ToOwned::to_owned,
                                )
                        },
                        ToOwned::to_owned,
                    );
                    stack.set_data_component(ItemNameImpl {
                        name: Cow::Owned(text),
                    });
                } else if let Ok(component) =
                    serde_json::from_value::<TextComponent>(name_val.clone())
                {
                    stack.set_data_component(CustomNameImpl { name: component });
                }
            }
        }
        "set_lore" => {
            if let Some(lore_arr) = obj.get("lore").and_then(Value::as_array) {
                let new_lines: Vec<TextComponent> = lore_arr
                    .iter()
                    .filter_map(|v| serde_json::from_value::<TextComponent>(v.clone()).ok())
                    .collect();
                let mode = obj
                    .get("mode")
                    .and_then(Value::as_str)
                    .unwrap_or("replace_all");
                let mut existing = stack
                    .get_data_component::<LoreImpl>()
                    .map(|l| l.lines.clone())
                    .unwrap_or_default();
                match mode {
                    "append" => existing.extend(new_lines),
                    "insert" => {
                        let offset =
                            obj.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
                        let pos = offset.min(existing.len());
                        existing.splice(pos..pos, new_lines);
                    }
                    "replace_section" => {
                        let offset =
                            obj.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
                        let size = obj
                            .get("size")
                            .and_then(Value::as_u64)
                            .map_or(new_lines.len(), |s| s as usize);
                        let start = offset.min(existing.len());
                        let end = start.saturating_add(size).min(existing.len());
                        existing.splice(start..end, new_lines);
                    }
                    _ => existing = new_lines,
                }
                stack.set_data_component(LoreImpl { lines: existing });
            }
        }
        "set_damage" => {
            if let Some(dmg_val) = obj.get("damage")
                && let Some(delta) = eval_number_provider_float(dmg_val, params, rng)
            {
                let max_damage = stack
                    .get_data_component::<MaxDamageImpl>()
                    .map_or(0, |d| d.max_damage);
                if max_damage > 0 {
                    let add = obj.get("add").and_then(Value::as_bool).unwrap_or(false);
                    let base = if add {
                        let cur = stack
                            .get_data_component::<DamageImpl>()
                            .map_or(0, |d| d.damage);
                        1.0 - (cur as f32 / max_damage as f32)
                    } else {
                        0.0
                    };
                    let remaining = (delta + base).clamp(0.0, 1.0);
                    let new_damage = ((1.0 - remaining) * max_damage as f32).floor() as i32;
                    stack.set_data_component(DamageImpl { damage: new_damage });
                }
            }
        }
        "set_custom_data" => {
            if let Some(tag_val) = obj.get("tag") {
                let incoming = match tag_val {
                    Value::Object(map) => Some(json_map_to_nbt_compound(map)),
                    Value::String(s) => serde_json::from_str::<serde_json::Map<String, Value>>(s)
                        .ok()
                        .map(|m| json_map_to_nbt_compound(&m)),
                    _ => None,
                };
                if let Some(incoming) = incoming {
                    let mut merged = stack
                        .get_data_component::<CustomDataImpl>()
                        .map(|c| c.data.clone())
                        .unwrap_or_default();
                    merge_nbt_compound(&mut merged, &incoming);
                    stack.set_data_component(CustomDataImpl { data: merged });
                }
            }
        }
        "set_custom_model_data" => {
            let mut cmd = stack
                .get_data_component::<CustomModelDataImpl>()
                .cloned()
                .unwrap_or(CustomModelDataImpl {
                    floats: Vec::new(),
                    flags: Vec::new(),
                    strings: Vec::new(),
                    colors: Vec::new(),
                });
            if let Some(legacy_val) = obj.get("value").and_then(parse_number_provider) {
                cmd.floats = vec![sample_float(legacy_val, rng)];
            }
            if let Some(floats) = obj.get("floats") {
                apply_list_op_f32(&mut cmd.floats, floats, rng);
            }
            if let Some(flags) = obj.get("flags") {
                apply_list_op_bool(&mut cmd.flags, flags);
            }
            if let Some(strings) = obj.get("strings") {
                apply_list_op_string(&mut cmd.strings, strings);
            }
            if let Some(colors) = obj.get("colors") {
                apply_list_op_i32(&mut cmd.colors, colors, rng);
            }
            stack.set_data_component(cmd);
        }
        "set_enchantments" => {
            if let Some(map) = obj.get("enchantments").and_then(Value::as_object) {
                let add = obj.get("add").and_then(Value::as_bool).unwrap_or(false);
                if stack.item == &Item::BOOK {
                    let count = stack.item_count;
                    let patch = std::mem::take(&mut stack.patch);
                    let mut next = ItemStack::new(count, &Item::ENCHANTED_BOOK);
                    next.patch = patch;
                    *stack = next;
                }
                let use_stored = stack.item == &Item::ENCHANTED_BOOK;
                let mut list: Vec<(&'static Enchantment, i32)> = if use_stored {
                    stack
                        .get_data_component::<StoredEnchantmentsImpl>()
                        .map(|c| c.enchantment.to_vec())
                        .unwrap_or_default()
                } else {
                    stack
                        .get_data_component::<EnchantmentsImpl>()
                        .map(|c| c.enchantment.to_vec())
                        .unwrap_or_default()
                };
                for (name, lvl_val) in map {
                    let key = name.strip_prefix("minecraft:").unwrap_or(name);
                    let Some(enc) =
                        Enchantment::from_name(key).or_else(|| Enchantment::from_name(name))
                    else {
                        continue;
                    };
                    let Some(delta) = eval_number_provider_int(lvl_val, params, rng) else {
                        continue;
                    };
                    if let Some(existing) = list.iter_mut().find(|(e, _)| *e == enc) {
                        let next = if add { existing.1 + delta } else { delta }.clamp(0, 255);
                        if next <= 0 {
                            list.retain(|(e, _)| *e != enc);
                        } else {
                            existing.1 = next;
                        }
                    } else if delta > 0 {
                        list.push((enc, delta.clamp(1, 255)));
                    }
                }
                if use_stored {
                    stack.set_data_component(StoredEnchantmentsImpl {
                        enchantment: Cow::Owned(list),
                    });
                } else {
                    stack.set_data_component(EnchantmentsImpl {
                        enchantment: Cow::Owned(list),
                    });
                }
            }
        }
        "enchant_randomly" => {
            let only_compatible = obj
                .get("only_compatible")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let options = resolve_enchantment_options_json(obj.get("options"));
            let is_book = stack.item == &Item::BOOK;
            let candidates: Vec<&'static Enchantment> = options
                .into_iter()
                .filter(|enc| is_book || !only_compatible || enc.can_enchant(stack.item))
                .collect();
            if !candidates.is_empty() {
                let enc = candidates[rng.next_bounded_i32(candidates.len() as i32) as usize];
                let level = 1 + rng.next_bounded_i32(enc.max_level.max(1));
                let set_val = serde_json::json!({
                    "function": "minecraft:set_enchantments",
                    "enchantments": { format!("minecraft:{}", enc.name): level },
                    "add": false
                });
                apply_modifier_inner(stack, &set_val, params, rng, visited, depth + 1)?;
            }
        }
        "set_potion" => {
            if let Some(raw_id) = obj.get("id").and_then(Value::as_str) {
                let key = raw_id.strip_prefix("minecraft:").unwrap_or(raw_id);
                if let Some(potion) = Potion::from_name(key) {
                    let mut pc = stack
                        .get_data_component::<PotionContentsImpl>()
                        .cloned()
                        .unwrap_or(PotionContentsImpl {
                            potion_id: None,
                            custom_color: None,
                            custom_effects: Vec::new(),
                            custom_name: None,
                        });
                    pc.potion_id = Some(i32::from(potion.id));
                    stack.set_data_component(pc);
                }
            }
        }
        "set_ominous_bottle_amplifier" => {
            if let Some(prov) = obj.get("amplifier").and_then(parse_number_provider) {
                let amp = sample_int(prov, rng).clamp(0, 4);
                stack.set_data_component(OminousBottleAmplifierImpl { amplifier: amp });
            }
        }
        "set_instrument" => {
            if let Some(options) = obj.get("options").and_then(Value::as_str) {
                let chosen = options.strip_prefix('#').map_or_else(
                    || Some(options.to_owned()),
                    |raw_tag| {
                        let tag_key = if raw_tag.contains(':') {
                            raw_tag.to_owned()
                        } else {
                            format!("minecraft:{raw_tag}")
                        };
                        lodatium_data::tag_runtime::get_tag_values_resolved(
                            RegistryKey::Instrument,
                            &tag_key,
                        )
                        .filter(|v| !v.is_empty())
                        .map(|v| {
                            let idx = rng.next_bounded_i32(v.len() as i32) as usize;
                            let name = &v[idx];
                            if name.contains(':') {
                                name.clone()
                            } else {
                                format!("minecraft:{name}")
                            }
                        })
                    },
                );
                if let Some(instrument) = chosen {
                    stack.set_data_component(InstrumentImpl {
                        instrument: Cow::Owned(instrument),
                    });
                }
            }
        }
        "furnace_smelt" => {
            let (smelted_item, smelted_count, smelted_patch) =
                smelt(stack.item, i32::from(stack.item_count), params.world);
            let mut next = ItemStack::new(smelted_count.clamp(1, 99) as u8, smelted_item);
            if !smelted_patch.is_empty() {
                next.patch = smelted_patch;
            }
            *stack = next;
        }
        "copy_name" => {
            let source = obj.get("source").and_then(Value::as_str).unwrap_or("this");
            let entity = match source {
                "attacking_entity" | "killer" => params.killer_entity,
                "direct_attacking_entity" | "direct_killer" => params.direct_killer_entity,
                _ => params.this_entity,
            };
            if let Some(ent) = entity {
                stack.set_data_component(CustomNameImpl {
                    name: ent.get_display_name(),
                });
            }
        }
        "copy_components" => {
            // Copies selected components from entity/tool/block_entity if available.
            let include: Option<HashSet<DataComponent>> =
                obj.get("include").and_then(Value::as_array).map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .filter_map(|s| {
                            DataComponent::try_from_name(s.strip_prefix("minecraft:").unwrap_or(s))
                        })
                        .collect()
                });
            let exclude: HashSet<DataComponent> = obj
                .get("exclude")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .filter_map(|s| {
                            DataComponent::try_from_name(s.strip_prefix("minecraft:").unwrap_or(s))
                        })
                        .collect()
                })
                .unwrap_or_default();
            if let Some(tool) = &params.tool {
                for (comp, val) in &tool.patch {
                    if let Some(ref inc) = include
                        && !inc.contains(comp)
                    {
                        continue;
                    }
                    if exclude.contains(comp) {
                        continue;
                    }
                    stack.patch.retain(|(id, _)| id != comp);
                    stack
                        .patch
                        .push((*comp, val.as_ref().map(|v| v.clone_dyn())));
                }
            }
        }
        "copy_custom_data" => {
            // Copy custom data from entity/tool custom_data if present.
            if let Some(src_data) = params
                .tool
                .as_ref()
                .and_then(|t| t.get_data_component::<CustomDataImpl>())
            {
                let mut merged = stack
                    .get_data_component::<CustomDataImpl>()
                    .map(|c| c.data.clone())
                    .unwrap_or_default();
                if let Some(ops) = obj.get("ops").and_then(Value::as_array) {
                    for op in ops {
                        let Some(source_key) = op.get("source").and_then(Value::as_str) else {
                            continue;
                        };
                        let Some(target_key) = op.get("target").and_then(Value::as_str) else {
                            continue;
                        };
                        if let Some(val) = src_data.data.get(source_key) {
                            merged.put(target_key, val.clone());
                        }
                    }
                } else {
                    merge_nbt_compound(&mut merged, &src_data.data);
                }
                stack.set_data_component(CustomDataImpl { data: merged });
            }
        }
        "toggle_tooltips" => {
            if let Some(toggles) = obj.get("toggles").and_then(Value::as_object) {
                let mut display = stack
                    .get_data_component::<TooltipDisplayImpl>()
                    .cloned()
                    .unwrap_or_default();
                let mut hidden: Vec<DataComponent> = display.hidden_components.to_vec();
                for (raw_comp, show_val) in toggles {
                    let Some(show) = show_val.as_bool() else {
                        continue;
                    };
                    let name = raw_comp.strip_prefix("minecraft:").unwrap_or(raw_comp);
                    let Some(comp) = DataComponent::try_from_name(name) else {
                        continue;
                    };
                    if show {
                        hidden.retain(|c| *c != comp);
                    } else if !hidden.contains(&comp) {
                        hidden.push(comp);
                    }
                }
                display.hidden_components = Cow::Owned(hidden);
                stack.set_data_component(display);
            }
        }
        "modify_contents" => {
            let component = obj
                .get("component")
                .and_then(Value::as_str)
                .map_or("container", |s| s.strip_prefix("minecraft:").unwrap_or(s));
            if let Some(modifier) = obj.get("modifier") {
                match component {
                    "container" => {
                        if let Some(mut container) =
                            stack.get_data_component::<ContainerImpl>().cloned()
                        {
                            for (_, item) in &mut container.items {
                                apply_modifier_inner(
                                    item,
                                    modifier,
                                    params,
                                    rng,
                                    visited,
                                    depth + 1,
                                )?;
                            }
                            container.items.retain(|(_, item)| !item.is_empty());
                            stack.set_data_component(container);
                        }
                    }
                    "bundle_contents" => {
                        if let Some(mut bundle) =
                            stack.get_data_component::<BundleContentsImpl>().cloned()
                        {
                            for item in &mut bundle.items {
                                apply_modifier_inner(
                                    item,
                                    modifier,
                                    params,
                                    rng,
                                    visited,
                                    depth + 1,
                                )?;
                            }
                            bundle.items.retain(|item| !item.is_empty());
                            stack.set_data_component(bundle);
                        }
                    }
                    _ => {}
                }
            }
        }
        "fill_player_head" => apply_fill_player_head(stack, obj, params),
        "set_attributes" => apply_set_attributes(stack, obj, params, rng),
        "set_banner_pattern" => apply_set_banner_pattern(stack, obj),
        "set_book_cover" => apply_set_book_cover(stack, obj),
        "set_contents" => apply_set_contents(stack, obj),
        "set_firework_explosion" => apply_set_firework_explosion(stack, obj),
        "set_fireworks" => apply_set_fireworks(stack, obj, params, rng),
        "set_loot_table" => apply_set_loot_table(stack, obj),
        "set_writable_book_pages" => apply_set_writable_book_pages(stack, obj),
        "set_written_book_pages" => apply_set_written_book_pages(stack, obj),
        _ => {}
    }

    Ok(())
}

fn entity_from_json_target<'a>(
    raw: Option<&str>,
    params: &'a LootContextParameters<'a>,
) -> Option<&'a dyn crate::entity::EntityBase> {
    match raw {
        Some("attacker" | "killer" | "attacking_entity") => params.killer_entity,
        Some("direct_attacker" | "direct_killer" | "direct_attacking_entity") => {
            params.direct_killer_entity
        }
        _ => params.this_entity,
    }
}

fn apply_fill_player_head(
    stack: &mut ItemStack,
    obj: &serde_json::Map<String, Value>,
    params: &LootContextParameters<'_>,
) {
    let Some(player) = entity_from_json_target(obj.get("entity").and_then(Value::as_str), params)
        .and_then(|e| e.get_player())
    else {
        return;
    };
    let bytes = player.gameprofile.id.as_bytes();
    let id = [
        i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        i32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
        i32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
        i32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
    ];
    stack.set_data_component(ProfileImpl {
        name: Some(player.gameprofile.name.clone()),
        id: Some(id),
        ..ProfileImpl::default()
    });
}

fn apply_set_attributes(
    stack: &mut ItemStack,
    obj: &serde_json::Map<String, Value>,
    params: &LootContextParameters<'_>,
    rng: &mut impl RandomImpl,
) {
    let Some(entries) = obj.get("modifiers").and_then(Value::as_array) else {
        return;
    };
    let replace = obj.get("replace").and_then(Value::as_bool).unwrap_or(true);
    let mut modifiers = if replace {
        Vec::new()
    } else {
        stack
            .get_data_component::<AttributeModifiersImpl>()
            .map(|c| c.attribute_modifiers.to_vec())
            .unwrap_or_default()
    };
    for entry in entries {
        let Some(attr_name) = entry.get("attribute").and_then(Value::as_str) else {
            continue;
        };
        let Some(attr) = attribute_from_name(attr_name) else {
            continue;
        };
        let Some(id) = entry.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(amount) = entry
            .get("amount")
            .and_then(|v| eval_number_provider_float(v, params, rng))
            .map(f64::from)
        else {
            continue;
        };
        let Some(op) = entry
            .get("operation")
            .and_then(Value::as_str)
            .and_then(Operation::from_name)
        else {
            continue;
        };
        let slot = entry
            .get("slot")
            .and_then(|v| {
                v.as_str()
                    .or_else(|| v.as_array().and_then(|a| a.first()).and_then(Value::as_str))
            })
            .and_then(slot_from_name)
            .unwrap_or(lodatium_data::AttributeModifierSlot::Any);
        modifiers.push(Modifier {
            r#type: attr,
            id: Cow::Owned(id.to_owned()),
            amount,
            operation: op,
            slot,
            display: ModifierDisplay::Default,
        });
    }
    stack.set_data_component(AttributeModifiersImpl {
        attribute_modifiers: Cow::Owned(modifiers),
    });
}

fn apply_set_banner_pattern(stack: &mut ItemStack, obj: &serde_json::Map<String, Value>) {
    let Some(entries) = obj.get("patterns").and_then(Value::as_array) else {
        return;
    };
    let append = obj.get("append").and_then(Value::as_bool).unwrap_or(false);
    let mut layers = if append {
        stack
            .get_data_component::<BannerPatternsImpl>()
            .map(|c| c.layers.clone())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    for entry in entries {
        let Some(pattern_name) = entry.get("pattern").and_then(Value::as_str) else {
            continue;
        };
        let Some(pattern) = BannerPattern::from_name(pattern_name) else {
            continue;
        };
        let Some(color) = entry
            .get("color")
            .and_then(Value::as_str)
            .and_then(DyeColor::by_name)
        else {
            continue;
        };
        layers.push(BannerPatternLayer {
            pattern: BannerPatternHolder::Reference(pattern),
            color,
        });
    }
    stack.set_data_component(BannerPatternsImpl { layers });
}

fn apply_set_book_cover(stack: &mut ItemStack, obj: &serde_json::Map<String, Value>) {
    let mut book = stack
        .get_data_component::<WrittenBookContentImpl>()
        .cloned()
        .unwrap_or(WrittenBookContentImpl {
            title: String::new(),
            author: String::new(),
            generation: 0,
            pages: Vec::new(),
            resolved: false,
        });
    if let Some(t) = obj.get("title").and_then(|title| {
        title
            .get("raw")
            .and_then(Value::as_str)
            .or_else(|| title.as_str())
    }) {
        t.clone_into(&mut book.title);
    }
    if let Some(author) = obj.get("author").and_then(Value::as_str) {
        author.clone_into(&mut book.author);
    }
    if let Some(generation) = obj.get("generation").and_then(Value::as_i64) {
        book.generation = (generation as i32).clamp(0, 3);
    }
    stack.set_data_component(book);
}

fn apply_set_contents(stack: &mut ItemStack, obj: &serde_json::Map<String, Value>) {
    let Some(entries) = obj.get("entries").and_then(Value::as_array) else {
        return;
    };
    let mut items = Vec::new();
    for (idx, entry) in entries.iter().enumerate() {
        let Some(name) = entry.get("name").and_then(Value::as_str) else {
            continue;
        };
        let key = name.strip_prefix("minecraft:").unwrap_or(name);
        let Some(item) = Item::from_registry_key(key) else {
            continue;
        };
        if let Ok(slot) = u8::try_from(idx) {
            items.push((slot, ItemStack::new(1, item)));
        }
    }
    stack.set_data_component(ContainerImpl { items });
}

fn parse_firework_explosion(obj: &serde_json::Map<String, Value>) -> Option<FireworkExplosionImpl> {
    let shape = obj
        .get("shape")
        .and_then(Value::as_str)
        .and_then(FireworkExplosionShape::from_name)?;
    let parse_colors = |key: &str| {
        obj.get(key)
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_i64().map(|n| n as i32))
                    .collect()
            })
            .unwrap_or_default()
    };
    let has_trail = obj
        .get("has_trail")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let has_twinkle = obj
        .get("has_twinkle")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(FireworkExplosionImpl::new(
        shape,
        parse_colors("colors"),
        parse_colors("fade_colors"),
        has_trail,
        has_twinkle,
    ))
}

fn apply_set_firework_explosion(stack: &mut ItemStack, obj: &serde_json::Map<String, Value>) {
    if let Some(exp) = parse_firework_explosion(obj) {
        stack.set_data_component(exp);
    }
}

fn apply_set_fireworks(
    stack: &mut ItemStack,
    obj: &serde_json::Map<String, Value>,
    params: &LootContextParameters<'_>,
    rng: &mut impl RandomImpl,
) {
    let existing = stack.get_data_component::<FireworksImpl>();
    let flight_duration = obj
        .get("flight_duration")
        .and_then(|v| eval_number_provider_int(v, params, rng))
        .unwrap_or_else(|| existing.map_or(1, |f| f.flight_duration));
    let mut explosions = existing.map(|f| f.explosions.clone()).unwrap_or_default();
    if let Some(exp_obj) = obj.get("explosions").and_then(Value::as_object) {
        let mode = exp_obj
            .get("mode")
            .and_then(Value::as_str)
            .unwrap_or("replace_all");
        let parsed: Vec<FireworkExplosionImpl> = exp_obj
            .get("values")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_object)
                    .filter_map(parse_firework_explosion)
                    .collect()
            })
            .unwrap_or_default();
        if mode == "append" {
            explosions.extend(parsed);
        } else {
            explosions = parsed;
        }
    }
    stack.set_data_component(FireworksImpl::new(flight_duration, explosions));
}

fn apply_set_loot_table(stack: &mut ItemStack, obj: &serde_json::Map<String, Value>) {
    let Some(table) = obj.get("name").and_then(Value::as_str) else {
        return;
    };
    let seed = obj.get("seed").and_then(Value::as_i64).unwrap_or(0);
    stack.set_data_component(ContainerLootImpl {
        loot_table: table.to_owned(),
        seed,
    });
}

fn apply_list_mode<T>(
    existing: &mut Vec<T>,
    new_items: Vec<T>,
    obj: &serde_json::Map<String, Value>,
) {
    let mode = obj
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("replace_all");
    match mode {
        "append" => existing.extend(new_items),
        "insert" => {
            let offset = obj
                .get("offset")
                .and_then(Value::as_u64)
                .map_or(0, |o| (o as usize).min(existing.len()));
            existing.splice(offset..offset, new_items);
        }
        _ => *existing = new_items,
    }
}

fn apply_set_writable_book_pages(stack: &mut ItemStack, obj: &serde_json::Map<String, Value>) {
    let Some(pages_arr) = obj.get("pages").and_then(Value::as_array) else {
        return;
    };
    let new_pages: Vec<String> = pages_arr
        .iter()
        .filter_map(|p| {
            p.get("raw")
                .and_then(Value::as_str)
                .or_else(|| p.as_str())
                .map(ToOwned::to_owned)
        })
        .collect();
    let mut book = stack
        .get_data_component::<WritableBookContentImpl>()
        .cloned()
        .unwrap_or(WritableBookContentImpl { pages: Vec::new() });
    apply_list_mode(&mut book.pages, new_pages, obj);
    stack.set_data_component(book);
}

fn apply_set_written_book_pages(stack: &mut ItemStack, obj: &serde_json::Map<String, Value>) {
    let Some(pages_arr) = obj.get("pages").and_then(Value::as_array) else {
        return;
    };
    let new_pages: Vec<TextComponent> = pages_arr
        .iter()
        .map(|p| {
            let raw = p.get("raw").unwrap_or(p);
            raw.as_str().map_or_else(
                || {
                    serde_json::from_value::<TextComponent>(raw.clone())
                        .unwrap_or_else(|_| TextComponent::text(raw.to_string()))
                },
                |s| TextComponent::text(s.to_owned()),
            )
        })
        .collect();
    let mut book = stack
        .get_data_component::<WrittenBookContentImpl>()
        .cloned()
        .unwrap_or(WrittenBookContentImpl {
            title: String::new(),
            author: String::new(),
            generation: 0,
            pages: Vec::new(),
            resolved: false,
        });
    apply_list_mode(&mut book.pages, new_pages, obj);
    stack.set_data_component(book);
}

/// Evaluates a datapack `slot_source` (`data/<ns>/slot_source/*.json`) by ID against a set of
/// candidate `ItemStack`s, returning the selected/filtered stacks.
pub fn resolve_slot_source_by_id(
    slot_source_id: &str,
    candidates: &[ItemStack],
    params: &LootContextParameters<'_>,
) -> Result<Vec<ItemStack>, String> {
    let Some(world) = params.world else {
        return Err("Slot source requires world context".to_owned());
    };
    let Some(server) = world.server.upgrade() else {
        return Err("Server is not available".to_owned());
    };
    let Some(value) = server.datapack_manager.get_slot_source(slot_source_id) else {
        return Err(format!("Unknown slot source '{slot_source_id}'"));
    };
    let mut visited = HashSet::new();
    resolve_slot_source_inner(&value, candidates, None, params, &mut visited, 0)
}

/// Evaluates an inline `slot_source` JSON definition against candidate `ItemStack`s.
pub fn resolve_slot_source_json(
    value: &Value,
    candidates: &[ItemStack],
    params: &LootContextParameters<'_>,
) -> Result<Vec<ItemStack>, String> {
    let mut visited = HashSet::new();
    resolve_slot_source_inner(value, candidates, None, params, &mut visited, 0)
}

/// Resolves a named slot range into its candidate stacks.
type SlotLookup<'a> = dyn Fn(&str) -> Vec<ItemStack> + 'a;

/// Evaluates an inline `slot_source` JSON definition with a named slot range resolver.
///
/// When a `slot_range` node specifies `"slots"`, `slot_lookup` is called to obtain the
/// stacks for that range; otherwise `candidates` is used.
pub fn resolve_slot_source_with_slots(
    value: &Value,
    candidates: &[ItemStack],
    slot_lookup: &SlotLookup<'_>,
    params: &LootContextParameters<'_>,
) -> Result<Vec<ItemStack>, String> {
    let mut visited = HashSet::new();
    resolve_slot_source_inner(
        value,
        candidates,
        Some(slot_lookup),
        params,
        &mut visited,
        0,
    )
}

/// Evaluates a registered datapack `slot_source` by ID with a named slot range resolver.
pub fn resolve_slot_source_by_id_with_slots(
    slot_source_id: &str,
    candidates: &[ItemStack],
    slot_lookup: &SlotLookup<'_>,
    params: &LootContextParameters<'_>,
) -> Result<Vec<ItemStack>, String> {
    let Some(world) = params.world else {
        return Err("Slot source requires world context".to_owned());
    };
    let Some(server) = world.server.upgrade() else {
        return Err("Server is not available".to_owned());
    };
    let Some(value) = server.datapack_manager.get_slot_source(slot_source_id) else {
        return Err(format!("Unknown slot source '{slot_source_id}'"));
    };
    let mut visited = HashSet::new();
    resolve_slot_source_inner(
        &value,
        candidates,
        Some(slot_lookup),
        params,
        &mut visited,
        0,
    )
}

#[allow(clippy::too_many_lines)]
fn resolve_slot_source_inner(
    value: &Value,
    candidates: &[ItemStack],
    slot_lookup: Option<&SlotLookup<'_>>,
    params: &LootContextParameters<'_>,
    visited: &mut HashSet<String>,
    depth: usize,
) -> Result<Vec<ItemStack>, String> {
    if depth >= MAX_SLOT_SOURCE_DEPTH {
        return Err("Slot source recursion limit exceeded".to_owned());
    }
    let obj = value
        .as_object()
        .ok_or_else(|| "Slot source must be a JSON object".to_owned())?;
    let raw_type = obj
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "Slot source missing 'type'".to_owned())?;
    let kind = raw_type.strip_prefix("minecraft:").unwrap_or(raw_type);

    match kind {
        "empty" => Ok(Vec::new()),
        "slot_range" => {
            if let Some(lookup) = slot_lookup
                && let Some(slots_val) = obj.get("slots")
            {
                let mut out = Vec::new();
                if let Some(name) = slots_val.as_str() {
                    out.extend(lookup(name).into_iter().filter(|s| !s.is_empty()));
                } else if let Some(arr) = slots_val.as_array() {
                    for entry in arr {
                        if let Some(name) = entry.as_str() {
                            out.extend(lookup(name).into_iter().filter(|s| !s.is_empty()));
                        }
                    }
                }
                return Ok(out);
            }
            Ok(candidates
                .iter()
                .filter(|s| !s.is_empty())
                .cloned()
                .collect())
        }
        "contents" => {
            let component = obj
                .get("component")
                .and_then(Value::as_str)
                .map_or("container", |s| s.strip_prefix("minecraft:").unwrap_or(s));
            let base = if let Some(inner) = obj.get("slot_source") {
                resolve_slot_source_inner(
                    inner,
                    candidates,
                    slot_lookup,
                    params,
                    visited,
                    depth + 1,
                )?
            } else {
                candidates.to_vec()
            };
            let mut out = Vec::new();
            for stack in &base {
                match component {
                    "container" => {
                        if let Some(c) = stack.get_data_component::<ContainerImpl>() {
                            out.extend(c.items.iter().map(|(_, s)| s.clone()));
                        }
                    }
                    "bundle_contents" => {
                        if let Some(b) = stack.get_data_component::<BundleContentsImpl>() {
                            out.extend(b.items.iter().cloned());
                        }
                    }
                    _ => {}
                }
            }
            Ok(out)
        }
        "filtered" => {
            let base = obj
                .get("slot_source")
                .map(|s| {
                    resolve_slot_source_inner(
                        s,
                        candidates,
                        slot_lookup,
                        params,
                        visited,
                        depth + 1,
                    )
                })
                .transpose()?
                .unwrap_or_else(|| candidates.to_vec());
            let Some(filter) = obj.get("item_filter") else {
                return Ok(base);
            };
            Ok(base
                .into_iter()
                .filter(|stack| predicates::item_matches(stack, filter))
                .collect())
        }
        "limit_slots" => {
            let base = obj
                .get("slot_source")
                .map(|s| {
                    resolve_slot_source_inner(
                        s,
                        candidates,
                        slot_lookup,
                        params,
                        visited,
                        depth + 1,
                    )
                })
                .transpose()?
                .unwrap_or_else(|| candidates.to_vec());
            let limit = obj.get("limit").and_then(Value::as_u64).unwrap_or(0) as usize;
            Ok(base.into_iter().take(limit).collect())
        }
        "group" => {
            let mut out = Vec::new();
            if let Some(terms) = obj.get("terms").and_then(Value::as_array) {
                for term in terms {
                    out.extend(resolve_slot_source_inner(
                        term,
                        candidates,
                        slot_lookup,
                        params,
                        visited,
                        depth + 1,
                    )?);
                }
            }
            Ok(out)
        }
        "reference" => {
            let name = obj
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| "reference slot source missing 'name'".to_owned())?;
            let full_id = if name.contains(':') {
                name.to_owned()
            } else {
                format!("minecraft:{name}")
            };
            if !visited.insert(full_id.clone()) {
                return Err(format!("Circular slot source reference '{full_id}'"));
            }
            let target = params
                .world
                .and_then(|w| w.server.upgrade())
                .and_then(|s| s.datapack_manager.get_slot_source(&full_id));
            let res = target.map_or_else(
                || Err(format!("Unknown referenced slot source '{full_id}'")),
                |ref_val| {
                    resolve_slot_source_inner(
                        &ref_val,
                        candidates,
                        slot_lookup,
                        params,
                        visited,
                        depth + 1,
                    )
                },
            );
            visited.remove(&full_id);
            res
        }
        _ => Ok(candidates.to_vec()),
    }
}

fn merge_nbt_compound(target: &mut NbtCompound, incoming: &NbtCompound) {
    for (k, v) in &incoming.child_tags {
        target.put(k.as_ref(), v.clone());
    }
}

fn eval_number_provider_float(
    value: &Value,
    params: &LootContextParameters<'_>,
    rng: &mut impl RandomImpl,
) -> Option<f32> {
    if let Some(prov) = parse_number_provider(value) {
        return Some(sample_float(prov, rng));
    }
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .map_or("", |s| s.strip_prefix("minecraft:").unwrap_or(s));
    match kind {
        "score" => {
            let world = params.world?;
            let objective = value.get("score").and_then(Value::as_str)?;
            let scale = value.get("scale").and_then(Value::as_f64).unwrap_or(1.0);
            let target = value.get("target")?;
            let holder = if matches!(
                target.get("type").and_then(Value::as_str),
                Some("fixed" | "minecraft:fixed")
            ) {
                target.get("name").and_then(Value::as_str)?.to_owned()
            } else {
                let entity =
                    entity_from_json_target(target.get("name").and_then(Value::as_str), params)?;
                entity.get_player().map_or_else(
                    || entity.get_entity().entity_uuid.to_string(),
                    |p| p.gameprofile.name.clone(),
                )
            };
            let score = world
                .scoreboard
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get_score_value(&holder, objective)?;
            Some((f64::from(score) * scale) as f32)
        }
        "storage" => {
            let server = params.world?.server.upgrade()?;
            let storage_id = value.get("storage").and_then(Value::as_str)?;
            let path = value.get("path").and_then(Value::as_str)?;
            let nbt = server
                .command_storage
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(storage_id)?
                .clone();
            let tag = nbt.get(path)?;
            match tag {
                lodatium_nbt::tag::NbtTag::Byte(v) => Some(f32::from(*v)),
                lodatium_nbt::tag::NbtTag::Short(v) => Some(f32::from(*v)),
                lodatium_nbt::tag::NbtTag::Int(v) => Some(*v as f32),
                lodatium_nbt::tag::NbtTag::Long(v) => Some(*v as f32),
                lodatium_nbt::tag::NbtTag::Float(v) => Some(*v),
                lodatium_nbt::tag::NbtTag::Double(v) => Some(*v as f32),
                _ => None,
            }
        }
        _ => None,
    }
}

fn eval_number_provider_int(
    value: &Value,
    params: &LootContextParameters<'_>,
    rng: &mut impl RandomImpl,
) -> Option<i32> {
    if let Some(prov) = parse_number_provider(value) {
        return Some(sample_int(prov, rng));
    }
    eval_number_provider_float(value, params, rng).map(|v| v.round() as i32)
}

fn parse_number_provider(value: &Value) -> Option<LootNumberProvider> {
    if let Some(n) = value.as_f64() {
        return Some(LootNumberProvider::Constant(n));
    }
    if let Some(n) = value.get("value").and_then(Value::as_f64) {
        return Some(LootNumberProvider::Constant(n));
    }
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .map_or("", |s| s.strip_prefix("minecraft:").unwrap_or(s));
    match kind {
        "uniform" | "" => Some(LootNumberProvider::Uniform {
            min: value.get("min")?.as_f64()?,
            max: value.get("max")?.as_f64()?,
        }),
        "binomial" => Some(LootNumberProvider::Binomial {
            n: value.get("n")?.as_i64()? as i32,
            probability: value.get("p")?.as_f64()? as f32,
        }),
        _ => None,
    }
}

fn sample_int(provider: LootNumberProvider, rng: &mut impl RandomImpl) -> i32 {
    match provider {
        LootNumberProvider::Constant(v) => v.round() as i32,
        LootNumberProvider::Uniform { min, max } => {
            let lo = min.floor() as i32;
            let hi = max.floor() as i32;
            if hi <= lo {
                lo
            } else {
                lo + rng.next_bounded_i32(hi - lo + 1)
            }
        }
        LootNumberProvider::Binomial { n, probability } => (0..n.max(0))
            .filter(|_| rng.next_f32() < probability)
            .count() as i32,
    }
}

fn sample_float(provider: LootNumberProvider, rng: &mut impl RandomImpl) -> f32 {
    match provider {
        LootNumberProvider::Constant(v) => v as f32,
        LootNumberProvider::Uniform { min, max } => {
            if max <= min {
                min as f32
            } else {
                (min + f64::from(rng.next_f32()) * (max - min)) as f32
            }
        }
        LootNumberProvider::Binomial { n, probability } => {
            sample_int(LootNumberProvider::Binomial { n, probability }, rng) as f32
        }
    }
}

fn resolve_enchantment_options_json(value: Option<&Value>) -> Vec<&'static Enchantment> {
    let Some(val) = value else {
        return Enchantment::ALL.to_vec();
    };
    let mut entries = Vec::new();
    match val {
        Value::String(s) => entries.push(s.as_str()),
        Value::Array(arr) => {
            for item in arr {
                if let Some(s) = item.as_str() {
                    entries.push(s);
                }
            }
        }
        _ => return Enchantment::ALL.to_vec(),
    }
    let mut result = Vec::new();
    for entry in entries {
        if let Some(raw_tag) = entry.strip_prefix('#') {
            let tag_key = if raw_tag.contains(':') {
                raw_tag.to_owned()
            } else {
                format!("minecraft:{raw_tag}")
            };
            if let Some(names) = lodatium_data::tag_runtime::get_tag_values_resolved(
                RegistryKey::Enchantment,
                &tag_key,
            ) {
                for name in &names {
                    if let Some(enc) = Enchantment::from_name(name) {
                        result.push(enc);
                    }
                }
            }
        } else if let Some(enc) = Enchantment::from_name(entry) {
            result.push(enc);
        }
    }
    result
}

fn apply_list_op_f32(target: &mut Vec<f32>, op_val: &Value, rng: &mut impl RandomImpl) {
    let mode = op_val
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("replace_all");
    let values: Vec<f32> = op_val
        .get("values")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(parse_number_provider)
                .map(|p| sample_float(p, rng))
                .collect()
        })
        .unwrap_or_default();
    match mode {
        "append" => target.extend(values),
        _ => *target = values,
    }
}

fn apply_list_op_bool(target: &mut Vec<bool>, op_val: &Value) {
    let mode = op_val
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("replace_all");
    let values: Vec<bool> = op_val
        .get("values")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_bool).collect())
        .unwrap_or_default();
    match mode {
        "append" => target.extend(values),
        _ => *target = values,
    }
}

fn apply_list_op_string(target: &mut Vec<String>, op_val: &Value) {
    let mode = op_val
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("replace_all");
    let values: Vec<String> = op_val
        .get("values")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    match mode {
        "append" => target.extend(values),
        _ => *target = values,
    }
}

fn apply_list_op_i32(target: &mut Vec<i32>, op_val: &Value, rng: &mut impl RandomImpl) {
    let mode = op_val
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("replace_all");
    let values: Vec<i32> = op_val
        .get("values")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(parse_number_provider)
                .map(|p| sample_int(p, rng))
                .collect()
        })
        .unwrap_or_default();
    match mode {
        "append" => target.extend(values),
        _ => *target = values,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lodatium_data::data_component_impl::UnbreakableImpl;

    #[test]
    fn chains_item_modifiers_components_lore_and_enchantments() {
        let mut stack = ItemStack::new(1, &Item::IRON_SWORD);
        let modifier = serde_json::json!([
            {
                "function": "minecraft:set_components",
                "components": {
                    "minecraft:unbreakable": {},
                    "minecraft:custom_name": {"text": "Forged Blade", "color": "gold"}
                }
            },
            {
                "function": "minecraft:set_lore",
                "mode": "replace_all",
                "lore": [{"text": "Line 1"}, {"text": "Line 2"}]
            },
            {
                "function": "minecraft:set_enchantments",
                "enchantments": {"minecraft:sharpness": 4},
                "add": false
            },
            {
                "function": "minecraft:set_custom_data",
                "tag": {"tier": 3}
            }
        ]);

        apply_item_modifier_json(&mut stack, &modifier, &LootContextParameters::default())
            .expect("modifier array must succeed");

        assert!(stack.get_data_component::<UnbreakableImpl>().is_some());
        assert!(stack.get_data_component::<CustomNameImpl>().is_some());
        assert_eq!(
            stack
                .get_data_component::<LoreImpl>()
                .map(|l| l.lines.len()),
            Some(2)
        );
        assert_eq!(stack.get_enchantment_level(&Enchantment::SHARPNESS), 4);
        assert_eq!(
            stack
                .get_data_component::<CustomDataImpl>()
                .and_then(|d| d.data.get_int("tier")),
            Some(3)
        );
    }

    #[test]
    fn resolves_slot_source_filter_and_limit() {
        let candidates = vec![
            ItemStack::new(1, &Item::DIAMOND),
            ItemStack::new(1, &Item::DIRT),
            ItemStack::new(2, &Item::DIAMOND),
        ];
        let src = serde_json::json!({
            "type": "minecraft:limit_slots",
            "limit": 1,
            "slot_source": {
                "type": "minecraft:filtered",
                "item_filter": {"items": "minecraft:diamond"},
                "slot_source": {"type": "minecraft:slot_range"}
            }
        });
        let selected =
            resolve_slot_source_json(&src, &candidates, &LootContextParameters::default())
                .expect("slot source must resolve");
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].item, &Item::DIAMOND);
    }

    #[test]
    fn applies_new_loot_functions() {
        let mut stack = ItemStack::new(1, &Item::FIREWORK_ROCKET);
        let fw = serde_json::json!({
            "function": "minecraft:set_fireworks",
            "flight_duration": {"type": "minecraft:constant", "value": 3},
            "explosions": {
                "mode": "replace_all",
                "values": [{"shape": "star", "colors": [16711680], "has_twinkle": true}]
            }
        });
        apply_item_modifier_json(&mut stack, &fw, &LootContextParameters::default())
            .expect("set_fireworks");
        let comp = stack
            .get_data_component::<FireworksImpl>()
            .expect("fireworks");
        assert_eq!(comp.flight_duration, 3);
        assert_eq!(comp.explosions.len(), 1);
        assert_eq!(comp.explosions[0].shape, FireworkExplosionShape::Star);

        let mut banner = ItemStack::new(1, &Item::WHITE_BANNER);
        let bp = serde_json::json!({
            "function": "minecraft:set_banner_pattern",
            "patterns": [{"pattern": "minecraft:stripe_top", "color": "red"}],
            "append": false
        });
        apply_item_modifier_json(&mut banner, &bp, &LootContextParameters::default())
            .expect("set_banner_pattern");
        assert_eq!(
            banner
                .get_data_component::<BannerPatternsImpl>()
                .map(|b| b.layers.len()),
            Some(1)
        );

        let mut book = ItemStack::new(1, &Item::WRITTEN_BOOK);
        let cover = serde_json::json!({
            "function": "minecraft:set_book_cover",
            "title": {"raw": "Guide"},
            "author": "Tester",
            "generation": 2
        });
        apply_item_modifier_json(&mut book, &cover, &LootContextParameters::default())
            .expect("set_book_cover");
        let written = book
            .get_data_component::<WrittenBookContentImpl>()
            .expect("written book");
        assert_eq!(written.title, "Guide");
        assert_eq!(written.author, "Tester");
        assert_eq!(written.generation, 2);

        let mut chest = ItemStack::new(1, &Item::CHEST);
        let loot = serde_json::json!({
            "function": "minecraft:set_loot_table",
            "name": "minecraft:chests/simple_dungeon",
            "seed": 99
        });
        apply_item_modifier_json(&mut chest, &loot, &LootContextParameters::default())
            .expect("set_loot_table");
        let cl = chest
            .get_data_component::<ContainerLootImpl>()
            .expect("container_loot");
        assert_eq!(cl.loot_table, "minecraft:chests/simple_dungeon");
        assert_eq!(cl.seed, 99);

        let mut writable = ItemStack::new(1, &Item::WRITABLE_BOOK);
        let pages = serde_json::json!({
            "function": "minecraft:set_writable_book_pages",
            "pages": [{"raw": "Page 1"}, {"raw": "Page 2"}],
            "mode": "replace_all"
        });
        apply_item_modifier_json(&mut writable, &pages, &LootContextParameters::default())
            .expect("set_writable_book_pages");
        assert_eq!(
            writable
                .get_data_component::<WritableBookContentImpl>()
                .map(|b| b.pages.len()),
            Some(2)
        );
    }

    #[tokio::test]
    async fn evaluates_score_and_storage_number_providers_and_entity_scores()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::command::CommandSender;
        use crate::entity::ai::test_support;
        use lodatium_data::dimension::Dimension;

        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = test_support::java_sound_recipient(&server, &world, "LootTester")?;
        let source = CommandSender::Console.into_source(&server);
        let dispatcher = server.command_dispatcher.load();
        dispatcher.handle_command(&source, "scoreboard objectives add pts dummy");
        dispatcher.handle_command(&source, "scoreboard players set LootTester pts 4");
        let mut storage_nbt = NbtCompound::new();
        storage_nbt.put_int("n", 7);
        server
            .command_storage
            .lock()
            .unwrap()
            .insert("test:loot".to_owned(), storage_nbt);

        let params = LootContextParameters {
            world: Some(&world),
            this_entity: Some(player.as_ref()),
            ..Default::default()
        };
        assert!(predicates::matches_entity_scores(
            lodatium_util::loot_table::LootEntityTarget::This,
            &[("pts".to_owned(), serde_json::json!({"min": 3, "max": 5}))],
            &params,
        ));
        assert!(!predicates::matches_entity_scores(
            lodatium_util::loot_table::LootEntityTarget::This,
            &[("pts".to_owned(), serde_json::json!({"min": 6}))],
            &params,
        ));

        let mut score_stack = ItemStack::new(1, &Item::EMERALD);
        apply_item_modifier_json(
            &mut score_stack,
            &serde_json::json!({
                "function": "minecraft:set_count",
                "count": {"type": "minecraft:score", "target": {"type": "fixed", "name": "LootTester"}, "score": "pts"}
            }),
            &params,
        )?;
        assert_eq!(score_stack.item_count, 4);

        let mut storage_stack = ItemStack::new(1, &Item::EMERALD);
        apply_item_modifier_json(
            &mut storage_stack,
            &serde_json::json!({
                "function": "minecraft:set_count",
                "count": {"type": "minecraft:storage", "storage": "test:loot", "path": "n"}
            }),
            &params,
        )?;
        assert_eq!(storage_stack.item_count, 7);
        Ok(())
    }
}
