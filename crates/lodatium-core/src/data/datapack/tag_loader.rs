//! Unified datapack tag loader, graph resolver, and validator.
//!
//! Handles both generic registry tags (`data/<ns>/tags/<category>/*.json`) and function tags
//! (`data/<ns>/tags/function/*.json`):
//! - `replace: true` / `replace: false` merge semantics across pack priority order
//! - String entries and object entries `{"id": "...", "required": true|false}`
//! - Nested tag references `#namespace:tag` with cycle detection
//! - `filter.block` suppression of lower packs and vanilla tags
//! - Validation against built-in vanilla registries and dynamic datapack registries

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::Arc;

use lodatium_data::registry::RegistryEntryData;
use lodatium_data::tag::{RegistryKey, get_latest_map};
use lodatium_data::tag_runtime::{RuntimeTagData, RuntimeTagSnapshot};
use serde::Deserialize;
use tracing::warn;

use super::pack_meta::PackFilterPattern;
use super::pack_resources::{VanillaResourceFilter, normalize_resource_id, split_resource_id};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DynamicTagEntry {
    pub id: String,
    pub values: Vec<String>,
}

/// A single raw entry inside a tag JSON file before reference expansion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawTagRef {
    /// Entry identifier, optionally prefixed with `#` when referencing another tag.
    pub id: String,
    pub required: bool,
}

/// Accumulated raw tag definition across enabled packs before resolution.
#[derive(Clone, Debug, Default)]
pub struct RawTagDefinition {
    /// True if at least one pack explicitly set `"replace": true` (so vanilla base entries are
    /// NOT merged underneath when resolving).
    pub replace_base: bool,
    pub entries: Vec<RawTagRef>,
}

/// Diagnostic produced while resolving a tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagDiagnostic {
    pub category: String,
    pub tag_id: String,
    pub message: String,
}

#[derive(Deserialize, Debug)]
struct RawTagFile {
    #[serde(default)]
    replace: bool,
    #[serde(default)]
    values: Vec<RawTagValue>,
}

#[derive(Deserialize, Debug)]
#[serde(untagged)]
enum RawTagValue {
    String(String),
    Object {
        id: String,
        #[serde(default = "default_required")]
        required: bool,
    },
}

const fn default_required() -> bool {
    true
}

/// Maps legacy plural tag folder names to their canonical singular JE 26.4.1 category names.
#[must_use]
pub fn canonical_tag_category(raw_category: &str) -> &str {
    match raw_category {
        "blocks" => "block",
        "items" => "item",
        "entity_types" => "entity_type",
        "fluids" => "fluid",
        "functions" => "function",
        "game_events" => "game_event",
        "damage_types" => "damage_type",
        "enchantments" => "enchantment",
        "instruments" => "instrument",
        "painting_variants" => "painting_variant",
        "banner_patterns" => "banner_pattern",
        "point_of_interest_types" => "point_of_interest_type",
        "potions" => "potion",
        "dialogs" => "dialog",
        "timelines" => "timeline",
        "villager_trades" => "villager_trade",
        "block_sound_sets" => "block_sound_set",
        "worldgen/biomes" => "worldgen/biome",
        "worldgen/structures" => "worldgen/structure",
        "worldgen/configured_features" => "worldgen/configured_feature",
        "worldgen/flat_level_generator_presets" => "worldgen/flat_level_generator_preset",
        "worldgen/world_presets" => "worldgen/world_preset",
        other => other,
    }
}

/// Applies `filter.block` patterns from a higher-priority pack to accumulated raw tags.
pub fn filter_raw_tags<S1: std::hash::BuildHasher, S2: std::hash::BuildHasher>(
    raw_tags: &mut HashMap<String, HashMap<String, RawTagDefinition, S1>, S2>,
    filters: &[PackFilterPattern],
) {
    if filters.is_empty() {
        return;
    }
    for (category, cat_map) in raw_tags.iter_mut() {
        cat_map.retain(|tag_id, _| {
            let (ns, path) = split_resource_id(tag_id);
            let rel = format!("tags/{category}/{path}.json");
            !filters.iter().any(|p| p.matches(ns, &rel))
        });
    }
}

