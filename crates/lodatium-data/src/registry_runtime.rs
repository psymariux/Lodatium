//! Runtime overlay for data-driven registries consumed by gameplay and codecs.
//!
//! Vanilla worlds pay a single relaxed atomic load with zero locks. When a datapack
//! adds or overrides entries in `jukebox_song`, `instrument`, `painting_variant`,
//! `trim_material`, `trim_pattern`, `banner_pattern`, or `enchantment`,
//! `DatapackManager` publishes an immutable [`RuntimeRegistrySnapshot`] here so
//! item codecs, commands, and gameplay handlers resolve custom entries using the
//! exact raw numeric IDs synced to clients.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, RwLock};

#[cfg(feature = "enchantment")]
use crate::enchantment::Enchantment;
#[cfg(feature = "tag")]
use crate::tag::{RegistryKey, Tag};

static HAS_RUNTIME_REGISTRIES: AtomicBool = AtomicBool::new(false);
static RUNTIME_REGISTRIES: LazyLock<RwLock<Option<Arc<RuntimeRegistrySnapshot>>>> =
    LazyLock::new(|| RwLock::new(None));

static INTERN_STRS: LazyLock<Mutex<HashMap<String, &'static str>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
#[cfg(feature = "tag")]
static INTERN_TAGS: LazyLock<
    Mutex<HashMap<(Vec<&'static str>, Vec<u16>, &'static str), &'static Tag>>,
> = LazyLock::new(|| Mutex::new(HashMap::new()));
#[cfg(feature = "enchantment")]
static INTERN_ENCHANTMENTS: LazyLock<Mutex<HashMap<String, &'static Enchantment>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Interns a string into a deduplicated `&'static str`.
#[must_use]
pub fn intern_str(value: &str) -> &'static str {
    let mut pool = INTERN_STRS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&existing) = pool.get(value) {
        return existing;
    }
    let leaked: &'static str = Box::leak(value.to_owned().into_boxed_str());
    pool.insert(value.to_owned(), leaked);
    leaked
}

/// Interns a [`Tag`] definition into a deduplicated `&'static Tag`.
#[cfg(feature = "tag")]
#[must_use]
pub fn intern_tag(names: Vec<String>, ids: Vec<u16>, tag_key: &str) -> &'static Tag {
    let interned_names: Vec<&'static str> = names.iter().map(|n| intern_str(n)).collect();
    let interned_key = intern_str(tag_key);
    let cache_key = (interned_names.clone(), ids.clone(), interned_key);
    let mut pool = INTERN_TAGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&existing) = pool.get(&cache_key) {
        return existing;
    }
    let names_slice: &'static [&'static str] = Box::leak(interned_names.into_boxed_slice());
    let ids_slice: &'static [u16] = Box::leak(ids.into_boxed_slice());
    let tag: &'static Tag = Box::leak(Box::new(Tag(names_slice, ids_slice, interned_key)));
    pool.insert(cache_key, tag);
    tag
}

/// Interns an [`Enchantment`] into a deduplicated `&'static Enchantment`, keyed by `fingerprint`.
#[cfg(feature = "enchantment")]
#[must_use]
pub fn intern_enchantment(fingerprint: String, enchantment: Enchantment) -> &'static Enchantment {
    let mut pool = INTERN_ENCHANTMENTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&existing) = pool.get(&fingerprint) {
        return existing;
    }
    let leaked: &'static Enchantment = Box::leak(Box::new(enchantment));
    pool.insert(fingerprint, leaked);
    leaked
}

/// Normalizes a registry identifier to `namespace:path`.
#[must_use]
pub fn normalize_id(id: &str) -> String {
    if id.contains(':') {
        id.to_owned()
    } else {
        format!("minecraft:{id}")
    }
}

/// A runtime `minecraft:jukebox_song` entry.
#[derive(Clone, Debug)]
pub struct RuntimeJukeboxSong {
    pub id: u32,
    pub registry_key: &'static str,
    pub sound_event: String,
    pub length_in_seconds: f32,
    pub comparator_output: u8,
}

