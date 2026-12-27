//! Decodes datapack `worldgen/feature` and `placed_feature` JSON into the types the built-in
//! features use, so both run the same placement code.
//!
//! A snapshot entry is decoded once, on first use. Nothing here runs without a datapack.

mod feature;
mod placement;
mod provider;
#[cfg(test)]
mod tests;
mod tree;
mod value;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use arc_swap::ArcSwapOption;
use dashmap::{DashMap, DashSet};
use lodatium_data::chunk::Biome;
use lodatium_data::configured_feature::ConfiguredFeature as ConfiguredFeatureKey;
use lodatium_data::placed_feature::PlacedFeature as PlacedFeatureKey;
use lodatium_util::math::int_provider::{IntProvider, NormalIntProvider, UniformIntProvider};
use lodatium_util::math::position::BlockPos;
use serde_json::Value;
use tracing::warn;

use value::Decoded;

use crate::generation::datapack_router::biome_table;
use crate::generation::datapack_worldgen::{
    DatapackWorldgenSnapshot, datapack_worldgen, has_datapack_worldgen,
};
use crate::generation::feature::configured_features::ConfiguredFeature;
use crate::generation::feature::placed_features::{PLACED_FEATURES, PlacedFeature};
use crate::generation::proto_chunk::GenerationCache;
use crate::generation::surface::BiomeTable;

/// Bounds what one feature may expand to, since every reference is decoded in place.
const MAX_NODES: u32 = 4096;
/// Bounds how deep it may go, so that decoding fits a worker thread's stack.
const MAX_DEPTH: u32 = 32;
/// Stops features that call themselves through built-in ones, which decoding cannot see.
const MAX_NESTING: u32 = 16;

struct Decoder<'a> {
    snapshot: &'a DatapackWorldgenSnapshot,
    stack: Vec<String>,
    nodes: u32,
    depth: u32,
}

impl<'a> Decoder<'a> {
    const fn new(snapshot: &'a DatapackWorldgenSnapshot) -> Self {
        Self {
            snapshot,
            stack: Vec::new(),
            nodes: 0,
            depth: 0,
        }
    }

    /// Decodes one more feature or state provider of the tree.
    fn node<T>(&mut self, decode: impl FnOnce(&mut Self) -> Decoded<T>) -> Decoded<T> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err("feature tree is too large".to_owned());
        }
        if self.depth >= MAX_DEPTH {
            return Err("feature tree is too deep".to_owned());
        }
        self.depth += 1;
        let result = decode(self);
        self.depth -= 1;
        result
    }

    /// Follows a reference, refusing one that leads back to itself.
    fn nested<T>(
        &mut self,
        key: String,
        decode: impl FnOnce(&mut Self) -> Decoded<T>,
    ) -> Decoded<T> {
        if self.stack.contains(&key) {
            return Err(format!("reference cycle through {key}"));
        }
        self.stack.push(key);
        let result = decode(self);
        self.stack.pop();
        result
    }
}

/// Decodes the `placed_feature` registered as `id`.
///
/// # Errors
/// Says which field, reference or type could not be decoded.
pub fn decode_placed_feature(
    snapshot: &DatapackWorldgenSnapshot,
    id: &str,
    json: &Value,
) -> Result<PlacedFeature, String> {
    Decoder::new(snapshot).nested(format!("placed_feature {id}"), |d| d.placed(json, Some(id)))
}

/// Decodes the configured feature registered as `id`.
///
/// # Errors
/// Says which field, reference or type could not be decoded.
pub fn decode_configured_feature(
    snapshot: &DatapackWorldgenSnapshot,
    id: &str,
    json: &Value,
) -> Result<ConfiguredFeature, String> {
    Decoder::new(snapshot).nested(format!("feature {id}"), |d| d.configured(json))
}

fn unknown_type(name: &str) -> String {
    format!("Unsupported custom configured_feature type '{name}'")
}