/// Loads raw tag files from `<namespace_dir>/tags/` into `raw_tags` (category -> `tag_id` -> def).
/// Returns the number of tag files successfully parsed.
pub fn load_raw_tags_from_dir<S1: std::hash::BuildHasher + Default, S2: std::hash::BuildHasher>(
    namespace: &str,
    tags_dir: &Path,
    raw_tags: &mut HashMap<String, HashMap<String, RawTagDefinition, S1>, S2>,
) -> usize {
    let mut total_loaded = 0;
    let Ok(entries) = fs::read_dir(tags_dir) else {
        return 0;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        let cat_name = entry.file_name().to_string_lossy().into_owned();
        if cat_name == "worldgen" {
            if let Ok(wg_entries) = fs::read_dir(&path) {
                for wg_entry in wg_entries.flatten() {
                    let wg_path = wg_entry.path();
                    if wg_path.is_dir() {
                        let raw_cat =
                            format!("worldgen/{}", wg_entry.file_name().to_string_lossy());
                        let cat = canonical_tag_category(&raw_cat).to_owned();
                        let category_map = raw_tags.entry(cat).or_default();
                        total_loaded += load_raw_tag_category_recursive(
                            namespace,
                            &wg_path,
                            &wg_path,
                            category_map,
                        );
                    }
                }
            }
        } else {
            let cat = canonical_tag_category(&cat_name).to_owned();
            let category_map = raw_tags.entry(cat).or_default();
            total_loaded += load_raw_tag_category_recursive(namespace, &path, &path, category_map);
        }
    }

    total_loaded
}

fn load_raw_tag_category_recursive<S: std::hash::BuildHasher>(
    namespace: &str,
    base_dir: &Path,
    current_dir: &Path,
    category_map: &mut HashMap<String, RawTagDefinition, S>,
) -> usize {
    let Ok(entries) = fs::read_dir(current_dir) else {
        return 0;
    };
    let mut loaded = 0;

    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            loaded += load_raw_tag_category_recursive(namespace, base_dir, &path, category_map);
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            && let Ok(rel_path) = path.strip_prefix(base_dir)
        {
            let mut stem_path = rel_path.to_string_lossy().into_owned();
            if let Some(stem) = stem_path.strip_suffix(".json") {
                stem_path = stem.to_owned();
            }
            let stem_path = stem_path.replace('\\', "/");
            let tag_id = format!("{namespace}:{stem_path}");

            match super::read_json_file(&path) {
                Ok(content) => match serde_json::from_str::<RawTagFile>(&content) {
                    Ok(raw) => {
                        let mut parsed_refs = Vec::with_capacity(raw.values.len());
                        for val in raw.values {
                            match val {
                                RawTagValue::String(s) => parsed_refs.push(RawTagRef {
                                    id: normalize_tag_ref(&s),
                                    required: true,
                                }),
                                RawTagValue::Object { id, required } => {
                                    parsed_refs.push(RawTagRef {
                                        id: normalize_tag_ref(&id),
                                        required,
                                    });
                                }
                            }
                        }

                        if raw.replace {
                            category_map.insert(
                                tag_id,
                                RawTagDefinition {
                                    replace_base: true,
                                    entries: parsed_refs,
                                },
                            );
                        } else {
                            let def = category_map.entry(tag_id).or_default();
                            def.entries.extend(parsed_refs);
                        }
                        loaded += 1;
                    }
                    Err(err) => {
                        warn!(
                            "Failed to parse tag '{tag_id}' at '{}': {err}",
                            path.display()
                        );
                    }
                },
                Err(err) => {
                    warn!(
                        "Failed to read tag '{tag_id}' at '{}': {err}",
                        path.display()
                    );
                }
            }
        }
    }

    loaded
}

fn normalize_tag_ref(raw: &str) -> String {
    raw.strip_prefix('#').map_or_else(
        || normalize_resource_id(raw),
        |rest| format!("#{}", normalize_resource_id(rest)),
    )
}

/// Legacy compatibility helper used by unit tests and direct callers.
pub fn load_tags_from_dir<S1: std::hash::BuildHasher + Default, S2: std::hash::BuildHasher>(
    namespace: &str,
    tags_dir: &Path,
    tags: &mut HashMap<String, HashMap<String, DynamicTagEntry, S1>, S2>,
) -> usize {
    let mut raw: HashMap<String, HashMap<String, RawTagDefinition>> = HashMap::new();
    let count = load_raw_tags_from_dir(namespace, tags_dir, &mut raw);
    for (category, cat_map) in raw {
        let out_cat = tags.entry(category).or_default();
        for (tag_id, def) in cat_map {
            let values: Vec<String> = def.entries.into_iter().map(|e| e.id).collect();
            if def.replace_base {
                out_cat.insert(tag_id.clone(), DynamicTagEntry { id: tag_id, values });
            } else {
                let entry = out_cat
                    .entry(tag_id.clone())
                    .or_insert_with(|| DynamicTagEntry {
                        id: tag_id,
                        values: Vec::new(),
                    });
                for val in values {
                    if !entry.values.contains(&val) {
                        entry.values.push(val);
                    }
                }
            }
        }
    }
    count
}