impl RuntimeJukeboxSong {
    #[must_use]
    pub fn length_in_ticks(&self) -> u64 {
        (self.length_in_seconds * 20.0).ceil().max(0.0) as u64
    }
}

/// A runtime `minecraft:instrument` entry.
#[derive(Clone, Debug)]
pub struct RuntimeInstrument {
    pub id: u32,
    pub registry_key: &'static str,
    pub sound_event: String,
    pub use_duration: f32,
    pub range: f32,
}

impl RuntimeInstrument {
    #[must_use]
    pub fn use_duration_ticks(&self) -> u32 {
        (self.use_duration * 20.0).ceil().max(0.0) as u32
    }
}

/// A runtime `minecraft:painting_variant` entry.
#[derive(Clone, Debug)]
pub struct RuntimePaintingVariant {
    pub id: u32,
    pub registry_key: &'static str,
    pub asset_id: String,
    pub width: u32,
    pub height: u32,
}

/// A runtime `minecraft:trim_material` entry.
#[derive(Clone, Debug)]
pub struct RuntimeTrimMaterial {
    pub id: u32,
    pub registry_key: &'static str,
}

/// A runtime `minecraft:trim_pattern` entry.
#[derive(Clone, Debug)]
pub struct RuntimeTrimPattern {
    pub id: u32,
    pub registry_key: &'static str,
}

/// A runtime `minecraft:banner_pattern` entry.
#[derive(Clone, Debug)]
pub struct RuntimeBannerPattern {
    pub id: u32,
    pub registry_key: &'static str,
    pub asset_id: String,
    pub translation_key: String,
}

/// A runtime `minecraft:enchantment` entry.
#[cfg(feature = "enchantment")]
#[derive(Clone, Copy)]
pub struct RuntimeEnchantment {
    pub id: u8,
    pub registry_key: &'static str,
    pub enchantment: &'static Enchantment,
}

#[cfg(feature = "enchantment")]
impl std::fmt::Debug for RuntimeEnchantment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuntimeEnchantment")
            .field("id", &self.id)
            .field("registry_key", &self.registry_key)
            .finish()
    }
}

/// Immutable snapshot of runtime dynamic registry entries published on load/reload.
#[derive(Clone, Debug, Default)]
pub struct RuntimeRegistrySnapshot {
    pub jukebox_songs_by_name: HashMap<String, RuntimeJukeboxSong>,
    pub jukebox_songs_by_id: HashMap<u32, RuntimeJukeboxSong>,
    pub instruments_by_name: HashMap<String, RuntimeInstrument>,
    pub instruments_by_id: HashMap<u32, RuntimeInstrument>,
    pub painting_variants_by_name: HashMap<String, RuntimePaintingVariant>,
    pub painting_variants_by_id: HashMap<u32, RuntimePaintingVariant>,
    pub painting_variants_ordered: Vec<RuntimePaintingVariant>,
    pub trim_materials_by_name: HashMap<String, RuntimeTrimMaterial>,
    pub trim_materials_by_id: HashMap<u32, RuntimeTrimMaterial>,
    pub trim_patterns_by_name: HashMap<String, RuntimeTrimPattern>,
    pub trim_patterns_by_id: HashMap<u32, RuntimeTrimPattern>,
    pub banner_patterns_by_name: HashMap<String, RuntimeBannerPattern>,
    pub banner_patterns_by_id: HashMap<u32, RuntimeBannerPattern>,
    #[cfg(feature = "enchantment")]
    pub enchantments_by_name: HashMap<String, RuntimeEnchantment>,
    #[cfg(feature = "enchantment")]
    pub enchantments_by_id: HashMap<u8, RuntimeEnchantment>,
    #[cfg(feature = "tag")]
    pub inline_tags: HashMap<(RegistryKey, String), (Vec<String>, Vec<u16>)>,
}

impl RuntimeRegistrySnapshot {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        let base_empty = self.jukebox_songs_by_id.is_empty()
            && self.instruments_by_id.is_empty()
            && self.painting_variants_by_id.is_empty()
            && self.trim_materials_by_id.is_empty()
            && self.trim_patterns_by_id.is_empty()
            && self.banner_patterns_by_id.is_empty();
        #[cfg(feature = "enchantment")]
        let base_empty = base_empty && self.enchantments_by_id.is_empty();
        #[cfg(feature = "tag")]
        let base_empty = base_empty && self.inline_tags.is_empty();
        base_empty
    }
}

