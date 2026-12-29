//! Builds and publishes [`RuntimeRegistrySnapshot`] entries from the dynamic registries
//! loaded by `DatapackManager`.

use std::io::Cursor;

use lodatium_data::attributes::Attributes;
use lodatium_data::banner_pattern::BannerPattern;
use lodatium_data::data_component_impl::Operation;
use lodatium_data::enchantment::{
    AttributeModifierSlot, ConditionalEffect, Cost, Enchantment, EnchantmentAttributeEffect,
    EnchantmentEffects, EnchantmentEntityEffect, EnchantmentTarget, EnchantmentValueEffect,
    LevelBasedValue, TargetedConditionalEffect,
};
use lodatium_data::instrument::Instrument;
use lodatium_data::item::Item;
use lodatium_data::jukebox_song::JukeboxSong;
use lodatium_data::painting_variant::PaintingVariant;
use lodatium_data::registry_runtime::{
    RuntimeBannerPattern, RuntimeEnchantment, RuntimeInstrument, RuntimeJukeboxSong,
    RuntimePaintingVariant, RuntimeRegistrySnapshot, RuntimeTrimMaterial, RuntimeTrimPattern,
    intern_enchantment, intern_str, intern_tag, normalize_id,
};
use lodatium_data::tag::{RegistryKey, Tag};
use lodatium_data::trim_material::TrimMaterial;
use lodatium_data::trim_pattern::TrimPattern;
use lodatium_nbt::Nbt;
use lodatium_nbt::compound::NbtCompound;
use lodatium_nbt::deserializer::NbtReadHelperJava;
use lodatium_nbt::tag::NbtTag;
use lodatium_util::loot_table::LootCondition;

use super::dynamic_registry_manager::DynamicRegistryManager;

fn decode_entry_nbt(bytes: &[u8]) -> Option<NbtCompound> {
    let mut reader = NbtReadHelperJava::new(Cursor::new(bytes));
    let nbt = Nbt::read_unnamed(&mut reader).ok()?;
    Some(nbt.root_tag)
}

fn tag_as_f32(tag: &NbtTag) -> Option<f32> {
    match tag {
        NbtTag::Float(v) => Some(*v),
        NbtTag::Double(v) => Some(*v as f32),
        NbtTag::Int(v) => Some(*v as f32),
        NbtTag::Short(v) => Some(f32::from(*v)),
        NbtTag::Byte(v) => Some(f32::from(*v)),
        NbtTag::Long(v) => Some(*v as f32),
        _ => None,
    }
}

fn tag_as_i32(tag: &NbtTag) -> Option<i32> {
    match tag {
        NbtTag::Int(v) => Some(*v),
        NbtTag::Short(v) => Some(i32::from(*v)),
        NbtTag::Byte(v) => Some(i32::from(*v)),
        NbtTag::Long(v) => i32::try_from(*v).ok(),
        NbtTag::Float(v) => Some(*v as i32),
        NbtTag::Double(v) => Some(*v as i32),
        _ => None,
    }
}

fn tag_as_string(tag: &NbtTag) -> Option<String> {
    match tag {
        NbtTag::String(s) => Some(s.to_string()),
        NbtTag::Compound(c) => c
            .get_string("sound_id")
            .or_else(|| c.get_string("translate"))
            .or_else(|| c.get_string("text"))
            .map(str::to_owned),
        _ => None,
    }
}

fn extract_sound_event(tag: &NbtTag) -> Option<String> {
    match tag {
        NbtTag::String(s) => Some(s.to_string()),
        NbtTag::Compound(c) => c.get_string("sound_id").map(str::to_owned),
        _ => None,
    }
}

fn has_custom_entry(
    manager: &DynamicRegistryManager,
    registry_id: &str,
    is_vanilla: impl Fn(&str) -> bool,
) -> bool {
    let entries = manager.get_registry_entries(registry_id);
    if entries.is_empty() {
        return false;
    }
    manager.has_custom_entries(registry_id)
        || entries.iter().any(|entry| !is_vanilla(&entry.entry_id))
}