/// Resolves function tags (`data/<ns>/tags/function/*.json`) with `replace: true`,
/// optional/required entries, nested `#tag` references, and cycle protection.
#[allow(clippy::implicit_hasher)]
pub fn resolve_function_tags<S: std::hash::BuildHasher>(
    raw_function_tags: &HashMap<String, RawTagDefinition>,
    loaded_functions: &HashMap<String, Vec<String>, S>,
    diagnostics: &mut Vec<TagDiagnostic>,
) -> HashMap<String, Vec<String>> {
    let mut resolved: HashMap<String, Vec<String>> = HashMap::new();
    let mut failed: HashSet<String> = HashSet::new();
    let mut visiting: HashSet<String> = HashSet::new();

    let mut tag_ids: Vec<&String> = raw_function_tags.keys().collect();
    tag_ids.sort_unstable();

    for tag_id in tag_ids {
        let _ = resolve_single_function_tag(
            tag_id,
            raw_function_tags,
            loaded_functions,
            &mut resolved,
            &mut failed,
            &mut visiting,
            diagnostics,
        );
    }

    resolved
}

fn resolve_single_function_tag<S: std::hash::BuildHasher>(
    tag_id: &str,
    raw_tags: &HashMap<String, RawTagDefinition>,
    loaded_functions: &HashMap<String, Vec<String>, S>,
    resolved: &mut HashMap<String, Vec<String>>,
    failed: &mut HashSet<String>,
    visiting: &mut HashSet<String>,
    diagnostics: &mut Vec<TagDiagnostic>,
) -> Option<Vec<String>> {
    if let Some(existing) = resolved.get(tag_id) {
        return Some(existing.clone());
    }
    if failed.contains(tag_id) {
        return None;
    }
    if !visiting.insert(tag_id.to_owned()) {
        diagnostics.push(TagDiagnostic {
            category: "function".to_owned(),
            tag_id: tag_id.to_owned(),
            message: format!("Circular function tag reference involving '#{tag_id}'"),
        });
        failed.insert(tag_id.to_owned());
        return None;
    }

    let Some(def) = raw_tags.get(tag_id) else {
        visiting.remove(tag_id);
        return None;
    };

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut missing_required = Vec::new();

    for entry in &def.entries {
        if let Some(nested_tag) = entry.id.strip_prefix('#') {
            if let Some(nested_values) = resolve_single_function_tag(
                nested_tag,
                raw_tags,
                loaded_functions,
                resolved,
                failed,
                visiting,
                diagnostics,
            ) {
                for fn_id in nested_values {
                    if seen.insert(fn_id.clone()) {
                        out.push(fn_id);
                    }
                }
            } else if entry.required {
                missing_required.push(entry.id.clone());
            }
        } else if loaded_functions.contains_key(&entry.id) {
            if seen.insert(entry.id.clone()) {
                out.push(entry.id.clone());
            }
        } else if entry.required {
            missing_required.push(entry.id.clone());
        }
    }

    visiting.remove(tag_id);

    if !missing_required.is_empty() {
        diagnostics.push(TagDiagnostic {
            category: "function".to_owned(),
            tag_id: tag_id.to_owned(),
            message: format!(
                "Couldn't load function tag '{tag_id}': missing required references {missing_required:?}"
            ),
        });
        failed.insert(tag_id.to_owned());
        return None;
    }

    resolved.insert(tag_id.to_owned(), out.clone());
    Some(out)
}

/// Resolved tags ready for both `DatapackManager` queries and `lodatium_data::tag_runtime`.
pub struct ResolvedTagsBundle {
    pub runtime_snapshot: Arc<RuntimeTagSnapshot>,
    pub dynamic_tags: HashMap<String, HashMap<String, DynamicTagEntry>>,
    pub diagnostics: Vec<TagDiagnostic>,
}