/// Fast-path check for whether any runtime registry overlay is currently active.
#[inline]
#[must_use]
pub fn is_active() -> bool {
    HAS_RUNTIME_REGISTRIES.load(Ordering::Acquire)
}

/// Publishes a new runtime registry snapshot (or clears it when empty).
pub fn publish(snapshot: RuntimeRegistrySnapshot) {
    if snapshot.is_empty() {
        clear();
        return;
    }
    *RUNTIME_REGISTRIES
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(snapshot));
    HAS_RUNTIME_REGISTRIES.store(true, Ordering::Release);
}

/// Clears the active runtime registry overlay, restoring the zero-lock fast path.
pub fn clear() {
    HAS_RUNTIME_REGISTRIES.store(false, Ordering::Release);
    *RUNTIME_REGISTRIES
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

fn current() -> Option<Arc<RuntimeRegistrySnapshot>> {
    if !is_active() {
        return None;
    }
    RUNTIME_REGISTRIES
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Looks up a runtime `jukebox_song` by bare or namespaced ID.
#[must_use]
pub fn jukebox_song_by_name(name: &str) -> Option<RuntimeJukeboxSong> {
    let snap = current()?;
    let norm = normalize_id(name);
    snap.jukebox_songs_by_name.get(&norm).cloned()
}

/// Looks up a runtime `jukebox_song` by raw registry ID.
#[must_use]
pub fn jukebox_song_by_id(id: u32) -> Option<RuntimeJukeboxSong> {
    let snap = current()?;
    snap.jukebox_songs_by_id.get(&id).cloned()
}

/// Looks up a runtime `instrument` by bare or namespaced ID.
#[must_use]
pub fn instrument_by_name(name: &str) -> Option<RuntimeInstrument> {
    let snap = current()?;
    let norm = normalize_id(name);
    snap.instruments_by_name.get(&norm).cloned()
}

/// Looks up a runtime `instrument` by raw registry ID.
#[must_use]
pub fn instrument_by_id(id: u32) -> Option<RuntimeInstrument> {
    let snap = current()?;
    snap.instruments_by_id.get(&id).cloned()
}

/// Looks up a runtime `painting_variant` by bare or namespaced ID.
#[must_use]
pub fn painting_variant_by_name(name: &str) -> Option<RuntimePaintingVariant> {
    let snap = current()?;
    let norm = normalize_id(name);
    snap.painting_variants_by_name.get(&norm).cloned()
}

/// Looks up a runtime `painting_variant` by raw registry ID.
#[must_use]
pub fn painting_variant_by_id(id: u32) -> Option<RuntimePaintingVariant> {
    let snap = current()?;
    snap.painting_variants_by_id.get(&id).cloned()
}

/// Returns all runtime `painting_variant` entries in registry ID order.
#[must_use]
pub fn all_painting_variants() -> Vec<RuntimePaintingVariant> {
    current().map_or_else(Vec::new, |snap| snap.painting_variants_ordered.clone())
}

/// Looks up a runtime `trim_material` by bare or namespaced ID.
#[must_use]
pub fn trim_material_by_name(name: &str) -> Option<RuntimeTrimMaterial> {
    let snap = current()?;
    let norm = normalize_id(name);
    snap.trim_materials_by_name.get(&norm).cloned()
}

/// Looks up a runtime `trim_material` by raw registry ID.
#[must_use]
pub fn trim_material_by_id(id: u32) -> Option<RuntimeTrimMaterial> {
    let snap = current()?;
    snap.trim_materials_by_id.get(&id).cloned()
}

/// Looks up a runtime `trim_pattern` by bare or namespaced ID.
#[must_use]
pub fn trim_pattern_by_name(name: &str) -> Option<RuntimeTrimPattern> {
    let snap = current()?;
    let norm = normalize_id(name);
    snap.trim_patterns_by_name.get(&norm).cloned()
}

/// Looks up a runtime `trim_pattern` by raw registry ID.
#[must_use]
pub fn trim_pattern_by_id(id: u32) -> Option<RuntimeTrimPattern> {
    let snap = current()?;
    snap.trim_patterns_by_id.get(&id).cloned()
}

/// Looks up a runtime `banner_pattern` by bare or namespaced ID.
#[must_use]
pub fn banner_pattern_by_name(name: &str) -> Option<RuntimeBannerPattern> {
    let snap = current()?;
    let norm = normalize_id(name);
    snap.banner_patterns_by_name.get(&norm).cloned()
}

/// Looks up a runtime `banner_pattern` by raw registry ID.
#[must_use]
pub fn banner_pattern_by_id(id: u32) -> Option<RuntimeBannerPattern> {
    let snap = current()?;
    snap.banner_patterns_by_id.get(&id).cloned()
}

/// Looks up a runtime `enchantment` by bare or namespaced ID.
#[cfg(feature = "enchantment")]
#[must_use]
pub fn enchantment_by_name(name: &str) -> Option<&'static Enchantment> {
    let snap = current()?;
    let norm = normalize_id(name);
    snap.enchantments_by_name
        .get(&norm)
        .map(|entry| entry.enchantment)
}

/// Looks up a runtime `enchantment` by raw registry ID.
#[cfg(feature = "enchantment")]
#[must_use]
pub fn enchantment_by_id(id: u8) -> Option<&'static Enchantment> {
    let snap = current()?;
    snap.enchantments_by_id
        .get(&id)
        .map(|entry| entry.enchantment)
}