fn warn_once(key: &str) -> bool {
    static WARNED: LazyLock<DashSet<String>> = LazyLock::new(DashSet::new);
    WARNED.insert(key.to_owned())
}

const fn uniform(min_inclusive: i32, max_inclusive: i32) -> IntProvider {
    IntProvider::Object(NormalIntProvider::Uniform(UniformIntProvider {
        min_inclusive,
        max_inclusive,
    }))
}

fn report<T>(id: &str, result: Result<T, String>) -> Option<Arc<T>> {
    match result {
        Ok(decoded) => Some(Arc::new(decoded)),
        Err(reason) => {
            if warn_once(&format!("{id}: {reason}")) {
                warn!("Custom feature {id} skipped: {reason}");
            }
            None
        }
    }
}

/// The features a datapack biome generates.
#[derive(Default)]
struct BiomeFeatures {
    ids: HashSet<String>,
    builtin: HashSet<PlacedFeatureKey>,
}

/// What the active snapshot changes about features.
pub struct ActiveFeatures {
    snapshot: Arc<DatapackWorldgenSnapshot>,
    /// The ids of the built-in placed features the pack redefines, by the address of the entry.
    overridden_placed: HashMap<usize, String>,
    overridden_configured: HashSet<ConfiguredFeatureKey>,
    biomes: HashMap<u8, BiomeFeatures>,
    /// Vanilla's biomes with the pack's climate over them.
    climate: &'static BiomeTable,
    placed: DashMap<String, Option<Arc<PlacedFeature>>>,
    configured: DashMap<ConfiguredFeatureKey, Option<Arc<ConfiguredFeature>>>,
}

impl ActiveFeatures {
    fn new(snapshot: Arc<DatapackWorldgenSnapshot>) -> Self {
        let biomes = snapshot
            .biomes
            .iter()
            .map(|(&id, biome)| {
                let mut features = BiomeFeatures::default();
                for feature in biome.features.iter().flatten() {
                    features
                        .builtin
                        .extend(PlacedFeatureKey::from_name(feature));
                    features.ids.insert(feature.clone());
                }
                (id, features)
            })
            .collect();
        Self {
            overridden_placed: snapshot
                .placed_features
                .keys()
                .filter_map(|id| {
                    let builtin = PLACED_FEATURES.get(&PlacedFeatureKey::from_name(id)?)?;
                    Some((std::ptr::from_ref(builtin).addr(), id.clone()))
                })
                .collect(),
            overridden_configured: snapshot
                .configured_features
                .keys()
                .filter_map(|id| ConfiguredFeatureKey::from_name(id))
                .collect(),
            biomes,
            climate: biome_table(&snapshot),
            placed: DashMap::new(),
            configured: DashMap::new(),
            snapshot,
        }
    }

    /// The pack's `placed_feature` called `id`, or `None` when it cannot be decoded.
    pub fn placed(&self, id: &str) -> Option<Arc<PlacedFeature>> {
        if let Some(hit) = self.placed.get(id) {
            return hit.clone();
        }
        let decoded = self
            .snapshot
            .placed_features
            .get(id)
            .and_then(|json| report(id, decode_placed_feature(&self.snapshot, id, json)));
        self.placed.entry(id.to_owned()).or_insert(decoded).clone()
    }

    fn configured(&self, key: ConfiguredFeatureKey) -> Option<Arc<ConfiguredFeature>> {
        if let Some(hit) = self.configured.get(&key) {
            return hit.clone();
        }
        let id = format!("minecraft:{}", key.to_name());
        let decoded = self
            .snapshot
            .configured_features
            .get(&id)
            .and_then(|json| report(&id, decode_configured_feature(&self.snapshot, &id, json)));
        self.configured.entry(key).or_insert(decoded).clone()
    }
}