/// Resolves all generic datapack tags merged with vanilla static tags.
///
/// Validates entries against built-in and dynamic registries, handling `replace`, nested `#tag`,
/// optional/required refs, cycles, and `filter.block` suppressions.
#[must_use]
#[allow(clippy::implicit_hasher, clippy::too_many_lines)]
pub fn resolve_all_generic_tags(
    raw_tags: &HashMap<String, HashMap<String, RawTagDefinition>>,
    vanilla_filter: &VanillaResourceFilter,
    dynamic_registries: &HashMap<String, HashMap<String, RegistryEntryData>>,
    dynamic_registry_manager: &super::dynamic_registry_manager::DynamicRegistryManager,
) -> ResolvedTagsBundle {
    let mut diagnostics = Vec::new();
    let mut by_key: HashMap<RegistryKey, HashMap<String, RuntimeTagData>> = HashMap::new();
    let mut extra_categories: HashMap<String, HashMap<String, Vec<String>>> = HashMap::new();
    let mut dynamic_tags: HashMap<String, HashMap<String, DynamicTagEntry>> = HashMap::new();

    let has_vanilla_filters =
        vanilla_filter.vanilla_disabled || !vanilla_filter.patterns_after_vanilla.is_empty();

    // 1. Resolve every standard RegistryKey that has datapack overrides OR active vanilla filters.
    for &key in RegistryKey::ALL {
        let cat_str = key.identifier_string();
        let pack_cat = raw_tags.get(cat_str);

        let vanilla_map = get_latest_map(key);
        let any_vanilla_filtered = has_vanilla_filters
            && (vanilla_filter.vanilla_disabled
                || vanilla_map
                    .keys()
                    .any(|tag_id| vanilla_filter.is_vanilla_tag_suppressed(cat_str, tag_id)));

        if pack_cat.is_none() && !any_vanilla_filtered {
            continue;
        }

        // Build lookup table for valid entry IDs -> numeric u16 ID in this registry.
        let id_lookup =
            build_registry_entry_lookup(key, dynamic_registries, dynamic_registry_manager);

        // Merge vanilla base tags (unfiltered) with datapack raw definitions.
        let mut combined_raw: HashMap<String, RawTagDefinition> = HashMap::new();
        if !vanilla_filter.vanilla_disabled {
            for (&tag_id, &static_tag) in vanilla_map.entries() {
                if vanilla_filter.is_vanilla_tag_suppressed(cat_str, tag_id) {
                    continue;
                }
                let full_tag_id = normalize_resource_id(tag_id);
                let entries = static_tag
                    .0
                    .iter()
                    .map(|name| RawTagRef {
                        id: normalize_resource_id(name),
                        required: false,
                    })
                    .collect();
                combined_raw.insert(
                    full_tag_id,
                    RawTagDefinition {
                        replace_base: false,
                        entries,
                    },
                );
            }
        }

        if let Some(cat_overrides) = pack_cat {
            for (tag_id, def) in cat_overrides {
                let full_tag_id = normalize_resource_id(tag_id);
                if def.replace_base {
                    combined_raw.insert(full_tag_id, def.clone());
                } else {
                    let existing = combined_raw.entry(full_tag_id).or_default();
                    existing.entries.extend(def.entries.iter().cloned());
                }
            }
        }

        let resolved_cat =
            resolve_registry_tag_category(cat_str, &combined_raw, &id_lookup, &mut diagnostics);

        let mut dyn_cat = HashMap::with_capacity(resolved_cat.len());
        for (tag_id, data) in &resolved_cat {
            dyn_cat.insert(
                tag_id.clone(),
                DynamicTagEntry {
                    id: tag_id.clone(),
                    values: data
                        .names
                        .iter()
                        .map(|n| normalize_resource_id(n))
                        .collect(),
                },
            );
        }
        dynamic_tags.insert(cat_str.to_owned(), dyn_cat);
        by_key.insert(key, resolved_cat);
    }

    // 2. Resolve any extra/custom tag categories not in RegistryKey (excluding `function`,
    // which is handled separately by `resolve_function_tags`).
    for (category, cat_overrides) in raw_tags {
        if category == "function" || RegistryKey::from_string(category).is_some() {
            continue;
        }
        let resolved_extra =
            resolve_untyped_tag_category(category, cat_overrides, &mut diagnostics);
        let mut dyn_cat = HashMap::with_capacity(resolved_extra.len());
        for (tag_id, values) in &resolved_extra {
            dyn_cat.insert(
                tag_id.clone(),
                DynamicTagEntry {
                    id: tag_id.clone(),
                    values: values.clone(),
                },
            );
        }
        dynamic_tags.insert(category.clone(), dyn_cat);
        extra_categories.insert(category.clone(), resolved_extra);
    }

    let runtime_snapshot = Arc::new(RuntimeTagSnapshot {
        by_key,
        extra_categories,
        vanilla_disabled: vanilla_filter.vanilla_disabled,
    });

    ResolvedTagsBundle {
        runtime_snapshot,
        dynamic_tags,
        diagnostics,
    }
}

