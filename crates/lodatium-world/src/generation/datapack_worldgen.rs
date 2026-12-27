//! Runtime datapack worldgen registry (`datapack_router` compiles the terrain in it):
//! - Custom biome metadata (`features`, `carvers`, `temperature`, `downfall`)
//! - Custom `worldgen/noise` parameters
//! - Custom `worldgen/noise_settings` (sea level, height, blocks, noise router, surface rules)
//! - Custom `worldgen/multi_noise_biome_source_parameter_list`
//! - Custom `worldgen/configured_feature` & `worldgen/placed_feature` runner
//! - Custom `worldgen/structure` & `worldgen/structure_set` metadata
//!
//! When no datapack overrides worldgen (`HAS_DATAPACK_WORLDGEN == false`), every hot-path check
//! short-circuits via a single relaxed atomic load so vanilla worldgen keeps bit-for-bit parity.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError};

use arc_swap::ArcSwap;
use lodatium_data::biome::{Biome, SpawnCosts};
use lodatium_data::block_properties::Property;
use lodatium_data::dimension::Dimension;
use lodatium_data::placed_feature::PlacedFeature;
use lodatium_data::{Block, BlockState};
use lodatium_util::math::position::BlockPos;
use lodatium_util::noise::perlin::{Normalization, parity_amplitudes};
use lodatium_util::random::{RandomGenerator, RandomImpl, get_decorator_seed};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

use crate::biome::datapack::{DynamicMultiNoiseBiomeSupplier, resolve_biome_selector_ids};
use crate::chunk_system::StagedChunkEnum;
use crate::chunk_system::generation_cache::Cache;
use crate::generation::datapack_features;
use crate::generation::datapack_router::{PackBiomes, biome_table, pack_spawn_costs};
use crate::generation::feature::placed_features::PLACED_FEATURES;
use crate::generation::feature_order::select_features;
use crate::generation::generator::{CustomChunkGenerator, StructureQueryFailed, VanillaGenerator};
use crate::generation::positions::chunk_pos::{start_block_x, start_block_z};
use crate::generation::proto_chunk::{GenerationCache, ProtoChunk};
use crate::generation::structure::height_sampler::NoiseHeightSampler;
use crate::generation::structure::structures::HeightSampler;
use crate::world::WorldPortalExt;
use lodatium_util::random::worldgen_random::WorldgenRandom;

static HAS_DATAPACK_WORLDGEN: AtomicBool = AtomicBool::new(false);

static DATAPACK_WORLDGEN: LazyLock<ArcSwap<DatapackWorldgenSnapshot>> =
    LazyLock::new(|| ArcSwap::from_pointee(DatapackWorldgenSnapshot::default()));

/// Fast-path check: `true` iff any datapack worldgen data is currently active.
#[inline]
#[must_use]
pub fn has_datapack_worldgen() -> bool {
    HAS_DATAPACK_WORLDGEN.load(Ordering::Relaxed)
}

/// Replaces the active runtime datapack worldgen snapshot atomically.
pub fn set_datapack_worldgen(snapshot: DatapackWorldgenSnapshot) {
    let active = !snapshot.is_empty();
    DATAPACK_WORLDGEN.store(Arc::new(snapshot));
    HAS_DATAPACK_WORLDGEN.store(active, Ordering::Release);
}

/// Returns the currently committed datapack worldgen snapshot.
#[must_use]
pub fn datapack_worldgen() -> Arc<DatapackWorldgenSnapshot> {
    DATAPACK_WORLDGEN.load_full()
}

/// The biome with raw `id` as datapacks define it.
#[must_use]
pub fn biome_by_id(id: u8) -> Option<&'static Biome> {
    if has_datapack_worldgen() {
        return Some(biome_table(&DATAPACK_WORLDGEN.load())[usize::from(id)]);
    }
    Biome::from_id(id)
}

/// What spawning an entity type costs in a biome, as datapacks define it.
#[must_use]
pub fn natural_spawn_cost(
    biome: &'static Biome,
    entity: &'static str,
) -> Option<&'static SpawnCosts> {
    if has_datapack_worldgen() {
        let snapshot = DATAPACK_WORLDGEN.load();
        if snapshot.biomes.contains_key(&biome.id) {
            return pack_spawn_costs(&snapshot, biome.id, entity);
        }
    }
    biome.spawn_costs.get(entity)
}

/// Parsed runtime metadata for a custom or overridden `worldgen/biome`.
#[derive(Clone, Debug)]
pub struct DatapackBiomeDef {
    pub raw_id: u8,
    pub registry_id: String,
    pub temperature: f32,
    pub downfall: f32,
    pub has_precipitation: bool,
    /// `temperature_modifier` is `frozen`.
    pub frozen_temperature: bool,
    /// Generation steps (`0..=10`), each listing `placed_feature` resource IDs.
    pub features: Vec<Vec<String>>,
    /// Ids and tags, or the JSON text of an inline carver.
    pub carvers: Vec<String>,
}

/// Parsed `worldgen/noise/*.json`.
#[derive(Clone, Debug)]
pub struct DatapackNoiseParams {
    pub first_octave: i32,
    pub amplitudes: Vec<f64>,
}

/// Parsed `worldgen/noise_settings/*.json` (or inline noise generator settings).
#[derive(Clone, Debug)]
pub struct DatapackNoiseSettings {
    pub id: String,
    pub sea_level: i32,
    pub min_y: i32,
    pub height: i32,
    pub size_horizontal: i32,
    pub size_vertical: i32,
    pub default_block: &'static BlockState,
    pub default_fluid: &'static BlockState,
    pub aquifers_enabled: bool,
    pub ore_veins_enabled: bool,
    pub disable_mob_generation: bool,
    pub legacy_random_source: bool,
    pub noise_router: Option<Value>,
    pub surface_rule: Option<Value>,
    /// The aquifer functions of 26.4 settings.
    pub aquifers: Option<Value>,
    pub spawn_target: Option<Value>,
    /// Written for a version before 26.4, which replaced `surface_rule` with `material_rule`.
    pub old_schema: bool,
}