fn populate_jukebox_songs(manager: &DynamicRegistryManager, snap: &mut RuntimeRegistrySnapshot) {
    for (idx, entry) in manager
        .get_registry_entries("minecraft:jukebox_song")
        .into_iter()
        .enumerate()
    {
        let Ok(id) = u32::try_from(idx) else {
            continue;
        };
        let bare = entry
            .entry_id
            .strip_prefix("minecraft:")
            .unwrap_or(&entry.entry_id);
        let nbt = entry.data.as_deref().and_then(decode_entry_nbt);
        let (sound_event, length_in_seconds, comparator_output) = if let Some(ref c) = nbt {
            let sound = c
                .get("sound_event")
                .and_then(extract_sound_event)
                .unwrap_or_default();
            let len = c
                .get("length_in_seconds")
                .and_then(tag_as_f32)
                .unwrap_or(10.0);
            let comp = c
                .get("comparator_output")
                .and_then(tag_as_i32)
                .unwrap_or(1)
                .clamp(0, 15) as u8;
            (sound, len, comp)
        } else if let Some(vanilla) = JukeboxSong::from_name(bare) {
            (
                vanilla.registry_key().to_owned(),
                vanilla.length_in_ticks() as f32 / 20.0,
                vanilla.comparator_output(),
            )
        } else {
            continue;
        };
        let norm = entry.entry_id;
        let song = RuntimeJukeboxSong {
            id,
            registry_key: intern_str(&norm),
            sound_event,
            length_in_seconds,
            comparator_output,
        };
        snap.jukebox_songs_by_name.insert(norm, song.clone());
        snap.jukebox_songs_by_id.insert(id, song);
    }
}

fn populate_instruments(manager: &DynamicRegistryManager, snap: &mut RuntimeRegistrySnapshot) {
    for (idx, entry) in manager
        .get_registry_entries("minecraft:instrument")
        .into_iter()
        .enumerate()
    {
        let Ok(id) = u32::try_from(idx) else {
            continue;
        };
        let nbt = entry.data.as_deref().and_then(decode_entry_nbt);
        let (sound_event, use_duration, range) = if let Some(ref c) = nbt {
            let sound = c
                .get("sound_event")
                .and_then(extract_sound_event)
                .unwrap_or_default();
            let dur = c.get("use_duration").and_then(tag_as_f32).unwrap_or(7.0);
            let rng = c.get("range").and_then(tag_as_f32).unwrap_or(256.0);
            (sound, dur, rng)
        } else if let Some(vanilla) = Instrument::from_name(&entry.entry_id) {
            (
                vanilla.sound().to_name().to_owned(),
                vanilla.use_duration_seconds(),
                vanilla.range(),
            )
        } else {
            continue;
        };
        let norm = entry.entry_id;
        let inst = RuntimeInstrument {
            id,
            registry_key: intern_str(&norm),
            sound_event,
            use_duration,
            range,
        };
        snap.instruments_by_name.insert(norm, inst.clone());
        snap.instruments_by_id.insert(id, inst);
    }
}

fn populate_paintings(manager: &DynamicRegistryManager, snap: &mut RuntimeRegistrySnapshot) {
    for (idx, entry) in manager
        .get_registry_entries("minecraft:painting_variant")
        .into_iter()
        .enumerate()
    {
        let Ok(id) = u32::try_from(idx) else {
            continue;
        };
        let nbt = entry.data.as_deref().and_then(decode_entry_nbt);
        let (asset_id, width, height) = if let Some(ref c) = nbt {
            let asset = c
                .get_string("asset_id")
                .unwrap_or(&entry.entry_id)
                .to_owned();
            let w = c
                .get("width")
                .and_then(tag_as_i32)
                .unwrap_or(1)
                .clamp(1, 16) as u32;
            let h = c
                .get("height")
                .and_then(tag_as_i32)
                .unwrap_or(1)
                .clamp(1, 16) as u32;
            (asset, w, h)
        } else if let Some(vanilla) = PaintingVariant::from_name(&entry.entry_id) {
            (
                vanilla.asset_id().to_owned(),
                vanilla.width(),
                vanilla.height(),
            )
        } else {
            continue;
        };
        let norm = entry.entry_id;
        let pv = RuntimePaintingVariant {
            id,
            registry_key: intern_str(&norm),
            asset_id,
            width,
            height,
        };
        snap.painting_variants_ordered.push(pv.clone());
        snap.painting_variants_by_name.insert(norm, pv.clone());
        snap.painting_variants_by_id.insert(id, pv);
    }
}