fn resolve_registry_tag_category(
    category: &str,
    combined_raw: &HashMap<String, RawTagDefinition>,
    id_lookup: &HashMap<String, u16>,
    diagnostics: &mut Vec<TagDiagnostic>,
) -> HashMap<String, RuntimeTagData> {
    let mut resolved: HashMap<String, RuntimeTagData> = HashMap::new();
    let mut failed: HashSet<String> = HashSet::new();
    let mut visiting: HashSet<String> = HashSet::new();

    let mut tag_ids: Vec<&String> = combined_raw.keys().collect();
    tag_ids.sort_unstable();

    for tag_id in tag_ids {
        let _ = resolve_single_registry_tag(
            category,
            tag_id,
            combined_raw,
            id_lookup,
            &mut resolved,
            &mut failed,
            &mut visiting,
            diagnostics,
        );
    }

    resolved
}

#[allow(clippy::too_many_arguments)]
fn resolve_single_registry_tag(
    category: &str,
    tag_id: &str,
    combined_raw: &HashMap<String, RawTagDefinition>,
    id_lookup: &HashMap<String, u16>,
    resolved: &mut HashMap<String, RuntimeTagData>,
    failed: &mut HashSet<String>,
    visiting: &mut HashSet<String>,
    diagnostics: &mut Vec<TagDiagnostic>,
) -> Option<RuntimeTagData> {
    if let Some(existing) = resolved.get(tag_id) {
        return Some(existing.clone());
    }
    if failed.contains(tag_id) {
        return None;
    }
    if !visiting.insert(tag_id.to_owned()) {
        diagnostics.push(TagDiagnostic {
            category: category.to_owned(),
            tag_id: tag_id.to_owned(),
            message: format!("Circular tag reference in '{category}' involving '#{tag_id}'"),
        });
        failed.insert(tag_id.to_owned());
        return None;
    }

    let Some(def) = combined_raw.get(tag_id) else {
        visiting.remove(tag_id);
        return None;
    };

    let mut names = Vec::new();
    let mut ids = Vec::new();
    let mut seen_names = HashSet::new();
    let mut seen_ids = HashSet::new();
    let mut missing_required = Vec::new();

    for entry in &def.entries {
        if let Some(nested_tag) = entry.id.strip_prefix('#') {
            if let Some(nested) = resolve_single_registry_tag(
                category,
                nested_tag,
                combined_raw,
                id_lookup,
                resolved,
                failed,
                visiting,
                diagnostics,
            ) {
                for name in nested.names {
                    if seen_names.insert(name.clone()) {
                        names.push(name);
                    }
                }
                for id in nested.ids {
                    if seen_ids.insert(id) {
                        ids.push(id);
                    }
                }
            } else if entry.required {
                missing_required.push(entry.id.clone());
            }
        } else {
            let full = normalize_resource_id(&entry.id);
            let short = full.strip_prefix("minecraft:").unwrap_or(&full);
            if let Some(&numeric_id) = id_lookup.get(&full).or_else(|| id_lookup.get(short)) {
                let stored_name = short.to_owned();
                if seen_names.insert(stored_name.clone()) {
                    names.push(stored_name);
                }
                if seen_ids.insert(numeric_id) {
                    ids.push(numeric_id);
                }
            } else if entry.required {
                missing_required.push(entry.id.clone());
            }
        }
    }

    visiting.remove(tag_id);

    if !missing_required.is_empty() {
        diagnostics.push(TagDiagnostic {
            category: category.to_owned(),
            tag_id: tag_id.to_owned(),
            message: format!(
                "Couldn't load tag '{category}/{tag_id}': missing required references {missing_required:?}"
            ),
        });
        failed.insert(tag_id.to_owned());
        return None;
    }

    let data = RuntimeTagData::new(names, ids);
    resolved.insert(tag_id.to_owned(), data.clone());
    Some(data)
}