/// Complete snapshot of all datapack worldgen definitions active on the server.
#[derive(Clone, Debug, Default)]
pub struct DatapackWorldgenSnapshot {
    pub biomes: HashMap<u8, DatapackBiomeDef>,
    /// The `attributes` of each biome in `biomes`.
    pub biome_attributes: HashMap<u8, Value>,
    /// Compiled from the two maps above when first asked for.
    pub pack_biomes: OnceLock<&'static PackBiomes>,
    pub carvers: HashMap<String, Value>,
    pub multi_noise_presets: HashMap<String, Arc<DynamicMultiNoiseBiomeSupplier>>,
    pub noises: HashMap<String, DatapackNoiseParams>,
    pub density_functions: HashMap<String, Value>,
    pub noise_settings: HashMap<String, DatapackNoiseSettings>,
    pub material_rules: HashMap<String, Value>,
    pub material_conditions: HashMap<String, Value>,
    pub configured_features: HashMap<String, Value>,
    pub placed_features: HashMap<String, Value>,
    pub block_state_providers: HashMap<String, Value>,
    pub structures: HashMap<String, Value>,
    pub structure_sets: HashMap<String, Value>,
    pub compiled_structures: HashMap<String, Arc<CompiledDatapackStructure>>,
    pub compiled_structure_sets: Vec<Arc<CompiledDatapackStructureSet>>,
}

impl DatapackWorldgenSnapshot {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.biomes.is_empty()
            && self.carvers.is_empty()
            && self.multi_noise_presets.is_empty()
            && self.noises.is_empty()
            && self.density_functions.is_empty()
            && self.noise_settings.is_empty()
            && self.material_rules.is_empty()
            && self.material_conditions.is_empty()
            && self.configured_features.is_empty()
            && self.placed_features.is_empty()
            && self.block_state_providers.is_empty()
            && self.structures.is_empty()
            && self.structure_sets.is_empty()
            && self.compiled_structures.is_empty()
            && self.compiled_structure_sets.is_empty()
    }

    /// Compiles custom datapack `worldgen/structure` (Jigsaw) and `worldgen/structure_set`
    /// definitions into fast runtime structs for chunk placement and `/locate structure`.
    pub fn compile_custom_structures(&mut self) {
        self.compiled_structures.clear();
        self.compiled_structure_sets.clear();

        for (id, val) in &self.structures {
            let norm = normalize_id(id);
            let stripped = norm.strip_prefix("minecraft:").unwrap_or(&norm);
            if norm.starts_with("minecraft:")
                && lodatium_data::structures::StructureKeys::from_name(stripped).is_some()
            {
                continue;
            }
            if let Some(compiled) = CompiledDatapackStructure::from_json(norm.clone(), val) {
                self.compiled_structures.insert(norm, Arc::new(compiled));
            }
        }

        let mut set_ids: Vec<String> = self.structure_sets.keys().cloned().collect();
        set_ids.sort();
        for set_id in set_ids {
            let val = &self.structure_sets[&set_id];
            let norm_set = normalize_id(&set_id);
            if let Some(compiled_set) =
                CompiledDatapackStructureSet::from_json(norm_set, val, &self.compiled_structures)
            {
                self.compiled_structure_sets.push(Arc::new(compiled_set));
            }
        }
    }

    #[must_use]
    pub fn get_noise_settings(&self, id: &str) -> Option<&DatapackNoiseSettings> {
        let norm = normalize_id(id);
        self.noise_settings
            .get(&norm)
            .or_else(|| self.noise_settings.get(id))
    }

    #[must_use]
    pub fn get_multi_noise_preset(&self, id: &str) -> Option<&Arc<DynamicMultiNoiseBiomeSupplier>> {
        let norm = normalize_id(id);
        self.multi_noise_presets
            .get(&norm)
            .or_else(|| self.multi_noise_presets.get(id))
    }

    #[must_use]
    pub fn get_density_function(&self, id: &str) -> Option<&Value> {
        let norm = normalize_id(id);
        self.density_functions
            .get(&norm)
            .or_else(|| self.density_functions.get(id))
    }

    #[must_use]
    pub fn get_noise_params(&self, id: &str) -> Option<&DatapackNoiseParams> {
        let norm = normalize_id(id);
        self.noises.get(&norm).or_else(|| self.noises.get(id))
    }

    #[must_use]
    pub fn get_material_rule(&self, id: &str) -> Option<&Value> {
        let norm = normalize_id(id);
        self.material_rules
            .get(&norm)
            .or_else(|| self.material_rules.get(id))
    }

    #[must_use]
    pub fn get_material_condition(&self, id: &str) -> Option<&Value> {
        let norm = normalize_id(id);
        self.material_conditions
            .get(&norm)
            .or_else(|| self.material_conditions.get(id))
    }

    #[must_use]
    pub fn get_placed_feature(&self, id: &str) -> Option<&Value> {
        let norm = normalize_id(id);
        self.placed_features
            .get(&norm)
            .or_else(|| self.placed_features.get(id))
    }

    #[must_use]
    pub fn get_configured_feature(&self, id: &str) -> Option<&Value> {
        let norm = normalize_id(id);
        self.configured_features
            .get(&norm)
            .or_else(|| self.configured_features.get(id))
    }
}

#[must_use]
pub fn normalize_id(id: &str) -> String {
    if id.contains(':') {
        id.to_owned()
    } else {
        format!("minecraft:{id}")
    }
}

/// Parses a block state JSON (`{"id": "minecraft:stone", "properties": {...}}`, the older
/// `Name`/`Properties` spelling, or a string)
/// into a `&'static BlockState`.
#[must_use]
pub fn parse_block_state_json(val: &Value) -> Option<&'static BlockState> {
    let raw_name = if let Some(s) = val.as_str() {
        s
    } else {
        val.get("id")
            .or_else(|| val.get("Name"))
            .or_else(|| val.get("name"))
            .and_then(Value::as_str)?
    };
    let clean = raw_name.strip_prefix("minecraft:").unwrap_or(raw_name);
    let block = Block::from_registry_key(clean)?;
    if let Some(props) = val
        .get("Properties")
        .or_else(|| val.get("properties"))
        .and_then(Value::as_object)
        && !props.is_empty()
    {
        let prop_list: Vec<Property> = props
            .iter()
            .filter_map(|(k, v)| v.as_str().and_then(|sv| Property::from_str_pair(k, sv)))
            .collect();
        if !prop_list.is_empty() {
            // Like Java, properties the block lacks are ignored.
            let state_id = block.apply_properties(block.default_state.id, &prop_list);
            return Some(BlockState::from_id(state_id));
        }
    }
    Some(block.default_state)
}