/// Checks whether a synthetic inline tag contains numeric `id`.
#[cfg(feature = "tag")]
#[must_use]
pub fn inline_tag_contains_id(key: RegistryKey, tag: &str, id: u16) -> Option<bool> {
    let snap = current()?;
    let (_, ids) = snap.inline_tags.get(&(key, tag.to_owned()))?;
    Some(ids.contains(&id))
}

/// Checks whether a synthetic inline tag contains entry `name`.
#[cfg(feature = "tag")]
#[must_use]
pub fn inline_tag_contains_name(key: RegistryKey, tag: &str, name: &str) -> Option<bool> {
    let snap = current()?;
    let (names, _) = snap.inline_tags.get(&(key, tag.to_owned()))?;
    let norm = normalize_id(name);
    let stripped = name.strip_prefix("minecraft:").unwrap_or(name);
    Some(
        names
            .iter()
            .any(|entry| entry == name || entry == &norm || entry == stripped),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_lookup_and_clear_round_trip() {
        let mut snap = RuntimeRegistrySnapshot::default();
        let song = RuntimeJukeboxSong {
            id: 42,
            registry_key: intern_str("custom:anthem"),
            sound_event: "custom:music.anthem".to_owned(),
            length_in_seconds: 12.5,
            comparator_output: 9,
        };
        snap.jukebox_songs_by_name
            .insert("custom:anthem".to_owned(), song.clone());
        snap.jukebox_songs_by_id.insert(42, song);

        let inst = RuntimeInstrument {
            id: 9,
            registry_key: intern_str("custom:war_horn"),
            sound_event: "custom:horn.war".to_owned(),
            use_duration: 3.5,
            range: 64.0,
        };
        snap.instruments_by_name
            .insert("custom:war_horn".to_owned(), inst.clone());
        snap.instruments_by_id.insert(9, inst);

        publish(snap);
        assert!(is_active());
        assert_eq!(
            jukebox_song_by_name("custom:anthem").map(|s| s.length_in_ticks()),
            Some(250)
        );
        assert_eq!(jukebox_song_by_id(42).map(|s| s.comparator_output), Some(9));
        assert_eq!(
            instrument_by_name("custom:war_horn").map(|i| i.use_duration_ticks()),
            Some(70)
        );
        assert_eq!(instrument_by_id(9).map(|i| i.range), Some(64.0));

        clear();
        assert!(!is_active());
        assert!(jukebox_song_by_id(42).is_none());
        assert!(instrument_by_id(9).is_none());
    }
}
