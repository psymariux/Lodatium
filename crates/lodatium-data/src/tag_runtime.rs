//! Runtime datapack tag overlay for `lodatium-data`.
//!
//! Vanilla worlds pay a single relaxed/acquire atomic load with zero locks. When datapacks
//! override or add tags, `DatapackManager` publishes an immutable `RuntimeTagSnapshot` here so
//! every gameplay subsystem (`Taggable::has_tag`, `BlockId::has_tag`, `is_tagged_with`,
//! `CUpdateTags`, `CUpdateTagsPlay`, recipes, loot, worldgen, commands) sees the same resolved
//! tag sets atomically.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, RwLock};

use lodatium_util::version::JavaMinecraftVersion;

use crate::tag::{RegistryKey, get_latest_map, get_registry_key_tags};

/// A single resolved tag entry with deduplicated names and sorted numeric registry IDs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuntimeTagData {
    /// Entry names (unprefixed for `minecraft:` entries, `namespace:path` for non-minecraft).
    pub names: Vec<String>,
    /// Numeric registry IDs in insertion/resolution order (sent over the wire in `CUpdateTags`).
    pub ids: Vec<u16>,
    /// Sorted deduplicated copy of `ids` for O(log n) membership checks.
    sorted_ids: Vec<u16>,
}

impl RuntimeTagData {
    #[must_use]
    pub fn new(names: Vec<String>, ids: Vec<u16>) -> Self {
        let mut sorted_ids = ids.clone();
        sorted_ids.sort_unstable();
        sorted_ids.dedup();
        Self {
            names,
            ids,
            sorted_ids,
        }
    }

    #[inline]
    #[must_use]
    pub fn contains_id(&self, id: u16) -> bool {
        self.sorted_ids.binary_search(&id).is_ok()
    }

    #[must_use]
    pub fn contains_name(&self, name: &str) -> bool {
        let stripped = name.strip_prefix("minecraft:").unwrap_or(name);
        self.names.iter().any(|entry| {
            let entry_stripped = entry.strip_prefix("minecraft:").unwrap_or(entry);
            entry == name || entry_stripped == stripped
        })
    }
}

/// Complete resolved tag snapshot published atomically on datapack load / reload.
#[derive(Clone, Debug, Default)]
pub struct RuntimeTagSnapshot {
    /// Full resolved tags per `RegistryKey` (merged vanilla + datapacks).
    /// Only categories with active overrides or when `vanilla_disabled` is true need an entry;
    /// categories absent here fall back to static vanilla tags unless `vanilla_disabled` is true.
    pub by_key: HashMap<RegistryKey, HashMap<String, RuntimeTagData>>,
    /// Additional non-`RegistryKey` tag categories (e.g. `worldgen/structure_set`, custom registries).
    pub extra_categories: HashMap<String, HashMap<String, Vec<String>>>,
    /// True when the built-in `vanilla` pack is disabled (absent categories are empty, not vanilla).
    pub vanilla_disabled: bool,
}