fn carver_id(id: &str) -> String {
    id.strip_prefix('#')
        .map_or_else(|| normalize_id(id), |tag| format!("#{}", normalize_id(tag)))
}

/// Parses a `worldgen/biome/*.json` entry into [`DatapackBiomeDef`].
#[must_use]
pub fn parse_biome_json(raw_id: u8, registry_id: String, val: &Value) -> DatapackBiomeDef {
    let temperature = val
        .get("temperature")
        .and_then(Value::as_f64)
        .unwrap_or(0.5) as f32;
    let downfall = val.get("downfall").and_then(Value::as_f64).unwrap_or(0.5) as f32;
    let has_precipitation = val
        .get("has_precipitation")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let mut features = Vec::new();
    if let Some(steps) = val.get("features").and_then(Value::as_array) {
        for step in steps {
            let mut step_list = Vec::new();
            match step {
                Value::Array(arr) => {
                    for entry in arr {
                        if let Some(s) = entry.as_str() {
                            step_list.push(normalize_id(s));
                        }
                    }
                }
                Value::String(s) => {
                    step_list.push(normalize_id(s));
                }
                _ => {}
            }
            features.push(step_list);
        }
    }

    let mut carvers = Vec::new();
    if let Some(c_val) = val.get("carvers") {
        match c_val {
            Value::Array(arr) => {
                for entry in arr {
                    carvers.push(entry.as_str().map_or_else(|| entry.to_string(), carver_id));
                }
            }
            Value::String(s) => carvers.push(carver_id(s)),
            Value::Object(obj) => {
                for arr_val in obj.values() {
                    if let Some(arr) = arr_val.as_array() {
                        for entry in arr {
                            if let Some(s) = entry.as_str() {
                                carvers.push(normalize_id(s));
                            }
                        }
                    } else if let Some(s) = arr_val.as_str() {
                        carvers.push(normalize_id(s));
                    }
                }
            }
            _ => {}
        }
    }

    DatapackBiomeDef {
        raw_id,
        registry_id,
        temperature,
        downfall,
        has_precipitation,
        frozen_temperature: val
            .get("temperature_modifier")
            .and_then(Value::as_str)
            .is_some_and(|modifier| modifier == "frozen"),
        features,
        carvers,
    }
}

/// Parses a `worldgen/noise/*.json` definition.
#[must_use]
pub fn parse_noise_params_json(val: &Value) -> Option<DatapackNoiseParams> {
    if val.get("base_octave").is_some() {
        return parse_noise_stack_json(val);
    }
    let first_octave = val.get("firstOctave")?.as_i64()? as i32;
    let amplitudes: Vec<f64> = val
        .get("amplitudes")?
        .as_array()?
        .iter()
        .filter_map(Value::as_f64)
        .collect();
    if amplitudes.is_empty() {
        return None;
    }
    Some(DatapackNoiseParams {
        first_octave,
        amplitudes,
    })
}

/// Parses the 26.4 noise format, where the amplitudes follow from a base and a normalization.
fn parse_noise_stack_json(val: &Value) -> Option<DatapackNoiseParams> {
    /// Java `NormalNoise.MAX_OCTAVE_COUNT`.
    const MAX_OCTAVES: u64 = 32;

    let octave_count = val
        .get("octave_count")
        .map_or(Some(1), Value::as_u64)
        .filter(|count| (1..=MAX_OCTAVES).contains(count))? as usize;
    let normalization = match val.get("normalize") {
        None | Some(Value::Bool(true)) => Normalization::Enabled,
        Some(Value::Bool(false)) => Normalization::Disabled,
        Some(Value::String(mode)) if mode == "legacy" => Normalization::Legacy,
        Some(_) => return None,
    };
    let modifiers = match val.get("amplitude_modifiers") {
        None => vec![1.0; octave_count],
        Some(modifiers) => modifiers
            .as_array()?
            .iter()
            .map(Value::as_f64)
            .collect::<Option<Vec<_>>>()
            .filter(|modifiers| modifiers.len() == octave_count)?,
    };
    Some(DatapackNoiseParams {
        first_octave: i32::try_from(val.get("base_octave")?.as_i64()?)
            .ok()
            .filter(|octave| (-32..=32).contains(octave))?,
        amplitudes: parity_amplitudes(
            val.get("base_amplitude").map_or(Some(1.0), Value::as_f64)?,
            octave_count,
            normalization,
            &modifiers,
        ),
    })
}