fn resolve_untyped_tag_category(
    category: &str,
    raw_tags: &HashMap<String, RawTagDefinition>,
    diagnostics: &mut Vec<TagDiagnostic>,
) -> HashMap<String, Vec<String>> {
    let mut resolved: HashMap<String, Vec<String>> = HashMap::new();
    let mut failed: HashSet<String> = HashSet::new();
    let mut visiting: HashSet<String> = HashSet::new();

    let mut tag_ids: Vec<&String> = raw_tags.keys().collect();
    tag_ids.sort_unstable();

    for tag_id in tag_ids {
        let _ = resolve_single_untyped_tag(
            category,
            tag_id,
            raw_tags,
            &mut resolved,
            &mut failed,
            &mut visiting,
            diagnostics,
        );
    }

    resolved
}

fn resolve_single_untyped_tag(
    category: &str,
    tag_id: &str,
    raw_tags: &HashMap<String, RawTagDefinition>,
    resolved: &mut HashMap<String, Vec<String>>,
    failed: &mut HashSet<String>,
    visiting: &mut HashSet<String>,
    diagnostics: &mut Vec<TagDiagnostic>,
) -> Option<Vec<String>> {
    if let Some(existing) = resolved.get(tag_id) {
        return Some(existing.clone());
    }
    if failed.contains(tag_id) {
        return None;
    }
    if !visiting.insert(tag_id.to_owned()) {
        diagnostics.push(TagDiagnostic {
            category: category.to_owned(),
            tag_id: tag_id.to_owned(),
            message: format!("Circular tag reference in '{category}' involving '#{tag_id}'"),
        });
        failed.insert(tag_id.to_owned());
        return None;
    }

    let Some(def) = raw_tags.get(tag_id) else {
        visiting.remove(tag_id);
        return None;
    };

    let mut values = Vec::new();
    let mut seen = HashSet::new();
    let mut missing_required = Vec::new();

    for entry in &def.entries {
        if let Some(nested_tag) = entry.id.strip_prefix('#') {
            if let Some(nested) = resolve_single_untyped_tag(
                category,
                nested_tag,
                raw_tags,
                resolved,
                failed,
                visiting,
                diagnostics,
            ) {
                for v in nested {
                    if seen.insert(v.clone()) {
                        values.push(v);
                    }
                }
            } else if entry.required {
                missing_required.push(entry.id.clone());
            }
        } else if seen.insert(entry.id.clone()) {
            values.push(entry.id.clone());
        }
    }

    visiting.remove(tag_id);

    if !missing_required.is_empty() {
        diagnostics.push(TagDiagnostic {
            category: category.to_owned(),
            tag_id: tag_id.to_owned(),
            message: format!(
                "Couldn't load tag '{category}/{tag_id}': missing required references {missing_required:?}"
            ),
        });
        failed.insert(tag_id.to_owned());
        return None;
    }

    resolved.insert(tag_id.to_owned(), values.clone());
    Some(values)
}