fn populate_trim_materials(manager: &DynamicRegistryManager, snap: &mut RuntimeRegistrySnapshot) {
    for (idx, entry) in manager
        .get_registry_entries("minecraft:trim_material")
        .into_iter()
        .enumerate()
    {
        let Ok(id) = u32::try_from(idx) else {
            continue;
        };
        let norm = entry.entry_id;
        let mat = RuntimeTrimMaterial {
            id,
            registry_key: intern_str(&norm),
        };
        snap.trim_materials_by_name.insert(norm, mat.clone());
        snap.trim_materials_by_id.insert(id, mat);
    }
}

fn populate_trim_patterns(manager: &DynamicRegistryManager, snap: &mut RuntimeRegistrySnapshot) {
    for (idx, entry) in manager
        .get_registry_entries("minecraft:trim_pattern")
        .into_iter()
        .enumerate()
    {
        let Ok(id) = u32::try_from(idx) else {
            continue;
        };
        let norm = entry.entry_id;
        let pat = RuntimeTrimPattern {
            id,
            registry_key: intern_str(&norm),
        };
        snap.trim_patterns_by_name.insert(norm, pat.clone());
        snap.trim_patterns_by_id.insert(id, pat);
    }
}

fn populate_banner_patterns(manager: &DynamicRegistryManager, snap: &mut RuntimeRegistrySnapshot) {
    for (idx, entry) in manager
        .get_registry_entries("minecraft:banner_pattern")
        .into_iter()
        .enumerate()
    {
        let Ok(id) = u32::try_from(idx) else {
            continue;
        };
        let nbt = entry.data.as_deref().and_then(decode_entry_nbt);
        let (asset_id, translation_key) = if let Some(ref c) = nbt {
            let asset = c
                .get_string("asset_id")
                .unwrap_or(&entry.entry_id)
                .to_owned();
            let key = c
                .get_string("translation_key")
                .unwrap_or("block.minecraft.banner.base")
                .to_owned();
            (asset, key)
        } else if let Some(vanilla) = BannerPattern::from_name(&entry.entry_id) {
            (
                format!("minecraft:{}", vanilla.to_name()),
                format!("block.minecraft.banner.{}", vanilla.to_name()),
            )
        } else {
            continue;
        };
        let norm = entry.entry_id;
        let bp = RuntimeBannerPattern {
            id,
            registry_key: intern_str(&norm),
            asset_id,
            translation_key,
        };
        snap.banner_patterns_by_name.insert(norm, bp.clone());
        snap.banner_patterns_by_id.insert(id, bp);
    }
}

fn populate_enchantments(manager: &DynamicRegistryManager, snap: &mut RuntimeRegistrySnapshot) {
    for (idx, entry) in manager
        .get_registry_entries("minecraft:enchantment")
        .into_iter()
        .enumerate()
    {
        let Ok(id) = u8::try_from(idx) else {
            continue;
        };
        let norm = entry.entry_id;
        let bare = norm.strip_prefix("minecraft:").unwrap_or(&norm);
        let nbt = entry.data.as_deref().and_then(decode_entry_nbt);
        let enchantment = if let Some(ref c) = nbt {
            parse_runtime_enchantment(id, &norm, c, snap)
        } else if let Some(vanilla) = Enchantment::from_name(bare) {
            vanilla
        } else {
            continue;
        };
        let runtime = RuntimeEnchantment {
            id,
            registry_key: intern_str(&norm),
            enchantment,
        };
        snap.enchantments_by_name.insert(norm, runtime);
        snap.enchantments_by_id.insert(id, runtime);
    }
}