/// Parses a `worldgen/noise_settings/*.json` (or inline noise settings JSON) into
/// [`DatapackNoiseSettings`], or explains why it cannot be used.
pub fn parse_noise_settings_json(id: String, val: &Value) -> Result<DatapackNoiseSettings, String> {
    let obj = val.as_object().ok_or("not an object")?;
    // Both fields changed in 26.4. Settings that mix the two schemas are read as old ones, which
    // may leave channels out.
    let old_schema = !obj.contains_key("material_rule")
        || (obj.contains_key("default_block")
            && obj
                .get("noise_router")
                .is_none_or(|router| router.get("chunk_surface_level").is_none()));
    let noise_obj = obj.get("noise").and_then(Value::as_object);
    // Kept as they are, so that compiling can say what is wrong with them.
    let extent = |name: &str, default: i32| {
        noise_obj
            .and_then(|n| n.get(name))
            .map_or(Ok(default), |value| {
                value
                    .as_f64()
                    .map(|number| number as i32)
                    .ok_or_else(|| format!("`{name}` is not a number: {value}"))
            })
    };
    let min_y = extent("min_y", -64)?;
    let height = extent("height", 384)?;
    let size_horizontal = noise_obj
        .and_then(|n| n.get("size_horizontal"))
        .and_then(Value::as_i64)
        .unwrap_or(1)
        .clamp(1, 4) as i32;
    let size_vertical = noise_obj
        .and_then(|n| n.get("size_vertical"))
        .and_then(Value::as_i64)
        .unwrap_or(2)
        .clamp(1, 4) as i32;
    let sea_level = obj.get("sea_level").and_then(Value::as_i64).unwrap_or(63) as i32;
    let default_block = obj
        .get("default_block")
        .filter(|_| old_schema)
        .and_then(parse_block_state_json)
        .unwrap_or(Block::STONE.default_state);
    let default_fluid = obj
        .get("default_fluid")
        .and_then(parse_block_state_json)
        .unwrap_or(Block::WATER.default_state);
    let aquifers = obj.get("aquifers").filter(|aquifers| aquifers.is_object());
    let aquifers_enabled = if old_schema {
        obj.get("aquifers_enabled")
            .or_else(|| obj.get("aquifers"))
            .and_then(Value::as_bool)
            .unwrap_or(true)
    } else {
        aquifers.is_some()
    };
    let ore_veins_enabled = obj
        .get("ore_veins_enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let disable_mob_generation = obj
        .get("disable_mob_generation")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let legacy_random_source = obj
        .get("legacy_random_source")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let noise_router = obj.get("noise_router").cloned();
    let surface_rule = obj
        .get("material_rule")
        .or_else(|| obj.get("surface_rule"))
        .cloned();

    Ok(DatapackNoiseSettings {
        id,
        sea_level,
        min_y,
        height,
        size_horizontal,
        size_vertical,
        default_block,
        default_fluid,
        aquifers_enabled,
        ore_veins_enabled,
        disable_mob_generation,
        legacy_random_source,
        noise_router,
        surface_rule,
        aquifers: aquifers.cloned(),
        spawn_target: obj.get("spawn_target").cloned(),
        old_schema,
    })
}

#[derive(Clone, Copy, Debug)]
pub enum VerticalAnchor {
    Absolute(i32),
    AboveBottom(i32),
    BelowTop(i32),
}

impl VerticalAnchor {
    #[must_use]
    pub fn parse(val: &Value) -> Self {
        if let Some(n) = val.as_i64() {
            return Self::Absolute(n as i32);
        }
        if let Some(obj) = val.as_object() {
            if let Some(v) = obj.get("absolute").and_then(Value::as_i64) {
                return Self::Absolute(v as i32);
            }
            if let Some(v) = obj.get("above_bottom").and_then(Value::as_i64) {
                return Self::AboveBottom(v as i32);
            }
            if let Some(v) = obj.get("below_top").and_then(Value::as_i64) {
                return Self::BelowTop(v as i32);
            }
        }
        Self::Absolute(0)
    }

    #[must_use]
    pub const fn resolve(self, min_y: i32, height: i32) -> i32 {
        match self {
            Self::Absolute(y) => y,
            Self::AboveBottom(off) => min_y + off,
            Self::BelowTop(off) => min_y + height - 1 - off,
        }
    }
}

// ============================================================================
// Datapack Chunk Generator (for custom noise_settings / custom dimensions)
// ============================================================================

const MAX_CACHED_SURFACES: usize = 1 << 16;

/// Wires datapack noise settings into the generation phases, which all run on the vanilla engine
/// the settings were compiled for.
pub struct DatapackNoiseGenerator {
    pub settings: DatapackNoiseSettings,
    pub terrain: Arc<VanillaGenerator>,
    surfaces: Mutex<FxHashMap<(i32, i32), i32>>,
}

impl DatapackNoiseGenerator {
    /// Wraps the generator `settings` were compiled into.
    #[must_use]
    pub fn from_terrain(settings: DatapackNoiseSettings, terrain: Arc<VanillaGenerator>) -> Self {
        Self {
            settings,
            terrain,
            surfaces: Mutex::default(),
        }
    }
}

impl CustomChunkGenerator for DatapackNoiseGenerator {
    fn dimension(&self) -> &Dimension {
        &self.terrain.dimension
    }

    fn seed(&self) -> u64 {
        self.terrain.random_config.seed
    }

    fn default_block(&self) -> &'static BlockState {
        self.settings.default_block
    }

    fn biome_mixer_seed(&self) -> i64 {
        self.terrain.biome_mixer_seed
    }

    fn step_to_biomes_with_vanilla(
        &self,
        chunk: &mut ProtoChunk,
        vanilla: Option<&VanillaGenerator>,
        run_vanilla: Option<&dyn Fn(&mut ProtoChunk)>,
    ) {
        if let Some(run) = run_vanilla {
            run(chunk);
        } else {
            chunk.step_to_biomes(vanilla.unwrap_or(&self.terrain));
        }
        chunk.stage = StagedChunkEnum::Biomes;
    }

    fn step_to_noise_with_vanilla(
        &self,
        chunk: &mut ProtoChunk,
        _vanilla: Option<&VanillaGenerator>,
        run_vanilla: Option<&dyn Fn(&mut ProtoChunk)>,
    ) -> bool {
        if let Some(run) = run_vanilla {
            run(chunk);
        } else {
            chunk.step_to_noise(&self.terrain);
        }
        chunk.stage = StagedChunkEnum::Noise;
        true
    }

    fn step_to_surface_with_vanilla(
        &self,
        chunk: &mut ProtoChunk,
        _vanilla: Option<&VanillaGenerator>,
        run_vanilla: Option<&dyn Fn(&mut ProtoChunk)>,
    ) {
        if let Some(run) = run_vanilla {
            run(chunk);
        }
        chunk.stage = StagedChunkEnum::Surface;
    }

    fn step_to_features_with_vanilla(
        &self,
        cache: &mut Cache,
        block_registry: &dyn WorldPortalExt,
        vanilla: Option<&VanillaGenerator>,
        run_vanilla: Option<&dyn Fn(&mut Cache)>,
    ) {
        if let Some(run) = run_vanilla {
            run(cache);
        } else {
            let random_config = &vanilla.unwrap_or(&self.terrain).random_config;
            ProtoChunk::generate_features_and_structure(cache, block_registry, random_config);
        }
    }

    fn structure_surface(&self, x: i32, z: i32) -> Result<Option<i32>, StructureQueryFailed> {
        let lock = || self.surfaces.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(&top) = lock().get(&(x, z)) {
            return Ok(Some(top));
        }
        let top = NoiseHeightSampler::new(&self.terrain).estimate_height(x, z) - 1;
        let mut surfaces = lock();
        if surfaces.len() >= MAX_CACHED_SURFACES {
            surfaces.clear();
        }
        surfaces.insert((x, z), top);
        Ok(Some(top))
    }
}