/// Builds a map of `normalized_id -> u16` for every valid entry in `key`, combining built-in
/// vanilla registries and any dynamic datapack registry entries.
#[allow(clippy::too_many_lines)]
fn build_registry_entry_lookup(
    key: RegistryKey,
    dynamic_registries: &HashMap<String, HashMap<String, RegistryEntryData>>,
    dynamic_registry_manager: &super::dynamic_registry_manager::DynamicRegistryManager,
) -> HashMap<String, u16> {
    let mut map = HashMap::new();
    let insert = |map: &mut HashMap<String, u16>, name: &str, id: u16| {
        let full = normalize_resource_id(name);
        map.insert(full, id);
        if let Some(short) = name.strip_prefix("minecraft:") {
            map.insert(short.to_owned(), id);
        } else if !name.contains(':') {
            map.insert(name.to_owned(), id);
        }
    };

    // 1. Seed from any static vanilla tags already resolved for this category (covers all
    // datapack-backed static registries such as block_sound_set, dialog, timeline, villager_trade,
    // worldgen/structure, worldgen/configured_feature, etc.).
    for &static_tag in get_latest_map(key).values() {
        for (name, &id) in static_tag.0.iter().zip(static_tag.1.iter()) {
            insert(&mut map, name, id);
        }
    }

    // 2. Seed complete built-in registries so entries not present in any vanilla tag are still
    // valid targets for custom datapack tags!
    match key {
        RegistryKey::Block => {
            for id in 0..u16::MAX {
                let Some(block_id) = lodatium_data::BlockId::new(id) else {
                    break;
                };
                let block = lodatium_data::Block::from_id(block_id);
                insert(&mut map, block.name, id);
            }
        }
        RegistryKey::Item => {
            for id in 0..u16::MAX {
                let Some(item) = lodatium_data::item::Item::from_id(id) else {
                    break;
                };
                insert(&mut map, item.registry_key, id);
            }
        }
        RegistryKey::EntityType => {
            for id in 0..u16::MAX {
                let Some(entity) = lodatium_data::entity::EntityType::from_raw(id) else {
                    break;
                };
                insert(&mut map, entity.resource_name, id);
            }
        }
        RegistryKey::Fluid => {
            for id in 0..u16::MAX {
                let Some(fluid) = lodatium_data::fluid::Fluid::from_id(id) else {
                    break;
                };
                insert(&mut map, fluid.name, id);
            }
        }
        RegistryKey::GameEvent => {
            use lodatium_data::game_event::GameEvent as GE;
            const ALL_GAME_EVENTS: &[GE] = &[
                GE::BlockActivate,
                GE::BlockAttach,
                GE::BlockChange,
                GE::BlockClose,
                GE::BlockDeactivate,
                GE::BlockDestroy,
                GE::BlockDetach,
                GE::BlockOpen,
                GE::BlockPlace,
                GE::Bounce,
                GE::ContainerClose,
                GE::ContainerOpen,
                GE::Drink,
                GE::Eat,
                GE::ElytraGlide,
                GE::EntityDamage,
                GE::EntityDie,
                GE::EntityDismount,
                GE::EntityInteract,
                GE::EntityMount,
                GE::EntityPlace,
                GE::EntityAction,
                GE::Equip,
                GE::Explode,
                GE::Flap,
                GE::FluidPickup,
                GE::FluidPlace,
                GE::HitGround,
                GE::InstrumentPlay,
                GE::ItemInteractFinish,
                GE::ItemInteractStart,
                GE::JukeboxPlay,
                GE::JukeboxStopPlay,
                GE::LightningStrike,
                GE::NoteBlockPlay,
                GE::PrimeFuse,
                GE::ProjectileLand,
                GE::ProjectileShoot,
                GE::SculkSensorTendrilsClicking,
                GE::Shear,
                GE::Shriek,
                GE::Splash,
                GE::Step,
                GE::Swim,
                GE::Teleport,
                GE::Unequip,
                GE::Resonate1,
                GE::Resonate2,
                GE::Resonate3,
                GE::Resonate4,
                GE::Resonate5,
                GE::Resonate6,
                GE::Resonate7,
                GE::Resonate8,
                GE::Resonate9,
                GE::Resonate10,
                GE::Resonate11,
                GE::Resonate12,
                GE::Resonate13,
                GE::Resonate14,
                GE::Resonate15,
            ];
            for &event in ALL_GAME_EVENTS {
                insert(&mut map, event.name(), event as u16);
            }
        }
        RegistryKey::Potion => {
            for id in 0..=u8::MAX {
                let Some(potion) = lodatium_data::potion::Potion::from_id(id) else {
                    break;
                };
                insert(&mut map, potion.name, u16::from(id));
            }
        }
        RegistryKey::PointOfInterestType => {
            for &poi in lodatium_data::poi_type::PoiType::ALL {
                insert(&mut map, poi.name(), u16::from(poi.id()));
            }
        }
        RegistryKey::WorldgenBiome => {
            for id in 0..=u8::MAX {
                if let Some(biome) = lodatium_data::biome::Biome::from_id(id) {
                    insert(&mut map, biome.registry_id, u16::from(id));
                }
            }
        }
        RegistryKey::DamageType => {
            for id in 0..=u8::MAX {
                if let Some(dt) = lodatium_data::damage::DamageType::from_id(id) {
                    insert(&mut map, dt.message_id, u16::from(id));
                }
            }
        }
        RegistryKey::Enchantment => {
            for id in 0..=u8::MAX {
                if let Some(ench) = lodatium_data::enchantment::Enchantment::from_id(id) {
                    insert(&mut map, ench.name, u16::from(id));
                }
            }
        }
        _ => {}
    }

    // 3. Overlay all entries from DynamicRegistryManager (synced vanilla + custom datapack entries,
    // ensuring canonical network raw IDs match what clients receive in `CRegistryData`).
    let reg_id = format!("minecraft:{}", key.identifier_string());
    let synced_entries = dynamic_registry_manager.get_registry_entries(&reg_id);
    for (idx, entry) in synced_entries.iter().enumerate() {
        if let Ok(raw_id) = u16::try_from(idx) {
            insert(&mut map, &entry.entry_id, raw_id);
        }
    }

    // Also include any pending custom registry entries not yet applied to dynamic_registry_manager.
    if let Some(custom_map) = dynamic_registries
        .get(&reg_id)
        .or_else(|| dynamic_registries.get(key.identifier_string()))
    {
        let mut next_id = map
            .values()
            .copied()
            .max()
            .map_or(0, |m| m.saturating_add(1));
        let mut custom_ids: Vec<&String> = custom_map.keys().collect();
        custom_ids.sort_unstable();
        for entry_id in custom_ids {
            let full = normalize_resource_id(entry_id);
            if !map.contains_key(&full) {
                insert(&mut map, &full, next_id);
                next_id = next_id.saturating_add(1);
            }
        }
    }

    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_load_tags() {
        let temp = tempfile::tempdir().expect("tempdir");
        let tags_dir = temp.path().join("tags");
        let block_tags = tags_dir.join("block");
        fs::create_dir_all(&block_tags).expect("create dir");
        fs::write(
            block_tags.join("custom_tag.json"),
            r#"{"replace": false, "values": ["minecraft:stone", {"id": "minecraft:dirt", "required": false}]}"#,
        )
        .expect("write");

        let mut map: HashMap<String, HashMap<String, DynamicTagEntry>> = HashMap::new();
        let loaded = load_tags_from_dir("custom", &tags_dir, &mut map);
        assert_eq!(loaded, 1);
        let block_map = map.get("block").expect("block tags");
        let entry = block_map.get("custom:custom_tag").expect("custom_tag");
        assert_eq!(entry.values, ["minecraft:stone", "minecraft:dirt"]);
    }

    #[test]
    fn resolves_nested_tags_replace_optional_and_detects_cycles() {
        let mut raw_fn_tags: HashMap<String, RawTagDefinition> = HashMap::new();
        raw_fn_tags.insert(
            "test:base".to_owned(),
            RawTagDefinition {
                replace_base: false,
                entries: vec![
                    RawTagRef {
                        id: "test:a".to_owned(),
                        required: true,
                    },
                    RawTagRef {
                        id: "test:missing_opt".to_owned(),
                        required: false,
                    },
                ],
            },
        );
        raw_fn_tags.insert(
            "test:outer".to_owned(),
            RawTagDefinition {
                replace_base: true,
                entries: vec![
                    RawTagRef {
                        id: "#test:base".to_owned(),
                        required: true,
                    },
                    RawTagRef {
                        id: "test:b".to_owned(),
                        required: true,
                    },
                ],
            },
        );
        raw_fn_tags.insert(
            "test:cycle_a".to_owned(),
            RawTagDefinition {
                replace_base: false,
                entries: vec![RawTagRef {
                    id: "#test:cycle_b".to_owned(),
                    required: true,
                }],
            },
        );
        raw_fn_tags.insert(
            "test:cycle_b".to_owned(),
            RawTagDefinition {
                replace_base: false,
                entries: vec![RawTagRef {
                    id: "#test:cycle_a".to_owned(),
                    required: true,
                }],
            },
        );

        let mut functions = HashMap::new();
        functions.insert("test:a".to_owned(), vec!["say a".to_owned()]);
        functions.insert("test:b".to_owned(), vec!["say b".to_owned()]);

        let mut diagnostics = Vec::new();
        let resolved = resolve_function_tags(&raw_fn_tags, &functions, &mut diagnostics);
        assert_eq!(resolved["test:outer"], ["test:a", "test:b"]);
        assert!(!resolved.contains_key("test:cycle_a"));
        assert!(!resolved.contains_key("test:cycle_b"));
        assert!(diagnostics.iter().any(|d| d.message.contains("Circular")));
    }
}