/// Builds a [`RuntimeRegistrySnapshot`] when any supported gameplay registry contains
/// non-vanilla entries. Returns `None` when all entries are purely vanilla so callers
/// restore the zero-lock fast path.
#[must_use]
pub fn build_runtime_registry_snapshot(
    manager: &DynamicRegistryManager,
) -> Option<RuntimeRegistrySnapshot> {
    let need_songs = has_custom_entry(manager, "minecraft:jukebox_song", |id| {
        let bare = id.strip_prefix("minecraft:").unwrap_or(id);
        JukeboxSong::from_name(bare).is_some()
    });
    let need_instruments = has_custom_entry(manager, "minecraft:instrument", |id| {
        Instrument::from_name(id).is_some()
    });
    let need_paintings = has_custom_entry(manager, "minecraft:painting_variant", |id| {
        PaintingVariant::from_name(id).is_some()
    });
    let need_trim_materials = has_custom_entry(manager, "minecraft:trim_material", |id| {
        TrimMaterial::from_name(id).is_some()
    });
    let need_trim_patterns = has_custom_entry(manager, "minecraft:trim_pattern", |id| {
        TrimPattern::from_name(id).is_some()
    });
    let need_banner_patterns = has_custom_entry(manager, "minecraft:banner_pattern", |id| {
        BannerPattern::from_name(id).is_some()
    });
    let need_enchantments = has_custom_entry(manager, "minecraft:enchantment", |id| {
        Enchantment::from_name(id).is_some()
    });

    if !need_songs
        && !need_instruments
        && !need_paintings
        && !need_trim_materials
        && !need_trim_patterns
        && !need_banner_patterns
        && !need_enchantments
    {
        return None;
    }

    let mut snap = RuntimeRegistrySnapshot::default();
    if need_songs {
        populate_jukebox_songs(manager, &mut snap);
    }
    if need_instruments {
        populate_instruments(manager, &mut snap);
    }
    if need_paintings {
        populate_paintings(manager, &mut snap);
    }
    if need_trim_materials {
        populate_trim_materials(manager, &mut snap);
    }
    if need_trim_patterns {
        populate_trim_patterns(manager, &mut snap);
    }
    if need_banner_patterns {
        populate_banner_patterns(manager, &mut snap);
    }
    if need_enchantments {
        populate_enchantments(manager, &mut snap);
    }
    Some(snap)
}

fn parse_cost(tag: Option<&NbtTag>, default_base: i32, default_per: i32) -> Cost {
    if let Some(NbtTag::Compound(c)) = tag {
        Cost {
            base: c.get("base").and_then(tag_as_i32).unwrap_or(default_base),
            per_level_above_first: c
                .get("per_level_above_first")
                .and_then(tag_as_i32)
                .unwrap_or(default_per),
        }
    } else {
        Cost {
            base: default_base,
            per_level_above_first: default_per,
        }
    }
}

fn parse_slot(name: &str) -> Option<AttributeModifierSlot> {
    match name.strip_prefix("minecraft:").unwrap_or(name) {
        "any" => Some(AttributeModifierSlot::Any),
        "mainhand" => Some(AttributeModifierSlot::MainHand),
        "offhand" => Some(AttributeModifierSlot::OffHand),
        "hand" => Some(AttributeModifierSlot::Hand),
        "feet" => Some(AttributeModifierSlot::Feet),
        "legs" => Some(AttributeModifierSlot::Legs),
        "chest" => Some(AttributeModifierSlot::Chest),
        "head" => Some(AttributeModifierSlot::Head),
        "armor" => Some(AttributeModifierSlot::Armor),
        "body" => Some(AttributeModifierSlot::Body),
        "saddle" => Some(AttributeModifierSlot::Saddle),
        _ => None,
    }
}

fn parse_item_set_tag(
    tag: Option<&NbtTag>,
    ench_id: &str,
    field: &str,
    snap: &mut RuntimeRegistrySnapshot,
) -> Option<&'static Tag> {
    let tag = tag?;
    match tag {
        NbtTag::String(s) if s.starts_with('#') => {
            let key = s.trim_start_matches('#');
            let norm = key.strip_prefix("minecraft:").unwrap_or(key);
            let names =
                lodatium_data::tag_runtime::get_tag_values_resolved(RegistryKey::Item, norm)
                    .unwrap_or_default();
            let ids = lodatium_data::tag_runtime::get_tag_ids_resolved(RegistryKey::Item, norm)
                .unwrap_or_default();
            Some(intern_tag(names, ids, norm))
        }
        NbtTag::String(s) => {
            let item = Item::from_registry_key(s)?;
            let synthetic = format!("__inline:{ench_id}:{field}");
            let names = vec![s.to_string()];
            let ids = vec![item.id];
            snap.inline_tags.insert(
                (RegistryKey::Item, synthetic.clone()),
                (names.clone(), ids.clone()),
            );
            Some(intern_tag(names, ids, &synthetic))
        }
        NbtTag::List(list) => {
            let mut names = Vec::new();
            let mut ids = Vec::new();
            for entry in list {
                if let NbtTag::String(s) = entry
                    && let Some(item) = Item::from_registry_key(s)
                {
                    names.push(s.to_string());
                    ids.push(item.id);
                }
            }
            let synthetic = format!("__inline:{ench_id}:{field}");
            snap.inline_tags.insert(
                (RegistryKey::Item, synthetic.clone()),
                (names.clone(), ids.clone()),
            );
            Some(intern_tag(names, ids, &synthetic))
        }
        _ => None,
    }
}