// ============================================================================
// Datapack Feature Placement & Execution Engine
// ============================================================================

/// Runs the features datapack biomes list for `step` that the built-in loop does not: datapack
/// ones, and vanilla ones no biome around this chunk lists by default.
#[expect(clippy::too_many_arguments)]
pub fn run_datapack_features_for_step<T: GenerationCache>(
    cache: &mut T,
    block_registry: &dyn WorldPortalExt,
    possible_biomes: &[u8],
    step: usize,
    population_seed: u64,
    generation_min_y: i8,
    generation_height: u16,
    origin_pos: BlockPos,
) {
    if !has_datapack_worldgen() {
        return;
    }
    let active = datapack_features::active();
    let snapshot = datapack_worldgen();
    if snapshot.biomes.is_empty() {
        return;
    }

    let mut feature_ids: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for &biome_id in possible_biomes {
        let Some(biome_def) = snapshot.biomes.get(&biome_id) else {
            continue;
        };
        let Some(step_features) = biome_def.features.get(step) else {
            continue;
        };
        for feat_id in step_features {
            if seen.insert(feat_id.clone()) {
                feature_ids.push(feat_id.clone());
            }
        }
    }
    if feature_ids.is_empty() {
        return;
    }

    let builtin: HashSet<PlacedFeature> = select_features(possible_biomes, step)
        .into_iter()
        .map(|(_, feature)| feature)
        .collect();
    for (idx, feat_id) in feature_ids.iter().enumerate() {
        let vanilla = PlacedFeature::from_name(feat_id);
        if vanilla.is_some_and(|feature| builtin.contains(&feature)) {
            continue;
        }
        let custom = active.placed(&normalize_id(feat_id));
        let feature = match (&custom, vanilla) {
            (Some(custom), _) => Some(custom.as_ref()),
            (None, Some(vanilla)) => PLACED_FEATURES.get(&vanilla),
            (None, None) => None,
        };
        let Some(feature) = feature else {
            continue;
        };
        let decorator_seed =
            get_decorator_seed(population_seed, (10_000 + idx) as u64, step as u64);
        let mut random = RandomGenerator::Worldgen(WorldgenRandom::from_seed(decorator_seed));
        // Datapack features check their biome by id, so any name does for them.
        feature.generate(
            cache,
            block_registry,
            generation_min_y,
            generation_height,
            vanilla.unwrap_or(PlacedFeature::Acacia),
            &mut random,
            origin_pos,
        );
    }
}

// ============================================================================
// Compiled Custom Datapack Jigsaw Structures & Structure Sets
// ============================================================================

/// Runtime height provider parsed from `start_height` in `worldgen/structure/*.json`.
#[derive(Clone, Debug)]
pub enum CompiledHeightProvider {
    Constant(VerticalAnchor),
    Uniform {
        min: VerticalAnchor,
        max: VerticalAnchor,
    },
    BiasedToBottom {
        min: VerticalAnchor,
        max: VerticalAnchor,
        inner: i32,
    },
    VeryBiasedToBottom {
        min: VerticalAnchor,
        max: VerticalAnchor,
        inner: i32,
    },
    Trapezoid {
        min: VerticalAnchor,
        max: VerticalAnchor,
        plateau: i32,
    },
}

impl CompiledHeightProvider {
    #[must_use]
    pub fn parse(val: Option<&Value>) -> Self {
        let Some(v) = val else {
            return Self::Constant(VerticalAnchor::Absolute(0));
        };
        if let Some(obj) = v.as_object() {
            if let Some(kind_raw) = obj.get("type").and_then(Value::as_str) {
                let kind = kind_raw.strip_prefix("minecraft:").unwrap_or(kind_raw);
                match kind {
                    "constant" => {
                        return Self::Constant(
                            obj.get("value")
                                .map_or(VerticalAnchor::Absolute(0), VerticalAnchor::parse),
                        );
                    }
                    "uniform" => {
                        return Self::Uniform {
                            min: obj
                                .get("min_inclusive")
                                .map_or(VerticalAnchor::Absolute(0), VerticalAnchor::parse),
                            max: obj
                                .get("max_inclusive")
                                .map_or(VerticalAnchor::Absolute(0), VerticalAnchor::parse),
                        };
                    }
                    "biased_to_bottom" => {
                        return Self::BiasedToBottom {
                            min: obj
                                .get("min_inclusive")
                                .map_or(VerticalAnchor::Absolute(0), VerticalAnchor::parse),
                            max: obj
                                .get("max_inclusive")
                                .map_or(VerticalAnchor::Absolute(0), VerticalAnchor::parse),
                            inner: obj.get("inner").and_then(Value::as_i64).unwrap_or(1).max(1)
                                as i32,
                        };
                    }
                    "very_biased_to_bottom" => {
                        return Self::VeryBiasedToBottom {
                            min: obj
                                .get("min_inclusive")
                                .map_or(VerticalAnchor::Absolute(0), VerticalAnchor::parse),
                            max: obj
                                .get("max_inclusive")
                                .map_or(VerticalAnchor::Absolute(0), VerticalAnchor::parse),
                            inner: obj.get("inner").and_then(Value::as_i64).unwrap_or(1).max(1)
                                as i32,
                        };
                    }
                    "trapezoid" => {
                        return Self::Trapezoid {
                            min: obj
                                .get("min_inclusive")
                                .map_or(VerticalAnchor::Absolute(0), VerticalAnchor::parse),
                            max: obj
                                .get("max_inclusive")
                                .map_or(VerticalAnchor::Absolute(0), VerticalAnchor::parse),
                            plateau: obj
                                .get("plateau")
                                .and_then(Value::as_i64)
                                .unwrap_or(0)
                                .max(0) as i32,
                        };
                    }
                    _ => {}
                }
            }
            return Self::Constant(VerticalAnchor::parse(v));
        }
        Self::Constant(VerticalAnchor::parse(v))
    }