impl RuntimeTagSnapshot {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.vanilla_disabled && self.by_key.is_empty() && self.extra_categories.is_empty()
    }

    fn lookup_in_key(&self, key: RegistryKey, tag: &str) -> Option<&RuntimeTagData> {
        let map = self.by_key.get(&key)?;
        lookup_normalized(map, tag)
    }

    #[must_use]
    pub fn contains_id(&self, key: RegistryKey, tag: &str, id: u16) -> bool {
        if tag.starts_with("__inline:")
            && let Some(found) = crate::registry_runtime::inline_tag_contains_id(key, tag, id)
        {
            return found;
        }
        if let Some(map) = self.by_key.get(&key) {
            return lookup_normalized(map, tag).is_some_and(|entry| entry.contains_id(id));
        }
        if self.vanilla_disabled {
            return false;
        }
        static_tag_ids(key, tag).is_some_and(|ids| ids.contains(&id))
    }

    #[must_use]
    pub fn is_id_in_tag(&self, key: RegistryKey, tag: &str, id: u16) -> Option<bool> {
        if let Some(map) = self.by_key.get(&key) {
            return lookup_normalized(map, tag).map(|entry| entry.contains_id(id));
        }
        if self.vanilla_disabled {
            return None;
        }
        static_tag_ids(key, tag).map(|ids| ids.contains(&id))
    }

    #[must_use]
    pub fn contains_name(&self, key: RegistryKey, tag: &str, name: &str) -> bool {
        if tag.starts_with("__inline:")
            && let Some(found) = crate::registry_runtime::inline_tag_contains_name(key, tag, name)
        {
            return found;
        }
        if let Some(map) = self.by_key.get(&key) {
            return lookup_normalized(map, tag).is_some_and(|entry| entry.contains_name(name));
        }
        if self.vanilla_disabled {
            return false;
        }
        let stripped = name.strip_prefix("minecraft:").unwrap_or(name);
        static_tag_names(key, tag)
            .is_some_and(|names| names.contains(&stripped) || names.contains(&name))
    }

    #[must_use]
    pub fn get_tag_values(&self, key: RegistryKey, tag: &str) -> Option<Vec<String>> {
        if let Some(map) = self.by_key.get(&key) {
            return lookup_normalized(map, tag).map(|entry| entry.names.clone());
        }
        if self.vanilla_disabled {
            return None;
        }
        static_tag_names(key, tag).map(|names| names.iter().map(|s| (*s).to_owned()).collect())
    }

    #[must_use]
    pub fn get_tag_ids(&self, key: RegistryKey, tag: &str) -> Option<Vec<u16>> {
        if let Some(map) = self.by_key.get(&key) {
            return lookup_normalized(map, tag).map(|entry| entry.ids.clone());
        }
        if self.vanilla_disabled {
            return None;
        }
        static_tag_ids(key, tag).map(<[u16]>::to_vec)
    }

    #[must_use]
    pub fn get_tag_values_by_category(&self, category: &str, tag: &str) -> Option<Vec<String>> {
        let cat = category.strip_prefix("minecraft:").unwrap_or(category);
        if let Some(key) = RegistryKey::from_string(cat) {
            return self.get_tag_values(key, tag);
        }
        let map = self.extra_categories.get(cat)?;
        lookup_normalized(map, tag).cloned()
    }

    #[must_use]
    pub fn get_all_tags_for_id(&self, key: RegistryKey, id: u16) -> Vec<String> {
        if let Some(map) = self.by_key.get(&key) {
            let mut result: Vec<String> = map
                .iter()
                .filter(|(_, entry)| entry.contains_id(id))
                .map(|(name, _)| name.clone())
                .collect();
            result.sort_unstable();
            return result;
        }
        if self.vanilla_disabled {
            return Vec::new();
        }
        let mut result: Vec<String> = get_latest_map(key)
            .entries()
            .filter(|(_, tag)| tag.1.contains(&id))
            .map(|(name, _)| (*name).to_owned())
            .collect();
        result.sort_unstable();
        result
    }

    #[must_use]
    pub fn network_tags_for_key(
        &self,
        version: JavaMinecraftVersion,
        key: RegistryKey,
    ) -> Vec<(String, Vec<u16>)> {
        if !key.is_valid_for_version(version) {
            return Vec::new();
        }
        if let Some(map) = self.by_key.get(&key) {
            let mut entries: Vec<(String, Vec<u16>)> = map
                .iter()
                .map(|(name, data)| (name.clone(), data.ids.clone()))
                .collect();
            entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            return entries;
        }
        if self.vanilla_disabled {
            return Vec::new();
        }
        get_registry_key_tags(version, key).map_or_else(Vec::new, |map| {
            map.entries()
                .map(|(name, tag)| ((*name).to_owned(), tag.1.to_vec()))
                .collect()
        })
    }

    #[must_use]
    pub fn has_network_tags(&self, version: JavaMinecraftVersion, key: RegistryKey) -> bool {
        if !key.is_valid_for_version(version) {
            return false;
        }
        if let Some(map) = self.by_key.get(&key) {
            return !map.is_empty();
        }
        if self.vanilla_disabled {
            return false;
        }
        get_registry_key_tags(version, key).is_some_and(|map| !map.is_empty())
    }

    /// Collects all tag names belonging to `key` (vanilla + custom).
    #[must_use]
    pub fn tag_names_for_key(&self, key: RegistryKey) -> HashSet<String> {
        if let Some(map) = self.by_key.get(&key) {
            return map.keys().cloned().collect();
        }
        if self.vanilla_disabled {
            return HashSet::new();
        }
        get_latest_map(key)
            .keys()
            .map(|k| (*k).to_owned())
            .collect()
    }
}

static HAS_OVERRIDES: AtomicBool = AtomicBool::new(false);
static ACTIVE_TAGS: LazyLock<RwLock<Option<Arc<RuntimeTagSnapshot>>>> =
    LazyLock::new(|| RwLock::new(None));

/// Fast-path check: true only when a datapack has published tag overrides or disabled vanilla.
#[inline]
#[must_use]
pub fn has_overrides() -> bool {
    HAS_OVERRIDES.load(Ordering::Acquire)
}

/// Atomically installs (or clears, when `None` or empty) the active runtime tag snapshot.
pub fn set_runtime_tags(snapshot: Option<Arc<RuntimeTagSnapshot>>) {
    let effective = snapshot.filter(|s| !s.is_empty());
    let has = effective.is_some();
    let mut guard = ACTIVE_TAGS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = effective;
    HAS_OVERRIDES.store(has, Ordering::Release);
}