fn parse_exclusive_set_tag(
    tag: Option<&NbtTag>,
    ench_id: &str,
    snap: &mut RuntimeRegistrySnapshot,
) -> Option<&'static Tag> {
    let tag = tag?;
    match tag {
        NbtTag::String(s) if s.starts_with('#') => {
            let key = s.trim_start_matches('#');
            let norm = key.strip_prefix("minecraft:").unwrap_or(key);
            let names =
                lodatium_data::tag_runtime::get_tag_values_resolved(RegistryKey::Enchantment, norm)
                    .unwrap_or_default();
            let ids =
                lodatium_data::tag_runtime::get_tag_ids_resolved(RegistryKey::Enchantment, norm)
                    .unwrap_or_default();
            Some(intern_tag(names, ids, norm))
        }
        NbtTag::String(s) => {
            let mut names = vec![s.to_string()];
            let ids = Enchantment::from_name(s)
                .map(|e| vec![u16::from(e.id)])
                .unwrap_or_default();
            let synthetic = format!("__inline:{ench_id}:exclusive_set");
            snap.inline_tags.insert(
                (RegistryKey::Enchantment, synthetic.clone()),
                (names.clone(), ids.clone()),
            );
            Some(intern_tag(std::mem::take(&mut names), ids, &synthetic))
        }
        NbtTag::List(list) => {
            let mut names = Vec::new();
            let mut ids = Vec::new();
            for entry in list {
                if let NbtTag::String(s) = entry {
                    names.push(s.to_string());
                    if let Some(e) = Enchantment::from_name(s) {
                        ids.push(u16::from(e.id));
                    }
                }
            }
            let synthetic = format!("__inline:{ench_id}:exclusive_set");
            snap.inline_tags.insert(
                (RegistryKey::Enchantment, synthetic.clone()),
                (names.clone(), ids.clone()),
            );
            Some(intern_tag(names, ids, &synthetic))
        }
        _ => None,
    }
}

fn parse_level_based_value(tag: &NbtTag) -> LevelBasedValue {
    if let Some(v) = tag_as_f32(tag) {
        return LevelBasedValue::Constant(v);
    }
    let NbtTag::Compound(c) = tag else {
        return LevelBasedValue::Constant(0.0);
    };
    let raw_type = c.get_string("type").unwrap_or("");
    let kind = raw_type.strip_prefix("minecraft:").unwrap_or(raw_type);
    match kind {
        "linear" => LevelBasedValue::Linear {
            base: c.get("base").and_then(tag_as_f32).unwrap_or(0.0),
            per_level_above_first: c
                .get("per_level_above_first")
                .and_then(tag_as_f32)
                .unwrap_or(0.0),
        },
        "levels_squared" => LevelBasedValue::LevelsSquared {
            added: c.get("added").and_then(tag_as_f32).unwrap_or(0.0),
        },
        "clamped" => {
            let inner = c
                .get("value")
                .map_or(LevelBasedValue::Constant(0.0), parse_level_based_value);
            let min = c.get("min").and_then(tag_as_f32).unwrap_or(f32::MIN);
            let max = c.get("max").and_then(tag_as_f32).unwrap_or(f32::MAX);
            LevelBasedValue::Clamped {
                value: Box::leak(Box::new(inner)),
                min,
                max,
            }
        }
        "lookup" => {
            let values: Vec<f32> = c
                .get_list("values")
                .map(|list| list.iter().filter_map(tag_as_f32).collect())
                .unwrap_or_default();
            let fallback = c
                .get("fallback")
                .map_or(LevelBasedValue::Constant(0.0), parse_level_based_value);
            LevelBasedValue::Lookup {
                values: Box::leak(values.into_boxed_slice()),
                fallback: Box::leak(Box::new(fallback)),
            }
        }
        _ => LevelBasedValue::Constant(c.get("value").and_then(tag_as_f32).unwrap_or(0.0)),
    }
}