    #[must_use]
    pub fn sample(&self, random: &mut RandomGenerator, min_y: i32, height: i32) -> i32 {
        match *self {
            Self::Constant(anchor) => anchor.resolve(min_y, height),
            Self::Uniform { min, max } => {
                let lo = min.resolve(min_y, height);
                let hi = max.resolve(min_y, height);
                if lo >= hi {
                    lo
                } else {
                    lo + random.next_bounded_i32(hi - lo + 1)
                }
            }
            Self::BiasedToBottom { min, max, inner } => {
                let lo = min.resolve(min_y, height);
                let hi = max.resolve(min_y, height);
                if hi - lo - inner < 0 {
                    lo
                } else {
                    let upper = random.next_bounded_i32(hi - lo - inner + 1) + inner;
                    lo + random.next_bounded_i32(upper.max(1))
                }
            }
            Self::VeryBiasedToBottom { min, max, inner } => {
                let lo = min.resolve(min_y, height);
                let hi = max.resolve(min_y, height);
                if hi - lo - inner < 0 {
                    lo
                } else {
                    let upper = random.next_inbetween_i32(lo + inner, hi);
                    let biased_upper = random.next_inbetween_i32(lo, upper - 1);
                    random.next_inbetween_i32(lo, biased_upper - 1 + inner)
                }
            }
            Self::Trapezoid { min, max, plateau } => {
                let lo = min.resolve(min_y, height);
                let hi = max.resolve(min_y, height);
                let range = hi - lo;
                if range <= 0 {
                    return lo;
                }
                if plateau >= range {
                    return lo + random.next_bounded_i32(range + 1);
                }
                let slope = (range - plateau) / 2;
                let mid = range - slope;
                lo + random.next_bounded_i32(mid + 1) + random.next_bounded_i32(slope + 1)
            }
        }
    }
}

/// Runtime pool alias binding parsed from `pool_aliases` in `worldgen/structure/*.json`.
#[derive(Clone, Debug)]
pub enum CompiledPoolAlias {
    Direct {
        alias: String,
        target: String,
    },
    Random {
        alias: String,
        targets: Vec<(String, u32)>,
    },
    RandomGroup {
        groups: Vec<(u32, Vec<Self>)>,
    },
}

impl CompiledPoolAlias {
    fn parse(val: &Value) -> Option<Self> {
        let obj = val.as_object()?;
        let kind = obj
            .get("type")
            .and_then(Value::as_str)
            .map(|s| s.strip_prefix("minecraft:").unwrap_or(s))?;
        match kind {
            "direct" => Some(Self::Direct {
                alias: obj.get("alias")?.as_str()?.to_owned(),
                target: obj.get("target")?.as_str()?.to_owned(),
            }),
            "random" => {
                let alias = obj.get("alias")?.as_str()?.to_owned();
                let targets = obj
                    .get("targets")?
                    .as_array()?
                    .iter()
                    .filter_map(|t| {
                        let target = t.get("data")?.as_str()?.to_owned();
                        let weight =
                            t.get("weight").and_then(Value::as_u64).unwrap_or(1).max(1) as u32;
                        Some((target, weight))
                    })
                    .collect();
                Some(Self::Random { alias, targets })
            }
            "random_group" => {
                let groups = obj
                    .get("groups")?
                    .as_array()?
                    .iter()
                    .filter_map(|g| {
                        let weight =
                            g.get("weight").and_then(Value::as_u64).unwrap_or(1).max(1) as u32;
                        let bindings = g
                            .get("data")?
                            .as_array()?
                            .iter()
                            .filter_map(Self::parse)
                            .collect();
                        Some((weight, bindings))
                    })
                    .collect();
                Some(Self::RandomGroup { groups })
            }
            _ => None,
        }
    }

    fn apply_to(
        &self,
        lookup: &mut crate::generation::structure::structures::jigsaw_placement::PoolAliasLookup,
        random: &mut RandomGenerator,
    ) {
        match self {
            Self::Direct { alias, target } => lookup.add_direct(alias.clone(), target.clone()),
            Self::Random { alias, targets } => lookup.add_random(alias.clone(), targets, random),
            Self::RandomGroup { groups } => {
                let total: u32 = groups.iter().map(|(w, _)| *w).sum();
                if total == 0 {
                    return;
                }
                let mut roll = random.next_bounded_i32(total as i32) as u32;
                for (w, bindings) in groups {
                    if roll < *w {
                        for b in bindings {
                            b.apply_to(lookup, random);
                        }
                        return;
                    }
                    roll -= *w;
                }
            }
        }
    }
}

fn parse_generation_step_index(step: Option<&str>) -> usize {
    let clean = step
        .unwrap_or("surface_structures")
        .strip_prefix("minecraft:")
        .unwrap_or(step.unwrap_or("surface_structures"));
    match clean {
        "raw_generation" => 0,
        "lakes" => 1,
        "local_modifications" => 2,
        "underground_structures" => 3,
        "strongholds" => 5,
        "underground_ores" => 6,
        "underground_decoration" => 7,
        "fluid_springs" => 8,
        "vegetal_decoration" => 9,
        "top_layer_modification" => 10,
        _ => 4, // surface_structures
    }
}

/// Compiled datapack `worldgen/structure` (`type: "minecraft:jigsaw"`).
#[derive(Clone, Debug)]
pub struct CompiledDatapackStructure {
    pub id: String,
    pub biomes: FxHashSet<u8>,
    pub step_index: usize,
    pub terrain_adaptation: lodatium_data::structures::TerrainAdaptation,
    pub start_pool: String,
    pub start_jigsaw_name: Option<String>,
    pub size: i32,
    pub start_height: CompiledHeightProvider,
    pub project_start_to_heightmap: bool,
    pub max_distance_horizontal: i32,
    pub max_distance_vertical: i32,
    pub dimension_padding_top: i32,
    pub dimension_padding_bottom: i32,
    pub use_expansion_hack: bool,
    pub liquid_settings: crate::generation::structure::structures::jigsaw_placement::LiquidSettings,
    pub pool_aliases: Vec<CompiledPoolAlias>,
}