/// The cache for the current snapshot.
pub fn active() -> Arc<ActiveFeatures> {
    static ACTIVE: LazyLock<ArcSwapOption<ActiveFeatures>> = LazyLock::new(ArcSwapOption::empty);
    let snapshot = datapack_worldgen();
    if let Some(active) = ACTIVE.load_full()
        && Arc::ptr_eq(&active.snapshot, &snapshot)
    {
        return active;
    }
    let active = Arc::new(ActiveFeatures::new(snapshot));
    ACTIVE.store(Some(active.clone()));
    active
}

/// Runs `place` unless placed features are already nested too deeply on this thread.
pub fn guard_nesting(place: impl FnOnce() -> bool) -> bool {
    thread_local! {
        static NESTING: Cell<u32> = const { Cell::new(0) };
    }
    let depth = NESTING.get();
    if depth >= MAX_NESTING {
        return false;
    }
    NESTING.set(depth + 1);
    let placed = place();
    NESTING.set(depth);
    placed
}

/// What the pack does with a built-in feature.
pub enum Override<T> {
    Unchanged,
    /// The pack redefines it with something that cannot be decoded, so it places nothing.
    Skipped,
    Replaced(Arc<T>),
}

impl<T> Override<T> {
    fn from_decoded(decoded: Option<Arc<T>>) -> Self {
        decoded.map_or(Self::Skipped, Self::Replaced)
    }

    /// The feature to place, given the built-in one.
    pub fn apply<'a>(&'a self, builtin: Option<&'a T>) -> Option<&'a T> {
        match self {
            Self::Unchanged => builtin,
            Self::Skipped => None,
            Self::Replaced(feature) => Some(feature),
        }
    }
}

/// How the pack redefines `placed`, when that is a built-in entry.
pub fn placed_override(placed: &PlacedFeature) -> Override<PlacedFeature> {
    let active = active();
    active
        .overridden_placed
        .get(&std::ptr::from_ref(placed).addr())
        .map_or(Override::Unchanged, |id| {
            Override::from_decoded(active.placed(id))
        })
}

/// [`placed_override`] for a built-in configured feature referenced by key.
pub fn configured_override(key: ConfiguredFeatureKey) -> Override<ConfiguredFeature> {
    let active = active();
    if active.overridden_configured.contains(&key) {
        Override::from_decoded(active.configured(key))
    } else {
        Override::Unchanged
    }
}

fn biome_at<T: GenerationCache>(chunk: &T, pos: BlockPos) -> u8 {
    chunk.get_biome_id_for_terrain_gen(pos.0.x, pos.0.y, pos.0.z)
}

/// The biome whose climate applies at `pos`, which may be one a datapack defines.
pub fn climate_biome<T: GenerationCache>(chunk: &T, pos: BlockPos) -> &'static Biome {
    if !has_datapack_worldgen() {
        return chunk.get_biome_for_terrain_gen(pos.0.x, pos.0.y, pos.0.z);
    }
    active().climate[usize::from(biome_at(chunk, pos))]
}

fn static_biome_lists(biome: u8, key: PlacedFeatureKey) -> bool {
    Biome::from_id(biome).is_some_and(|b| b.features.iter().any(|step| step.contains(&key)))
}

/// The `biome` filter of a built-in placed feature, against the biomes as the pack defines them.
pub fn biome_lists_builtin<T: GenerationCache>(
    chunk: &T,
    pos: BlockPos,
    key: PlacedFeatureKey,
) -> bool {
    let biome = biome_at(chunk, pos);
    active().biomes.get(&biome).map_or_else(
        || static_biome_lists(biome, key),
        |features| features.builtin.contains(&key),
    )
}

/// The `biome` filter of a placed feature the pack defines.
pub fn biome_lists<T: GenerationCache>(chunk: &T, pos: BlockPos, id: &str) -> bool {
    let biome = biome_at(chunk, pos);
    active().biomes.get(&biome).map_or_else(
        || PlacedFeatureKey::from_name(id).is_some_and(|key| static_biome_lists(biome, key)),
        |features| features.ids.contains(id),
    )
}