fn parse_value_effect_entry(compound: &NbtCompound) -> Option<EnchantmentValueEffect> {
    let raw_type = compound.get_string("type")?;
    let kind = raw_type.strip_prefix("minecraft:").unwrap_or(raw_type);
    let val = compound
        .get("value")
        .map_or(LevelBasedValue::Constant(0.0), parse_level_based_value);
    match kind {
        "add" => Some(EnchantmentValueEffect::Add(val)),
        "multiply" => Some(EnchantmentValueEffect::Multiply(val)),
        "set" => Some(EnchantmentValueEffect::Set(val)),
        "remove_binomial" => Some(EnchantmentValueEffect::RemoveBinomial(val)),
        _ => None,
    }
}

fn parse_value_effects(
    effects_nbt: Option<&NbtCompound>,
    key: &str,
) -> &'static [ConditionalEffect<EnchantmentValueEffect>] {
    let Some(c) = effects_nbt else {
        return &[];
    };
    let Some(NbtTag::List(list)) = c.get(key) else {
        return &[];
    };
    let mut out = Vec::new();
    for entry in list {
        if let NbtTag::Compound(entry_c) = entry
            && let Some(NbtTag::Compound(effect_c)) = entry_c.get("effect")
        {
            let raw_type = effect_c.get_string("type").unwrap_or("");
            let eff_type = raw_type.strip_prefix("minecraft:").unwrap_or(raw_type);
            if eff_type == "all_of" {
                if let Some(NbtTag::List(inner)) = effect_c.get("effects") {
                    for sub in inner {
                        if let NbtTag::Compound(sub_c) = sub
                            && let Some(effect) = parse_value_effect_entry(sub_c)
                        {
                            out.push(ConditionalEffect {
                                effect,
                                requirements: None,
                            });
                        }
                    }
                }
            } else if let Some(effect) = parse_value_effect_entry(effect_c) {
                out.push(ConditionalEffect {
                    effect,
                    requirements: None,
                });
            }
        }
    }
    if out.is_empty() {
        &[]
    } else {
        Box::leak(out.into_boxed_slice())
    }
}

fn parse_single_value_effect(
    effects_nbt: Option<&NbtCompound>,
    key: &str,
) -> Option<EnchantmentValueEffect> {
    let c = effects_nbt?;
    let NbtTag::Compound(effect_c) = c.get(key)? else {
        return None;
    };
    parse_value_effect_entry(effect_c)
}

const fn parse_target(name: Option<&str>) -> Option<EnchantmentTarget> {
    let Some(name) = name else {
        return None;
    };
    if name.eq_ignore_ascii_case("attacker") {
        Some(EnchantmentTarget::Attacker)
    } else if name.eq_ignore_ascii_case("damaging_entity") {
        Some(EnchantmentTarget::DamagingEntity)
    } else if name.eq_ignore_ascii_case("victim") {
        Some(EnchantmentTarget::Victim)
    } else {
        None
    }
}

fn parse_entity_effect_entry(compound: &NbtCompound) -> Option<EnchantmentEntityEffect> {
    let raw_type = compound.get_string("type")?;
    let kind = raw_type.strip_prefix("minecraft:").unwrap_or(raw_type);
    match kind {
        "ignite" => Some(EnchantmentEntityEffect::Ignite {
            duration: compound
                .get("duration")
                .map_or(LevelBasedValue::Constant(0.0), parse_level_based_value),
        }),
        "change_item_damage" => Some(EnchantmentEntityEffect::ChangeItemDamage {
            amount: compound
                .get("amount")
                .map_or(LevelBasedValue::Constant(0.0), parse_level_based_value),
        }),
        "damage_entity" => Some(EnchantmentEntityEffect::DamageEntity {
            min_damage: compound
                .get("min_damage")
                .map_or(LevelBasedValue::Constant(0.0), parse_level_based_value),
            max_damage: compound
                .get("max_damage")
                .map_or(LevelBasedValue::Constant(0.0), parse_level_based_value),
            damage_type: None,
        }),
        "run_function" => {
            compound
                .get_string("function")
                .map(|f| EnchantmentEntityEffect::RunFunction {
                    function: intern_str(f),
                })
        }
        _ => None,
    }
}