/// Returns the currently installed runtime tag snapshot, if any.
#[must_use]
pub fn current_snapshot() -> Option<Arc<RuntimeTagSnapshot>> {
    if !has_overrides() {
        return None;
    }
    ACTIVE_TAGS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Checks whether `id` is in `tag` under `key`, respecting active runtime datapack tags.
#[must_use]
pub fn contains_id(key: RegistryKey, tag: &str, id: u16) -> bool {
    if let Some(snapshot) = current_snapshot() {
        return snapshot.contains_id(key, tag, id);
    }
    static_tag_ids(key, tag).is_some_and(|ids| ids.contains(&id))
}

/// Returns `Some(true/false)` if `tag` exists under `key`, or `None` if unknown.
#[must_use]
pub fn is_id_in_tag(key: RegistryKey, tag: &str, id: u16) -> Option<bool> {
    if let Some(snapshot) = current_snapshot() {
        return snapshot.is_id_in_tag(key, tag, id);
    }
    static_tag_ids(key, tag).map(|ids| ids.contains(&id))
}

/// Checks whether `name` is in `tag` under `key`, respecting active runtime datapack tags.
#[must_use]
pub fn contains_name(key: RegistryKey, tag: &str, name: &str) -> bool {
    if let Some(snapshot) = current_snapshot() {
        return snapshot.contains_name(key, tag, name);
    }
    let stripped = name.strip_prefix("minecraft:").unwrap_or(name);
    static_tag_names(key, tag)
        .is_some_and(|names| names.contains(&stripped) || names.contains(&name))
}

/// Returns the resolved entry names for `tag` in `key`, respecting runtime datapack tags.
#[must_use]
pub fn get_tag_values_resolved(key: RegistryKey, tag: &str) -> Option<Vec<String>> {
    if let Some(snapshot) = current_snapshot() {
        return snapshot.get_tag_values(key, tag);
    }
    static_tag_names(key, tag).map(|names| names.iter().map(|s| (*s).to_owned()).collect())
}

/// Returns the resolved numeric IDs for `tag` in `key`, respecting runtime datapack tags.
#[must_use]
pub fn get_tag_ids_resolved(key: RegistryKey, tag: &str) -> Option<Vec<u16>> {
    if let Some(snapshot) = current_snapshot() {
        return snapshot.get_tag_ids(key, tag);
    }
    static_tag_ids(key, tag).map(<[u16]>::to_vec)
}

/// Returns all tag IDs that contain `id` in `key`, respecting runtime datapack tags.
#[must_use]
pub fn get_all_tags_for_id(key: RegistryKey, id: u16) -> Vec<String> {
    if let Some(snapshot) = current_snapshot() {
        return snapshot.get_all_tags_for_id(key, id);
    }
    let mut result: Vec<String> = get_latest_map(key)
        .entries()
        .filter(|(_, tag)| tag.1.contains(&id))
        .map(|(name, _)| (*name).to_owned())
        .collect();
    result.sort_unstable();
    result
}

/// Returns the `(tag_name, numeric_ids)` pairs to serialize in `CUpdateTags` / `CUpdateTagsPlay`.
#[must_use]
pub fn get_network_tags(
    version: JavaMinecraftVersion,
    key: RegistryKey,
) -> Vec<(String, Vec<u16>)> {
    if let Some(snapshot) = current_snapshot() {
        return snapshot.network_tags_for_key(version, key);
    }
    get_registry_key_tags(version, key).map_or_else(Vec::new, |map| {
        map.entries()
            .map(|(name, tag)| ((*name).to_owned(), tag.1.to_vec()))
            .collect()
    })
}

/// Returns whether `key` has any tags to send in `CUpdateTags` / `CUpdateTagsPlay`.
#[must_use]
pub fn has_network_tags(version: JavaMinecraftVersion, key: RegistryKey) -> bool {
    if let Some(snapshot) = current_snapshot() {
        return snapshot.has_network_tags(version, key);
    }
    get_registry_key_tags(version, key).is_some_and(|map| !map.is_empty())
}

fn lookup_normalized<'a, V>(map: &'a HashMap<String, V>, tag: &str) -> Option<&'a V> {
    let tag = tag.strip_prefix('#').unwrap_or(tag);
    if let Some(found) = map.get(tag) {
        return Some(found);
    }
    if !tag.contains(':') {
        let mut full = String::with_capacity(10 + tag.len());
        full.push_str("minecraft:");
        full.push_str(tag);
        map.get(&full)
    } else if let Some(stripped) = tag.strip_prefix("minecraft:") {
        map.get(stripped)
    } else {
        None
    }
}

fn static_tag_ids(key: RegistryKey, tag: &str) -> Option<&'static [u16]> {
    let tag = tag.strip_prefix('#').unwrap_or(tag);
    let map = get_latest_map(key);
    map.get(tag)
        .or_else(|| {
            if !tag.contains(':') {
                let mut full = String::with_capacity(10 + tag.len());
                full.push_str("minecraft:");
                full.push_str(tag);
                map.get(full.as_str())
            } else if let Some(stripped) = tag.strip_prefix("minecraft:") {
                map.get(stripped)
            } else {
                None
            }
        })
        .map(|t| t.1)
}

fn static_tag_names(key: RegistryKey, tag: &str) -> Option<&'static [&'static str]> {
    let tag = tag.strip_prefix('#').unwrap_or(tag);
    let map = get_latest_map(key);
    map.get(tag)
        .or_else(|| {
            if !tag.contains(':') {
                let mut full = String::with_capacity(10 + tag.len());
                full.push_str("minecraft:");
                full.push_str(tag);
                map.get(full.as_str())
            } else if let Some(stripped) = tag.strip_prefix("minecraft:") {
                map.get(stripped)
            } else {
                None
            }
        })
        .map(|t| t.0)
}