impl CompiledDatapackStructure {
    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn from_json(id: String, val: &Value) -> Option<Self> {
        let obj = val.as_object()?;
        let kind = obj
            .get("type")
            .and_then(Value::as_str)
            .map(|s| s.strip_prefix("minecraft:").unwrap_or(s))?;
        if kind != "jigsaw" {
            return None;
        }
        let start_pool = normalize_id(obj.get("start_pool")?.as_str()?);
        let biomes: FxHashSet<u8> = obj
            .get("biomes")
            .map(resolve_biome_selector_ids)
            .unwrap_or_default()
            .into_iter()
            .collect();
        if biomes.is_empty() {
            return None;
        }
        let step_index = parse_generation_step_index(obj.get("step").and_then(Value::as_str));
        let terrain_adaptation = match obj
            .get("terrain_adaptation")
            .and_then(Value::as_str)
            .map(|s| s.strip_prefix("minecraft:").unwrap_or(s))
        {
            Some("bury") => lodatium_data::structures::TerrainAdaptation::Bury,
            Some("beard_thin") => lodatium_data::structures::TerrainAdaptation::BeardThin,
            Some("beard_box") => lodatium_data::structures::TerrainAdaptation::BeardBox,
            Some("encapsulate") => lodatium_data::structures::TerrainAdaptation::Encapsulate,
            _ => lodatium_data::structures::TerrainAdaptation::None,
        };
        let start_jigsaw_name = obj
            .get("start_jigsaw_name")
            .and_then(Value::as_str)
            .map(normalize_id);
        let size = obj
            .get("size")
            .and_then(Value::as_i64)
            .unwrap_or(1)
            .clamp(0, 20) as i32;
        let start_height = CompiledHeightProvider::parse(obj.get("start_height"));
        let project_start_to_heightmap = obj
            .get("project_start_to_heightmap")
            .and_then(Value::as_str)
            .is_some();
        let (max_distance_horizontal, max_distance_vertical) =
            match obj.get("max_distance_from_center") {
                Some(Value::Number(n)) => {
                    let h = n.as_i64().unwrap_or(80).clamp(1, 128) as i32;
                    (h, 384)
                }
                Some(Value::Object(m)) => {
                    let h = m
                        .get("horizontal")
                        .and_then(Value::as_i64)
                        .unwrap_or(80)
                        .clamp(1, 128) as i32;
                    let v = m
                        .get("vertical")
                        .and_then(Value::as_i64)
                        .unwrap_or(384)
                        .clamp(1, 384) as i32;
                    (h, v)
                }
                _ => (80, 384),
            };
        let (dimension_padding_top, dimension_padding_bottom) = match obj.get("dimension_padding") {
            Some(Value::Number(n)) => {
                let p = n.as_i64().unwrap_or(0).clamp(0, 128) as i32;
                (p, p)
            }
            Some(Value::Object(m)) => (
                m.get("top")
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 128) as i32,
                m.get("bottom")
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
                    .clamp(0, 128) as i32,
            ),
            _ => (0, 0),
        };
        let use_expansion_hack = obj
            .get("use_expansion_hack")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let liquid_settings = match obj.get("liquid_settings").and_then(Value::as_str) {
            Some("ignore_waterlogging") => {
                crate::generation::structure::structures::jigsaw_placement::LiquidSettings::IgnoreWaterlogDone
            }
            _ => {
                crate::generation::structure::structures::jigsaw_placement::LiquidSettings::ApplyWaterlog
            }
        };
        let pool_aliases = obj
            .get("pool_aliases")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(CompiledPoolAlias::parse).collect())
            .unwrap_or_default();

        Some(Self {
            id,
            biomes,
            step_index,
            terrain_adaptation,
            start_pool,
            start_jigsaw_name,
            size,
            start_height,
            project_start_to_heightmap,
            max_distance_horizontal,
            max_distance_vertical,
            dimension_padding_top,
            dimension_padding_bottom,
            use_expansion_hack,
            liquid_settings,
            pool_aliases,
        })
    }

    /// Runs Lodatium's Jigsaw placement engine for this custom datapack structure at the
    /// chunk specified by `context`.
    #[must_use]
    pub fn generate_position(
        &self,
        mut context: crate::generation::structure::structures::StructureGeneratorContext<'_>,
        is_valid_biome: impl FnOnce(BlockPos) -> bool,
    ) -> Option<crate::generation::structure::structures::StructurePosition> {
        use crate::generation::structure::structures::jigsaw_placement::{
            DimensionPadding, JigsawPlacement, MaxDistance, PoolAliasLookup,
        };
        use lodatium_util::random::{RandomDeriverImpl, legacy_rand::LegacyRand};

        let start_y = self.start_height.sample(
            &mut context.random,
            context.min_y,
            i32::from(context.height),
        );
        let start_pos = BlockPos::new(
            start_block_x(context.chunk_x),
            start_y,
            start_block_z(context.chunk_z),
        );

        let mut alias_lookup = PoolAliasLookup::new();
        if !self.pool_aliases.is_empty() {
            let mut alias_random = LegacyRand::from_seed(context.seed as u64)
                .next_splitter()
                .split_pos(start_pos.0.x, start_pos.0.y, start_pos.0.z);
            for alias in &self.pool_aliases {
                alias.apply_to(&mut alias_lookup, &mut alias_random);
            }
        }

        let max_dist = MaxDistance {
            horizontal: self.max_distance_horizontal,
            vertical: self.max_distance_vertical,
        };
        let padding = DimensionPadding {
            top: self.dimension_padding_top,
            bottom: self.dimension_padding_bottom,
        };

        JigsawPlacement::add_pieces_checked(
            &mut context,
            &self.start_pool,
            self.start_jigsaw_name.as_deref(),
            self.size,
            start_pos,
            self.use_expansion_hack,
            self.project_start_to_heightmap,
            &max_dist,
            padding,
            self.liquid_settings,
            &alias_lookup,
            is_valid_biome,
        )
    }
}

#[derive(Clone, Debug)]
pub struct CompiledExclusionZone {
    pub other_set: String,
    pub chunk_count: i32,
}

#[derive(Clone)]
pub struct CompiledRandomSpreadPlacement {
    pub spacing: i32,
    pub separation: i32,
    pub spread_type: lodatium_data::structures::SpreadType,
    pub salt: u32,
    pub frequency: f32,
    pub frequency_reduction_method: Option<lodatium_data::structures::FrequencyReductionMethod>,
    pub locate_offset: [i32; 3],
    pub exclusion_zone: Option<CompiledExclusionZone>,
}

impl std::fmt::Debug for CompiledRandomSpreadPlacement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompiledRandomSpreadPlacement")
            .field("spacing", &self.spacing)
            .field("separation", &self.separation)
            .field("salt", &self.salt)
            .field("frequency", &self.frequency)
            .field("locate_offset", &self.locate_offset)
            .field("exclusion_zone", &self.exclusion_zone)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