fn parse_targeted_entity_effects(
    effects_nbt: Option<&NbtCompound>,
    key: &str,
) -> &'static [TargetedConditionalEffect<EnchantmentEntityEffect>] {
    let Some(c) = effects_nbt else {
        return &[];
    };
    let Some(NbtTag::List(list)) = c.get(key) else {
        return &[];
    };
    let mut out = Vec::new();
    for entry in list {
        if let NbtTag::Compound(entry_c) = entry
            && let Some(NbtTag::Compound(effect_c)) = entry_c.get("effect")
            && let Some(effect) = parse_entity_effect_entry(effect_c)
        {
            out.push(TargetedConditionalEffect {
                enchanted: parse_target(entry_c.get_string("enchanted")),
                affected: parse_target(entry_c.get_string("affected")),
                effect,
                requirements: Some(LootCondition::None),
            });
        }
    }
    if out.is_empty() {
        &[]
    } else {
        Box::leak(out.into_boxed_slice())
    }
}

fn parse_entity_effects(
    effects_nbt: Option<&NbtCompound>,
    key: &str,
) -> &'static [ConditionalEffect<EnchantmentEntityEffect>] {
    let Some(c) = effects_nbt else {
        return &[];
    };
    let Some(NbtTag::List(list)) = c.get(key) else {
        return &[];
    };
    let mut out = Vec::new();
    for entry in list {
        if let NbtTag::Compound(entry_c) = entry
            && let Some(NbtTag::Compound(effect_c)) = entry_c.get("effect")
            && let Some(effect) = parse_entity_effect_entry(effect_c)
        {
            out.push(ConditionalEffect {
                effect,
                requirements: None,
            });
        }
    }
    if out.is_empty() {
        &[]
    } else {
        Box::leak(out.into_boxed_slice())
    }
}

fn parse_attribute_effects(
    effects_nbt: Option<&NbtCompound>,
) -> &'static [EnchantmentAttributeEffect] {
    let Some(c) = effects_nbt else {
        return &[];
    };
    let Some(NbtTag::List(list)) = c
        .get("minecraft:attributes")
        .or_else(|| c.get("attributes"))
    else {
        return &[];
    };
    let mut out = Vec::new();
    for entry in list {
        if let NbtTag::Compound(entry_c) = entry
            && let Some(attr_name) = entry_c.get_string("attribute")
            && let Some(attribute) = Attributes::ALL
                .iter()
                .find(|a| a.name == normalize_id(attr_name))
        {
            let id = intern_str(entry_c.get_string("id").unwrap_or("minecraft:enchantment"));
            let amount = entry_c
                .get("amount")
                .map_or(LevelBasedValue::Constant(0.0), parse_level_based_value);
            let operation = match entry_c.get_string("operation").unwrap_or("add_value") {
                "add_multiplied_base" => Operation::AddMultipliedBase,
                "add_multiplied_total" => Operation::AddMultipliedTotal,
                _ => Operation::AddValue,
            };
            out.push(EnchantmentAttributeEffect {
                attribute,
                id,
                amount,
                operation,
            });
        }
    }
    if out.is_empty() {
        &[]
    } else {
        Box::leak(out.into_boxed_slice())
    }
}

fn parse_enchantment_effects(effects_nbt: Option<&NbtCompound>) -> EnchantmentEffects {
    let eff = |k: &str| {
        let namespaced = format!("minecraft:{k}");
        let v = parse_value_effects(effects_nbt, &namespaced);
        if v.is_empty() {
            parse_value_effects(effects_nbt, k)
        } else {
            v
        }
    };
    EnchantmentEffects {
        projectile_spawned: parse_entity_effects(effects_nbt, "minecraft:projectile_spawned"),
        post_attack: parse_targeted_entity_effects(effects_nbt, "minecraft:post_attack"),
        post_piercing_attack: &[],
        projectile_count: eff("projectile_count"),
        projectile_spread: eff("projectile_spread"),
        projectile_piercing: eff("projectile_piercing"),
        ammo_use: eff("ammo_use"),
        damage: eff("damage"),
        knockback: eff("knockback"),
        armor_effectiveness: eff("armor_effectiveness"),
        damage_protection: eff("damage_protection"),
        hit_block: parse_entity_effects(effects_nbt, "minecraft:hit_block"),
        item_damage: eff("item_damage"),
        equipment_drops: &[],
        fishing_time_reduction: eff("fishing_time_reduction"),
        fishing_luck_bonus: eff("fishing_luck_bonus"),
        block_experience: eff("block_experience"),
        mob_experience: eff("mob_experience"),
        repair_with_xp: eff("repair_with_xp"),
        smash_damage_per_fallen_block: eff("smash_damage_per_fallen_block"),
        trident_return_acceleration: eff("trident_return_acceleration"),
        trident_spin_attack_strength: parse_single_value_effect(
            effects_nbt,
            "minecraft:trident_spin_attack_strength",
        ),
        crossbow_charge_time: parse_single_value_effect(
            effects_nbt,
            "minecraft:crossbow_charge_time",
        ),
        location_changed: parse_entity_effects(effects_nbt, "minecraft:location_changed"),
        tick: parse_entity_effects(effects_nbt, "minecraft:tick"),
        attributes: parse_attribute_effects(effects_nbt),
        prevent_armor_change: effects_nbt
            .is_some_and(|c| c.get("minecraft:prevent_armor_change").is_some()),
        prevent_equipment_drop: effects_nbt
            .is_some_and(|c| c.get("minecraft:prevent_equipment_drop").is_some()),
    }
}

fn parse_runtime_enchantment(
    id: u8,
    norm_id: &str,
    compound: &NbtCompound,
    snap: &mut RuntimeRegistrySnapshot,
) -> &'static Enchantment {
    let description = compound
        .get("description")
        .and_then(tag_as_string)
        .unwrap_or_else(|| norm_id.to_owned());
    let supported_items = parse_item_set_tag(
        compound.get("supported_items"),
        norm_id,
        "supported_items",
        snap,
    )
    .unwrap_or_else(|| intern_tag(Vec::new(), Vec::new(), ""));
    let primary_items = parse_item_set_tag(
        compound.get("primary_items"),
        norm_id,
        "primary_items",
        snap,
    );
    let exclusive_set = parse_exclusive_set_tag(compound.get("exclusive_set"), norm_id, snap);
    let max_level = compound
        .get("max_level")
        .and_then(tag_as_i32)
        .unwrap_or(1)
        .max(1);
    let weight = compound
        .get("weight")
        .and_then(tag_as_i32)
        .unwrap_or(1)
        .max(1);
    let anvil_cost = compound
        .get("anvil_cost")
        .and_then(tag_as_i32)
        .unwrap_or(1)
        .max(0) as u32;
    let min_cost = parse_cost(compound.get("min_cost"), 1, 1);
    let max_cost = parse_cost(compound.get("max_cost"), 10, 1);

    let slots: &'static [AttributeModifierSlot] =
        compound
            .get_list("slots")
            .map_or(&[AttributeModifierSlot::Any], |list| {
                let parsed: Vec<AttributeModifierSlot> = list
                    .iter()
                    .filter_map(|tag| match tag {
                        NbtTag::String(s) => parse_slot(s),
                        _ => None,
                    })
                    .collect();
                if parsed.is_empty() {
                    &[AttributeModifierSlot::Any][..]
                } else {
                    Box::leak(parsed.into_boxed_slice())
                }
            });

    let effects = parse_enchantment_effects(compound.get_compound("effects"));
    let interned_key = intern_str(norm_id);
    let fingerprint = format!("{id}:{norm_id}:{max_level}:{weight}:{anvil_cost}:{compound:?}");
    intern_enchantment(
        fingerprint,
        Enchantment {
            id,
            name: interned_key,
            registry_key: interned_key,
            description: intern_str(&description),
            anvil_cost,
            supported_items,
            primary_items,
            exclusive_set,
            max_level,
            slots,
            weight,
            min_cost,
            max_cost,
            effects,
        },
    )
}