pub struct CompiledStructureSetEntry {
    pub structure_id: String,
    pub weight: u32,
}

/// Compiled datapack `worldgen/structure_set` targeting custom datapack Jigsaw structures.
#[derive(Clone, Debug)]
pub struct CompiledDatapackStructureSet {
    pub id: String,
    pub structures: Vec<CompiledStructureSetEntry>,
    pub placement: CompiledRandomSpreadPlacement,
    pub allowed_biomes: FxHashSet<u8>,
}

/// Keeps the sum of a set's weights inside an `i32`.
const MAX_STRUCTURE_WEIGHT: u64 = 1 << 20;

impl CompiledDatapackStructureSet {
    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn from_json(
        id: String,
        val: &Value,
        compiled_structures: &HashMap<String, Arc<CompiledDatapackStructure>>,
    ) -> Option<Self> {
        let obj = val.as_object()?;
        let placement_obj = obj.get("placement")?.as_object()?;
        let placement_type = placement_obj
            .get("type")
            .and_then(Value::as_str)
            .map(|s| s.strip_prefix("minecraft:").unwrap_or(s))?;
        if placement_type != "random_spread" {
            tracing::warn!(
                "Skipping structure set {id}: placement '{placement_type}' is not supported"
            );
            return None;
        }
        let spacing = placement_obj
            .get("spacing")
            .and_then(Value::as_i64)?
            .clamp(1, 4096) as i32;
        let separation = placement_obj
            .get("separation")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .clamp(0, i64::from(spacing - 1)) as i32;
        let spread_type = match placement_obj
            .get("spread_type")
            .and_then(Value::as_str)
            .map(|s| s.strip_prefix("minecraft:").unwrap_or(s))
        {
            Some("triangular") => lodatium_data::structures::SpreadType::Triangular,
            _ => lodatium_data::structures::SpreadType::Linear,
        };
        let salt = placement_obj
            .get("salt")
            .and_then(Value::as_i64)
            .unwrap_or(0) as u32;
        let frequency = placement_obj
            .get("frequency")
            .and_then(Value::as_f64)
            .unwrap_or(1.0)
            .clamp(0.0, 1.0) as f32;
        let frequency_reduction_method = placement_obj
            .get("frequency_reduction_method")
            .and_then(Value::as_str)
            .map(|s| s.strip_prefix("minecraft:").unwrap_or(s))
            .map(|m| match m {
                "legacy_type_1" => lodatium_data::structures::FrequencyReductionMethod::LegacyType1,
                "legacy_type_2" => lodatium_data::structures::FrequencyReductionMethod::LegacyType2,
                "legacy_type_3" => lodatium_data::structures::FrequencyReductionMethod::LegacyType3,
                _ => lodatium_data::structures::FrequencyReductionMethod::Default,
            });
        let locate_offset = placement_obj
            .get("locate_offset")
            .and_then(Value::as_array)
            .filter(|a| a.len() >= 3)
            .map_or([0, 0, 0], |a| {
                [
                    a[0].as_i64().unwrap_or(0).clamp(-16, 16) as i32,
                    a[1].as_i64().unwrap_or(0).clamp(-16, 16) as i32,
                    a[2].as_i64().unwrap_or(0).clamp(-16, 16) as i32,
                ]
            });
        let exclusion_zone = placement_obj
            .get("exclusion_zone")
            .and_then(Value::as_object)
            .and_then(|z| {
                let other_set = normalize_id(z.get("other_set")?.as_str()?);
                let chunk_count = z
                    .get("chunk_count")
                    .and_then(Value::as_i64)
                    .unwrap_or(1)
                    .clamp(1, 16) as i32;
                Some(CompiledExclusionZone {
                    other_set,
                    chunk_count,
                })
            });

        let mut entries = Vec::new();
        let mut allowed_biomes = FxHashSet::default();
        for item in obj.get("structures")?.as_array()? {
            let Some(sid_raw) = item.get("structure").and_then(Value::as_str) else {
                continue;
            };
            let sid = normalize_id(sid_raw);
            if let Some(compiled) = compiled_structures.get(&sid) {
                let weight = item
                    .get("weight")
                    .and_then(Value::as_u64)
                    .unwrap_or(1)
                    .clamp(1, MAX_STRUCTURE_WEIGHT) as u32;
                allowed_biomes.extend(compiled.biomes.iter().copied());
                entries.push(CompiledStructureSetEntry {
                    structure_id: sid,
                    weight,
                });
            }
        }
        if entries.is_empty() || allowed_biomes.is_empty() {
            return None;
        }

        Some(Self {
            id,
            structures: entries,
            placement: CompiledRandomSpreadPlacement {
                spacing,
                separation,
                spread_type,
                salt,
                frequency,
                frequency_reduction_method,
                locate_offset,
                exclusion_zone,
            },
            allowed_biomes,
        })
    }
}

/// Deterministic seeded weighted selection order for a custom structure set, matching vanilla's
/// `ChunkGenerator.tryGenerateStructure` / `ProtoChunk::weighted_structure_order`.
#[must_use]
pub fn weighted_custom_structure_order(
    entries: &[CompiledStructureSetEntry],
    seed: u64,
    chunk_x: i32,
    chunk_z: i32,
) -> Vec<CompiledStructureSetEntry> {
    use lodatium_util::random::{get_large_feature_seed, legacy_rand::LegacyRand};

    let mut candidates = entries.to_vec();
    let large_feature_seed = get_large_feature_seed(seed, chunk_x, chunk_z);
    let mut random = LegacyRand::from_seed(large_feature_seed);
    let mut total_weight: u32 = candidates.iter().map(|e| e.weight).sum();
    let mut ordered = Vec::with_capacity(candidates.len());

    while !candidates.is_empty() && total_weight > 0 {
        let mut roll = random.next_bounded_i32(total_weight as i32);
        let mut selected_idx = 0;
        for (idx, entry) in candidates.iter().enumerate() {
            roll -= entry.weight as i32;
            if roll < 0 {
                selected_idx = idx;
                break;
            }
        }
        let selected = candidates.remove(selected_idx);
        total_weight -= selected.weight;
        ordered.push(selected);
    }

    ordered
}
