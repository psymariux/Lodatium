//! Runtime datapack worldgen registry and evaluators:
//! - Custom biome metadata (`features`, `carvers`, `temperature`, `downfall`)
//! - Custom `worldgen/noise` parameters
//! - Custom `worldgen/density_function` compiled AST evaluator
//! - Custom `worldgen/noise_settings` (sea level, height, blocks, noise router, surface rules)
//! - Custom `worldgen/multi_noise_biome_source_parameter_list`
//! - Custom `worldgen/configured_feature` & `worldgen/placed_feature` runner
//! - Custom `worldgen/structure` & `worldgen/structure_set` metadata
//!
//! When no datapack overrides worldgen (`HAS_DATAPACK_WORLDGEN == false`), every hot-path check
//! short-circuits via a single relaxed atomic load so vanilla worldgen keeps bit-for-bit parity.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

use arc_swap::ArcSwap;
use lodatium_data::block_properties::Property;
use lodatium_data::dimension::Dimension;
use lodatium_data::noise_parameter::DoublePerlinNoiseParameters;
use lodatium_data::placed_feature::PlacedFeature;
use lodatium_data::{Block, BlockState, BlockStateId};
use lodatium_util::math::position::BlockPos;
use lodatium_util::math::vector3::Vector3;
use lodatium_util::random::{
    RandomGenerator, RandomImpl, get_decorator_seed,
    xoroshiro128::{Xoroshiro, XoroshiroSplitter},
};
use lodatium_util::world_seed::Seed;
use rustc_hash::FxHashSet;
use serde_json::Value;
use tracing::warn;

use crate::biome::ActiveBiomeSupplier;
use crate::biome::datapack::{DynamicMultiNoiseBiomeSupplier, resolve_biome_selector_ids};
use crate::chunk_system::StagedChunkEnum;
use crate::chunk_system::generation_cache::{Cache, SurfaceBiomeNeighborhood};
use crate::generation::feature::placed_features::PLACED_FEATURES;
use crate::generation::generator::{CustomChunkGenerator, VanillaGenerator};
use crate::generation::noise::perlin::DoublePerlinNoiseSampler;
use crate::generation::positions::chunk_pos::{start_block_x, start_block_z};
use crate::generation::proto_chunk::{GenerationCache, ProtoChunk};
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

/// Parsed runtime metadata for a custom or overridden `worldgen/biome`.
#[derive(Clone, Debug)]
pub struct DatapackBiomeDef {
    pub raw_id: u8,
    pub registry_id: String,
    pub temperature: f32,
    pub downfall: f32,
    pub has_precipitation: bool,
    /// Generation steps (`0..=10`), each listing `placed_feature` resource IDs.
    pub features: Vec<Vec<String>>,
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
}

/// Complete snapshot of all datapack worldgen definitions active on the server.
#[derive(Clone, Debug, Default)]
pub struct DatapackWorldgenSnapshot {
    pub biomes: HashMap<u8, DatapackBiomeDef>,
    pub multi_noise_presets: HashMap<String, Arc<DynamicMultiNoiseBiomeSupplier>>,
    pub noises: HashMap<String, DatapackNoiseParams>,
    pub density_functions: HashMap<String, Value>,
    pub noise_settings: HashMap<String, DatapackNoiseSettings>,
    pub material_rules: HashMap<String, Value>,
    pub configured_features: HashMap<String, Value>,
    pub placed_features: HashMap<String, Value>,
    pub structures: HashMap<String, Value>,
    pub structure_sets: HashMap<String, Value>,
    pub compiled_structures: HashMap<String, Arc<CompiledDatapackStructure>>,
    pub compiled_structure_sets: Vec<Arc<CompiledDatapackStructureSet>>,
}

impl DatapackWorldgenSnapshot {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.biomes.is_empty()
            && self.multi_noise_presets.is_empty()
            && self.noises.is_empty()
            && self.density_functions.is_empty()
            && self.noise_settings.is_empty()
            && self.material_rules.is_empty()
            && self.configured_features.is_empty()
            && self.placed_features.is_empty()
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

/// Parses a block state JSON (`{"Name": "minecraft:stone", "Properties": {...}}` or string)
/// into a `&'static BlockState`.
#[must_use]
pub fn parse_block_state_json(val: &Value) -> Option<&'static BlockState> {
    let raw_name = if let Some(s) = val.as_str() {
        s
    } else {
        val.get("Name")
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
            let state_id = block.from_properties(&prop_list).to_state_id(block);
            return Some(BlockState::from_id(state_id));
        }
    }
    Some(block.default_state)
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
                    if let Some(s) = entry.as_str() {
                        carvers.push(normalize_id(s));
                    }
                }
            }
            Value::String(s) => carvers.push(normalize_id(s)),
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
        features,
        carvers,
    }
}

/// Parses a `worldgen/noise/*.json` definition.
#[must_use]
pub fn parse_noise_params_json(val: &Value) -> Option<DatapackNoiseParams> {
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

/// Parses a `worldgen/noise_settings/*.json` (or inline noise settings JSON) into
/// [`DatapackNoiseSettings`].
#[must_use]
pub fn parse_noise_settings_json(id: String, val: &Value) -> Option<DatapackNoiseSettings> {
    let obj = val.as_object()?;
    let noise_obj = obj.get("noise").and_then(Value::as_object);
    let min_y = noise_obj
        .and_then(|n| n.get("min_y"))
        .and_then(Value::as_i64)
        .unwrap_or(-64) as i32;
    let height = noise_obj
        .and_then(|n| n.get("height"))
        .and_then(Value::as_i64)
        .unwrap_or(384)
        .clamp(16, 4096) as i32;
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
        .and_then(parse_block_state_json)
        .unwrap_or(Block::STONE.default_state);
    let default_fluid = obj
        .get("default_fluid")
        .and_then(parse_block_state_json)
        .unwrap_or(Block::WATER.default_state);
    let aquifers_enabled = obj
        .get("aquifers_enabled")
        .or_else(|| obj.get("aquifers"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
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
        .get("surface_rule")
        .or_else(|| obj.get("material_rule"))
        .cloned();

    Some(DatapackNoiseSettings {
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
    })
}

// ============================================================================
// Compiled Datapack Density Function Evaluator
// ============================================================================

#[derive(Clone)]
pub struct SplinePoint {
    pub location: f64,
    pub value: Box<CompiledDensityFn>,
    pub derivative: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientAxis {
    X,
    Y,
    Z,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientTiling {
    ClampToEdge,
    Repeat,
    MirroredRepeat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointDistanceMetric {
    Euclidean,
    EuclideanSquared,
    Manhattan,
    Chebyshev,
}

/// Compiled runtime AST for vanilla / datapack `worldgen/density_function` expressions
/// (supporting both 1.21 and JE 26.4 schemas).
#[derive(Clone)]
pub enum CompiledDensityFn {
    Constant(f64),
    Ref(Arc<Self>),
    YClampedGradient {
        from_y: f64,
        to_y: f64,
        from_value: f64,
        to_value: f64,
    },
    AxisGradient {
        axis: GradientAxis,
        from_coord: i32,
        to_coord: i32,
        from_value: f64,
        to_value: f64,
        tiling: GradientTiling,
    },
    Add(Box<Self>, Box<Self>),
    Sub(Box<Self>, Box<Self>),
    Mul(Box<Self>, Box<Self>),
    Div(Box<Self>, Box<Self>),
    Min(Box<Self>, Box<Self>),
    Max(Box<Self>, Box<Self>),
    Lerp {
        alpha: Box<Self>,
        first: Box<Self>,
        second: Box<Self>,
    },
    Abs(Box<Self>),
    Square(Box<Self>),
    Cube(Box<Self>),
    HalfNegative(Box<Self>),
    QuarterNegative(Box<Self>),
    Squeeze(Box<Self>),
    Invert(Box<Self>),
    Clamp {
        input: Box<Self>,
        min: f64,
        max: f64,
    },
    RangeChoice {
        input: Box<Self>,
        min_inclusive: f64,
        max_exclusive: f64,
        when_in_range: Box<Self>,
        when_out_of_range: Box<Self>,
    },
    IntervalSelect {
        input: Box<Self>,
        thresholds: Vec<f64>,
        functions: Vec<Self>,
    },
    Slice {
        axis: GradientAxis,
        coordinate: i32,
        input: Box<Self>,
    },
    DistanceToPoint {
        metric: PointDistanceMetric,
        point: [i32; 3],
    },
    Noise {
        sampler: Arc<DoublePerlinNoiseSampler>,
        xz_scale: f64,
        y_scale: f64,
    },
    ShiftedNoise {
        sampler: Arc<DoublePerlinNoiseSampler>,
        xz_scale: f64,
        y_scale: f64,
        shift_x: Box<Self>,
        shift_y: Box<Self>,
        shift_z: Box<Self>,
    },
    ShiftA(Arc<DoublePerlinNoiseSampler>),
    ShiftB(Arc<DoublePerlinNoiseSampler>),
    Shift(Arc<DoublePerlinNoiseSampler>),
    WeirdScaledSampler {
        input: Box<Self>,
        sampler: Arc<DoublePerlinNoiseSampler>,
        type2: bool,
    },
    Spline {
        coordinate: Box<Self>,
        points: Vec<SplinePoint>,
    },
}

/// Compiled 6-channel climate density router from an overridden or custom `noise_settings.noise_router`.
#[derive(Clone)]
pub struct CompiledClimateRouter {
    pub temperature: CompiledDensityFn,
    pub vegetation: CompiledDensityFn,
    pub continents: CompiledDensityFn,
    pub erosion: CompiledDensityFn,
    pub depth: CompiledDensityFn,
    pub ridges: CompiledDensityFn,
}

impl CompiledClimateRouter {
    /// Compiles the 6 climate channels (`temperature`, `vegetation`, `continents`, `erosion`,
    /// `depth`, `ridges`) from a `noise_settings.noise_router` JSON object.
    #[must_use]
    pub fn compile(
        noise_router: &Value,
        snapshot: &DatapackWorldgenSnapshot,
        seed: u64,
        legacy: bool,
    ) -> Option<Self> {
        let obj = noise_router.as_object()?;
        let has_any = [
            "temperature",
            "vegetation",
            "continents",
            "erosion",
            "depth",
            "ridges",
        ]
        .iter()
        .any(|k| obj.contains_key(*k));
        if !has_any {
            return None;
        }
        let random_deriver = Xoroshiro::from_seed(seed).next_splitter();
        let mut visiting = HashSet::new();
        let mut noise_cache: HashMap<String, Arc<DoublePerlinNoiseSampler>> = HashMap::new();
        let mut compiled_cache: HashMap<String, Arc<CompiledDensityFn>> = HashMap::new();
        let mut compile_channel = |key: &str| {
            obj.get(key).map_or(CompiledDensityFn::Constant(0.0), |v| {
                CompiledDensityFn::compile_inner(
                    v,
                    snapshot,
                    &random_deriver,
                    legacy,
                    &mut visiting,
                    &mut noise_cache,
                    &mut compiled_cache,
                    0,
                )
            })
        };
        Some(Self {
            temperature: compile_channel("temperature"),
            vegetation: compile_channel("vegetation"),
            continents: compile_channel("continents"),
            erosion: compile_channel("erosion"),
            depth: compile_channel("depth"),
            ridges: compile_channel("ridges"),
        })
    }

    /// Samples all 6 climate channels at biome coordinates `(biome_x, biome_y, biome_z)` and
    /// returns the quantized 7D target point `[temp, hum, cont, ero, depth, weird, 0]`.
    #[inline]
    #[must_use]
    pub fn sample_quantized(&self, biome_x: i32, biome_y: i32, biome_z: i32) -> [i64; 7] {
        use crate::biome::multi_noise::to_long;
        let bx = biome_x << 2;
        let by = biome_y << 2;
        let bz = biome_z << 2;
        [
            to_long(self.temperature.sample(bx, by, bz) as f32),
            to_long(self.vegetation.sample(bx, by, bz) as f32),
            to_long(self.continents.sample(bx, by, bz) as f32),
            to_long(self.erosion.sample(bx, by, bz) as f32),
            to_long(self.depth.sample(bx, by, bz) as f32),
            to_long(self.ridges.sample(bx, by, bz) as f32),
            0,
        ]
    }

    /// Pre-evaluates any Y-independent climate channels for column `(biome_x, biome_z)` so
    /// sampling a full vertical column of biome coordinates avoids redundant 2D noise work.
    #[must_use]
    pub fn column_sampler(&self, biome_x: i32, biome_z: i32) -> ColumnClimateSampler<'_> {
        use crate::biome::multi_noise::to_long;
        let bx = biome_x << 2;
        let bz = biome_z << 2;
        let sample_2d = |fn_ref: &CompiledDensityFn| {
            (!fn_ref.depends_on_y()).then(|| to_long(fn_ref.sample(bx, 0, bz) as f32))
        };
        ColumnClimateSampler {
            router: self,
            bx,
            bz,
            temperature_2d: sample_2d(&self.temperature),
            vegetation_2d: sample_2d(&self.vegetation),
            continents_2d: sample_2d(&self.continents),
            erosion_2d: sample_2d(&self.erosion),
            depth_2d: sample_2d(&self.depth),
            ridges_2d: sample_2d(&self.ridges),
        }
    }
}

/// Column-cached climate sampler returned by [`CompiledClimateRouter::column_sampler`].
pub struct ColumnClimateSampler<'a> {
    router: &'a CompiledClimateRouter,
    bx: i32,
    bz: i32,
    temperature_2d: Option<i64>,
    vegetation_2d: Option<i64>,
    continents_2d: Option<i64>,
    erosion_2d: Option<i64>,
    depth_2d: Option<i64>,
    ridges_2d: Option<i64>,
}

impl ColumnClimateSampler<'_> {
    #[inline]
    #[must_use]
    pub fn sample_y(&self, biome_y: i32) -> [i64; 7] {
        use crate::biome::multi_noise::to_long;
        let by = biome_y << 2;
        [
            self.temperature_2d.unwrap_or_else(|| {
                to_long(self.router.temperature.sample(self.bx, by, self.bz) as f32)
            }),
            self.vegetation_2d.unwrap_or_else(|| {
                to_long(self.router.vegetation.sample(self.bx, by, self.bz) as f32)
            }),
            self.continents_2d.unwrap_or_else(|| {
                to_long(self.router.continents.sample(self.bx, by, self.bz) as f32)
            }),
            self.erosion_2d.unwrap_or_else(|| {
                to_long(self.router.erosion.sample(self.bx, by, self.bz) as f32)
            }),
            self.depth_2d
                .unwrap_or_else(|| to_long(self.router.depth.sample(self.bx, by, self.bz) as f32)),
            self.ridges_2d
                .unwrap_or_else(|| to_long(self.router.ridges.sample(self.bx, by, self.bz) as f32)),
            0,
        ]
    }
}

impl CompiledDensityFn {
    /// Compiles a density function JSON expression (resolving named references against
    /// `snapshot.density_functions` and noise parameters against `snapshot.noises` + vanilla).
    #[must_use]
    pub fn compile(
        val: &Value,
        snapshot: &DatapackWorldgenSnapshot,
        random_deriver: &XoroshiroSplitter,
        legacy: bool,
    ) -> Self {
        let mut visiting = HashSet::new();
        let mut noise_cache: HashMap<String, Arc<DoublePerlinNoiseSampler>> = HashMap::new();
        let mut compiled_cache: HashMap<String, Arc<Self>> = HashMap::new();
        Self::compile_inner(
            val,
            snapshot,
            random_deriver,
            legacy,
            &mut visiting,
            &mut noise_cache,
            &mut compiled_cache,
            0,
        )
    }

    fn resolve_noise(
        noise_id: &str,
        snapshot: &DatapackWorldgenSnapshot,
        random_deriver: &XoroshiroSplitter,
        legacy: bool,
        cache: &mut HashMap<String, Arc<DoublePerlinNoiseSampler>>,
    ) -> Arc<DoublePerlinNoiseSampler> {
        let norm = normalize_id(noise_id);
        if let Some(existing) = cache.get(&norm) {
            return Arc::clone(existing);
        }
        let mut rng = random_deriver.split_string(&norm);
        let sampler = if let Some(custom) = snapshot.get_noise_params(&norm) {
            DoublePerlinNoiseSampler::new(&mut rng, custom.first_octave, &custom.amplitudes, legacy)
        } else if let Some(vanilla) =
            DoublePerlinNoiseParameters::id_to_parameters(&norm).or_else(|| {
                let stripped = norm.strip_prefix("minecraft:").unwrap_or(&norm);
                DoublePerlinNoiseParameters::id_to_parameters(stripped)
            })
        {
            DoublePerlinNoiseSampler::from_params(&mut rng, vanilla, legacy)
        } else {
            DoublePerlinNoiseSampler::new(&mut rng, -5, &[1.0], legacy)
        };
        let arc = Arc::new(sampler);
        cache.insert(norm, Arc::clone(&arc));
        arc
    }

    fn parse_axis(val: Option<&Value>) -> GradientAxis {
        match val.and_then(Value::as_str) {
            Some("x" | "X") => GradientAxis::X,
            Some("z" | "Z") => GradientAxis::Z,
            _ => GradientAxis::Y,
        }
    }

    #[allow(clippy::too_many_lines, clippy::too_many_arguments)]
    fn compile_inner(
        val: &Value,
        snapshot: &DatapackWorldgenSnapshot,
        random_deriver: &XoroshiroSplitter,
        legacy: bool,
        visiting: &mut HashSet<String>,
        noise_cache: &mut HashMap<String, Arc<DoublePerlinNoiseSampler>>,
        compiled_cache: &mut HashMap<String, Arc<Self>>,
        depth: usize,
    ) -> Self {
        if depth > 64 {
            return Self::Constant(0.0);
        }
        if let Some(num) = val.as_f64() {
            return Self::Constant(num);
        }
        if let Some(ref_id) = val.as_str() {
            let norm = normalize_id(ref_id);
            if let Some(cached) = compiled_cache.get(&norm) {
                return Self::Ref(Arc::clone(cached));
            }
            if visiting.insert(norm.clone()) {
                let compiled =
                    snapshot
                        .get_density_function(&norm)
                        .map_or(Self::Constant(0.0), |target| {
                            Self::compile_inner(
                                target,
                                snapshot,
                                random_deriver,
                                legacy,
                                visiting,
                                noise_cache,
                                compiled_cache,
                                depth + 1,
                            )
                        });
                visiting.remove(&norm);
                let arc = Arc::new(compiled);
                compiled_cache.insert(norm, Arc::clone(&arc));
                return Self::Ref(arc);
            }
            return Self::Constant(0.0);
        }

        let Some(obj) = val.as_object() else {
            return Self::Constant(0.0);
        };
        let kind = obj
            .get("type")
            .and_then(Value::as_str)
            .map_or("", |s| s.strip_prefix("minecraft:").unwrap_or(s));

        let compile_any =
            |keys: &[&str],
             visiting: &mut HashSet<String>,
             noise_cache: &mut HashMap<String, Arc<DoublePerlinNoiseSampler>>,
             compiled_cache: &mut HashMap<String, Arc<Self>>| {
                keys.iter()
                    .find_map(|k| obj.get(*k))
                    .map_or(Self::Constant(0.0), |v| {
                        Self::compile_inner(
                            v,
                            snapshot,
                            random_deriver,
                            legacy,
                            visiting,
                            noise_cache,
                            compiled_cache,
                            depth + 1,
                        )
                    })
            };

        match kind {
            "constant" => Self::Constant(
                obj.get("argument")
                    .or_else(|| obj.get("value"))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
            ),
            "y_clamped_gradient" => Self::YClampedGradient {
                from_y: obj.get("from_y").and_then(Value::as_f64).unwrap_or(-64.0),
                to_y: obj.get("to_y").and_then(Value::as_f64).unwrap_or(320.0),
                from_value: obj.get("from_value").and_then(Value::as_f64).unwrap_or(1.0),
                to_value: obj.get("to_value").and_then(Value::as_f64).unwrap_or(-1.0),
            },
            "gradient" => Self::AxisGradient {
                axis: Self::parse_axis(obj.get("axis")),
                from_coord: obj
                    .get("from_coordinate")
                    .and_then(Value::as_i64)
                    .unwrap_or(-64) as i32,
                to_coord: obj
                    .get("to_coordinate")
                    .and_then(Value::as_i64)
                    .unwrap_or(320) as i32,
                from_value: obj.get("from_value").and_then(Value::as_f64).unwrap_or(0.0),
                to_value: obj.get("to_value").and_then(Value::as_f64).unwrap_or(1.0),
                tiling: match obj.get("tiling").and_then(Value::as_str) {
                    Some("repeat") => GradientTiling::Repeat,
                    Some("mirrored_repeat") => GradientTiling::MirroredRepeat,
                    _ => GradientTiling::ClampToEdge,
                },
            },
            "add" => {
                let a = compile_any(
                    &["left", "argument1"],
                    visiting,
                    noise_cache,
                    compiled_cache,
                );
                let b = compile_any(
                    &["right", "argument2"],
                    visiting,
                    noise_cache,
                    compiled_cache,
                );
                match (a, b) {
                    (Self::Constant(x), Self::Constant(y)) => Self::Constant(x + y),
                    (Self::Constant(0.0), other) | (other, Self::Constant(0.0)) => other,
                    (a, b) => Self::Add(Box::new(a), Box::new(b)),
                }
            }
            "sub" => {
                let a = compile_any(
                    &["left", "argument1"],
                    visiting,
                    noise_cache,
                    compiled_cache,
                );
                let b = compile_any(
                    &["right", "argument2"],
                    visiting,
                    noise_cache,
                    compiled_cache,
                );
                match (a, b) {
                    (Self::Constant(x), Self::Constant(y)) => Self::Constant(x - y),
                    (other, Self::Constant(0.0)) => other,
                    (a, b) => Self::Sub(Box::new(a), Box::new(b)),
                }
            }
            "mul" => {
                let a = compile_any(
                    &["left", "argument1"],
                    visiting,
                    noise_cache,
                    compiled_cache,
                );
                let b = compile_any(
                    &["right", "argument2"],
                    visiting,
                    noise_cache,
                    compiled_cache,
                );
                match (a, b) {
                    (Self::Constant(x), Self::Constant(y)) => Self::Constant(x * y),
                    (Self::Constant(0.0), _) | (_, Self::Constant(0.0)) => Self::Constant(0.0),
                    (Self::Constant(x), other) if (x - 1.0).abs() < 1e-12 => other,
                    (other, Self::Constant(y)) if (y - 1.0).abs() < 1e-12 => other,
                    (a, b) => Self::Mul(Box::new(a), Box::new(b)),
                }
            }
            "div" => {
                let a = compile_any(
                    &["left", "argument1"],
                    visiting,
                    noise_cache,
                    compiled_cache,
                );
                let b = compile_any(
                    &["right", "argument2"],
                    visiting,
                    noise_cache,
                    compiled_cache,
                );
                match (a, b) {
                    (Self::Constant(x), Self::Constant(y)) => {
                        Self::Constant(if y.abs() < 1e-12 { 0.0 } else { x / y })
                    }
                    (a, b) => Self::Div(Box::new(a), Box::new(b)),
                }
            }
            "min" => {
                let a = compile_any(
                    &["left", "argument1"],
                    visiting,
                    noise_cache,
                    compiled_cache,
                );
                let b = compile_any(
                    &["right", "argument2"],
                    visiting,
                    noise_cache,
                    compiled_cache,
                );
                Self::Min(Box::new(a), Box::new(b))
            }
            "max" => {
                let a = compile_any(
                    &["left", "argument1"],
                    visiting,
                    noise_cache,
                    compiled_cache,
                );
                let b = compile_any(
                    &["right", "argument2"],
                    visiting,
                    noise_cache,
                    compiled_cache,
                );
                Self::Max(Box::new(a), Box::new(b))
            }
            "lerp" => {
                let alpha = compile_any(&["alpha"], visiting, noise_cache, compiled_cache);
                let first = compile_any(&["first"], visiting, noise_cache, compiled_cache);
                let second = compile_any(&["second"], visiting, noise_cache, compiled_cache);
                match alpha {
                    Self::Constant(0.0) => first,
                    Self::Constant(a) if (a - 1.0).abs() < 1e-12 => second,
                    alpha => Self::Lerp {
                        alpha: Box::new(alpha),
                        first: Box::new(first),
                        second: Box::new(second),
                    },
                }
            }
            "abs" => Self::Abs(Box::new(compile_any(
                &["input", "argument"],
                visiting,
                noise_cache,
                compiled_cache,
            ))),
            "square" => Self::Square(Box::new(compile_any(
                &["input", "argument"],
                visiting,
                noise_cache,
                compiled_cache,
            ))),
            "cube" => Self::Cube(Box::new(compile_any(
                &["input", "argument"],
                visiting,
                noise_cache,
                compiled_cache,
            ))),
            "half_negative" => Self::HalfNegative(Box::new(compile_any(
                &["input", "argument"],
                visiting,
                noise_cache,
                compiled_cache,
            ))),
            "quarter_negative" => Self::QuarterNegative(Box::new(compile_any(
                &["input", "argument"],
                visiting,
                noise_cache,
                compiled_cache,
            ))),
            "squeeze" => Self::Squeeze(Box::new(compile_any(
                &["input", "argument"],
                visiting,
                noise_cache,
                compiled_cache,
            ))),
            "invert" | "reciprocal" => Self::Invert(Box::new(compile_any(
                &["input", "argument"],
                visiting,
                noise_cache,
                compiled_cache,
            ))),
            "clamp" => Self::Clamp {
                input: Box::new(compile_any(
                    &["input", "argument"],
                    visiting,
                    noise_cache,
                    compiled_cache,
                )),
                min: obj.get("min").and_then(Value::as_f64).unwrap_or(-1.0),
                max: obj.get("max").and_then(Value::as_f64).unwrap_or(1.0),
            },
            "range_choice" => {
                let input = compile_any(&["input"], visiting, noise_cache, compiled_cache);
                let when_in_range =
                    compile_any(&["when_in_range"], visiting, noise_cache, compiled_cache);
                let when_out_of_range = compile_any(
                    &["when_out_of_range"],
                    visiting,
                    noise_cache,
                    compiled_cache,
                );
                Self::RangeChoice {
                    input: Box::new(input),
                    min_inclusive: obj
                        .get("min_inclusive")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                    max_exclusive: obj
                        .get("max_exclusive")
                        .and_then(Value::as_f64)
                        .unwrap_or(1.0),
                    when_in_range: Box::new(when_in_range),
                    when_out_of_range: Box::new(when_out_of_range),
                }
            }
            "interval_select" => {
                let input = compile_any(&["input"], visiting, noise_cache, compiled_cache);
                let thresholds = obj
                    .get("thresholds")
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(Value::as_f64).collect())
                    .unwrap_or_default();
                let functions = obj
                    .get("functions")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .map(|f| {
                                Self::compile_inner(
                                    f,
                                    snapshot,
                                    random_deriver,
                                    legacy,
                                    visiting,
                                    noise_cache,
                                    compiled_cache,
                                    depth + 1,
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Self::IntervalSelect {
                    input: Box::new(input),
                    thresholds,
                    functions,
                }
            }
            "slice" => Self::Slice {
                axis: Self::parse_axis(obj.get("axis")),
                coordinate: obj.get("coordinate").and_then(Value::as_i64).unwrap_or(0) as i32,
                input: Box::new(compile_any(
                    &["input", "argument"],
                    visiting,
                    noise_cache,
                    compiled_cache,
                )),
            },
            "distance_to_point" => {
                let metric = match obj.get("metric").and_then(Value::as_str) {
                    Some("euclidean_squared") => PointDistanceMetric::EuclideanSquared,
                    Some("manhattan") => PointDistanceMetric::Manhattan,
                    Some("chebyshev") => PointDistanceMetric::Chebyshev,
                    _ => PointDistanceMetric::Euclidean,
                };
                let point = obj
                    .get("point")
                    .and_then(Value::as_array)
                    .filter(|arr| arr.len() >= 3)
                    .map_or([0, 0, 0], |arr| {
                        [
                            arr[0].as_i64().unwrap_or(0) as i32,
                            arr[1].as_i64().unwrap_or(0) as i32,
                            arr[2].as_i64().unwrap_or(0) as i32,
                        ]
                    });
                Self::DistanceToPoint { metric, point }
            }
            "noise" => {
                let noise_id = obj
                    .get("noise")
                    .and_then(Value::as_str)
                    .unwrap_or("minecraft:surface");
                let sampler =
                    Self::resolve_noise(noise_id, snapshot, random_deriver, legacy, noise_cache);
                let xz_scale = obj.get("xz_scale").and_then(Value::as_f64).unwrap_or(1.0);
                let y_scale = obj.get("y_scale").and_then(Value::as_f64).unwrap_or(1.0);
                if obj.contains_key("shift_x")
                    || obj.contains_key("shift_y")
                    || obj.contains_key("shift_z")
                {
                    let shift_x = compile_any(&["shift_x"], visiting, noise_cache, compiled_cache);
                    let shift_y = compile_any(&["shift_y"], visiting, noise_cache, compiled_cache);
                    let shift_z = compile_any(&["shift_z"], visiting, noise_cache, compiled_cache);
                    Self::ShiftedNoise {
                        sampler,
                        xz_scale,
                        y_scale,
                        shift_x: Box::new(shift_x),
                        shift_y: Box::new(shift_y),
                        shift_z: Box::new(shift_z),
                    }
                } else {
                    Self::Noise {
                        sampler,
                        xz_scale,
                        y_scale,
                    }
                }
            }
            "shifted_noise" => {
                let noise_id = obj
                    .get("noise")
                    .and_then(Value::as_str)
                    .unwrap_or("minecraft:surface");
                let sampler =
                    Self::resolve_noise(noise_id, snapshot, random_deriver, legacy, noise_cache);
                let shift_x = compile_any(&["shift_x"], visiting, noise_cache, compiled_cache);
                let shift_y = compile_any(&["shift_y"], visiting, noise_cache, compiled_cache);
                let shift_z = compile_any(&["shift_z"], visiting, noise_cache, compiled_cache);
                Self::ShiftedNoise {
                    sampler,
                    xz_scale: obj.get("xz_scale").and_then(Value::as_f64).unwrap_or(1.0),
                    y_scale: obj.get("y_scale").and_then(Value::as_f64).unwrap_or(1.0),
                    shift_x: Box::new(shift_x),
                    shift_y: Box::new(shift_y),
                    shift_z: Box::new(shift_z),
                }
            }
            "shift_a" => {
                let noise_id = obj
                    .get("noise")
                    .or_else(|| obj.get("argument"))
                    .and_then(Value::as_str)
                    .unwrap_or("minecraft:offset");
                Self::ShiftA(Self::resolve_noise(
                    noise_id,
                    snapshot,
                    random_deriver,
                    legacy,
                    noise_cache,
                ))
            }
            "shift_b" => {
                let noise_id = obj
                    .get("noise")
                    .or_else(|| obj.get("argument"))
                    .and_then(Value::as_str)
                    .unwrap_or("minecraft:offset");
                Self::ShiftB(Self::resolve_noise(
                    noise_id,
                    snapshot,
                    random_deriver,
                    legacy,
                    noise_cache,
                ))
            }
            "shift" => {
                let noise_id = obj
                    .get("noise")
                    .or_else(|| obj.get("argument"))
                    .and_then(Value::as_str)
                    .unwrap_or("minecraft:offset");
                Self::Shift(Self::resolve_noise(
                    noise_id,
                    snapshot,
                    random_deriver,
                    legacy,
                    noise_cache,
                ))
            }
            "weird_scaled_sampler" => {
                let noise_id = obj
                    .get("noise")
                    .and_then(Value::as_str)
                    .unwrap_or("minecraft:spaghetti_2d");
                let sampler =
                    Self::resolve_noise(noise_id, snapshot, random_deriver, legacy, noise_cache);
                let type2 = obj
                    .get("rarity_value_mapper")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s == "type_2");
                let input = compile_any(&["input"], visiting, noise_cache, compiled_cache);
                Self::WeirdScaledSampler {
                    input: Box::new(input),
                    sampler,
                    type2,
                }
            }
            "spline" => obj.get("spline").map_or(Self::Constant(0.0), |spline_obj| {
                Self::compile_spline(
                    spline_obj,
                    snapshot,
                    random_deriver,
                    legacy,
                    visiting,
                    noise_cache,
                    compiled_cache,
                    depth + 1,
                )
            }),
            "old_blended_noise" => {
                let sampler = Self::resolve_noise(
                    "minecraft:surface",
                    snapshot,
                    random_deriver,
                    legacy,
                    noise_cache,
                );
                let xz_scale = obj.get("xz_scale").and_then(Value::as_f64).unwrap_or(0.25)
                    / obj
                        .get("xz_factor")
                        .and_then(Value::as_f64)
                        .unwrap_or(80.0)
                        .max(0.001);
                let y_scale = obj.get("y_scale").and_then(Value::as_f64).unwrap_or(0.125)
                    / obj
                        .get("y_factor")
                        .and_then(Value::as_f64)
                        .unwrap_or(160.0)
                        .max(0.001);
                Self::Noise {
                    sampler,
                    xz_scale,
                    y_scale,
                }
            }
            "cache" | "upscale" | "cache_2d" | "cache_once" | "flat_cache" | "interpolated"
            | "blend_density" | "cache_all_in_cell" | "beardifier" => compile_any(
                &["input", "argument"],
                visiting,
                noise_cache,
                compiled_cache,
            ),
            "blend_alpha" => Self::Constant(1.0),
            _ => Self::Constant(0.0),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn compile_spline(
        val: &Value,
        snapshot: &DatapackWorldgenSnapshot,
        random_deriver: &XoroshiroSplitter,
        legacy: bool,
        visiting: &mut HashSet<String>,
        noise_cache: &mut HashMap<String, Arc<DoublePerlinNoiseSampler>>,
        compiled_cache: &mut HashMap<String, Arc<Self>>,
        depth: usize,
    ) -> Self {
        if let Some(num) = val.as_f64() {
            return Self::Constant(num);
        }
        let Some(obj) = val.as_object() else {
            return Self::Constant(0.0);
        };
        let coordinate = obj.get("coordinate").map_or(Self::Constant(0.0), |c| {
            Self::compile_inner(
                c,
                snapshot,
                random_deriver,
                legacy,
                visiting,
                noise_cache,
                compiled_cache,
                depth + 1,
            )
        });
        let mut points = Vec::new();
        if let Some(arr) = obj.get("points").and_then(Value::as_array) {
            for pt in arr {
                let Some(location) = pt.get("location").and_then(Value::as_f64) else {
                    continue;
                };
                let value = pt.get("value").map_or(Self::Constant(0.0), |v| {
                    Self::compile_spline(
                        v,
                        snapshot,
                        random_deriver,
                        legacy,
                        visiting,
                        noise_cache,
                        compiled_cache,
                        depth + 1,
                    )
                });
                let derivative = pt.get("derivative").and_then(Value::as_f64).unwrap_or(0.0);
                points.push(SplinePoint {
                    location,
                    value: Box::new(value),
                    derivative,
                });
            }
        }
        if points.is_empty() {
            return Self::Constant(0.0);
        }
        Self::Spline {
            coordinate: Box::new(coordinate),
            points,
        }
    }

    /// Returns `true` if evaluating this density function can depend on the `y` coordinate.
    #[must_use]
    pub fn depends_on_y(&self) -> bool {
        match self {
            Self::Constant(_) | Self::ShiftA(_) | Self::ShiftB(_) => false,
            Self::Ref(inner) => inner.depends_on_y(),
            Self::YClampedGradient { .. } | Self::Shift(_) | Self::DistanceToPoint { .. } => true,
            Self::AxisGradient { axis, .. } => matches!(axis, GradientAxis::Y),
            Self::Slice { axis, input, .. } => {
                !matches!(axis, GradientAxis::Y) && input.depends_on_y()
            }
            Self::Noise { y_scale, .. } => *y_scale != 0.0,
            Self::ShiftedNoise {
                y_scale,
                shift_x,
                shift_y,
                shift_z,
                ..
            } => {
                *y_scale != 0.0
                    || shift_x.depends_on_y()
                    || shift_y.depends_on_y()
                    || shift_z.depends_on_y()
            }
            Self::Add(a, b)
            | Self::Sub(a, b)
            | Self::Mul(a, b)
            | Self::Div(a, b)
            | Self::Min(a, b)
            | Self::Max(a, b) => a.depends_on_y() || b.depends_on_y(),
            Self::Lerp {
                alpha,
                first,
                second,
            } => alpha.depends_on_y() || first.depends_on_y() || second.depends_on_y(),
            Self::Abs(a)
            | Self::Square(a)
            | Self::Cube(a)
            | Self::HalfNegative(a)
            | Self::QuarterNegative(a)
            | Self::Squeeze(a)
            | Self::Invert(a)
            | Self::Clamp { input: a, .. }
            | Self::WeirdScaledSampler { input: a, .. } => a.depends_on_y(),
            Self::RangeChoice {
                input,
                when_in_range,
                when_out_of_range,
                ..
            } => {
                input.depends_on_y()
                    || when_in_range.depends_on_y()
                    || when_out_of_range.depends_on_y()
            }
            Self::IntervalSelect {
                input, functions, ..
            } => input.depends_on_y() || functions.iter().any(Self::depends_on_y),
            Self::Spline { coordinate, points } => {
                coordinate.depends_on_y() || points.iter().any(|p| p.value.depends_on_y())
            }
        }
    }

    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn sample(&self, x: i32, y: i32, z: i32) -> f64 {
        match self {
            Self::Constant(v) => *v,
            Self::Ref(inner) => inner.sample(x, y, z),
            Self::YClampedGradient {
                from_y,
                to_y,
                from_value,
                to_value,
            } => {
                let yf = f64::from(y);
                if yf <= *from_y {
                    *from_value
                } else if yf >= *to_y {
                    *to_value
                } else {
                    let t = (yf - *from_y) / (*to_y - *from_y);
                    from_value + t * (to_value - from_value)
                }
            }
            Self::AxisGradient {
                axis,
                from_coord,
                to_coord,
                from_value,
                to_value,
                tiling,
            } => {
                let coord = match axis {
                    GradientAxis::X => x,
                    GradientAxis::Y => y,
                    GradientAxis::Z => z,
                };
                let range = to_coord - from_coord;
                if range == 0 {
                    return *from_value;
                }
                let factor = (to_value - from_value) / f64::from(range);
                match tiling {
                    GradientTiling::ClampToEdge => {
                        let min_c = (*from_coord).min(*to_coord);
                        let max_c = (*from_coord).max(*to_coord);
                        let rel = coord.clamp(min_c, max_c) - from_coord;
                        from_value + f64::from(rel) * factor
                    }
                    GradientTiling::Repeat => {
                        let rel = (coord - from_coord).rem_euclid(range);
                        from_value + f64::from(rel) * factor
                    }
                    GradientTiling::MirroredRepeat => {
                        let rel = coord - from_coord;
                        let tile_index = rel.div_euclid(range);
                        let local = rel - tile_index * range;
                        if (tile_index & 1) == 0 {
                            from_value + f64::from(local) * factor
                        } else {
                            from_value + f64::from(range - local) * factor
                        }
                    }
                }
            }
            Self::Add(a, b) => a.sample(x, y, z) + b.sample(x, y, z),
            Self::Sub(a, b) => a.sample(x, y, z) - b.sample(x, y, z),
            Self::Mul(a, b) => {
                let lhs = a.sample(x, y, z);
                if lhs == 0.0 {
                    0.0
                } else {
                    lhs * b.sample(x, y, z)
                }
            }
            Self::Div(a, b) => {
                let rhs = b.sample(x, y, z);
                if rhs.abs() < 1e-12 {
                    0.0
                } else {
                    a.sample(x, y, z) / rhs
                }
            }
            Self::Min(a, b) => a.sample(x, y, z).min(b.sample(x, y, z)),
            Self::Max(a, b) => a.sample(x, y, z).max(b.sample(x, y, z)),
            Self::Lerp {
                alpha,
                first,
                second,
            } => {
                let a = alpha.sample(x, y, z);
                if a == 0.0 {
                    first.sample(x, y, z)
                } else if (a - 1.0).abs() < 1e-12 {
                    second.sample(x, y, z)
                } else {
                    let f = first.sample(x, y, z);
                    let s = second.sample(x, y, z);
                    f + a * (s - f)
                }
            }
            Self::Abs(a) => a.sample(x, y, z).abs(),
            Self::Square(a) => {
                let v = a.sample(x, y, z);
                v * v
            }
            Self::Cube(a) => {
                let v = a.sample(x, y, z);
                v * v * v
            }
            Self::HalfNegative(a) => {
                let v = a.sample(x, y, z);
                if v > 0.0 { v } else { v * 0.5 }
            }
            Self::QuarterNegative(a) => {
                let v = a.sample(x, y, z);
                if v > 0.0 { v } else { v * 0.25 }
            }
            Self::Squeeze(a) => {
                let v = a.sample(x, y, z).clamp(-1.0, 1.0);
                v / 2.0 - v * v * v / 24.0
            }
            Self::Invert(a) => {
                let v = a.sample(x, y, z);
                if v.abs() < 1e-6 { 0.0 } else { 1.0 / v }
            }
            Self::Clamp { input, min, max } => input.sample(x, y, z).clamp(*min, *max),
            Self::RangeChoice {
                input,
                min_inclusive,
                max_exclusive,
                when_in_range,
                when_out_of_range,
            } => {
                let v = input.sample(x, y, z);
                if v >= *min_inclusive && v < *max_exclusive {
                    when_in_range.sample(x, y, z)
                } else {
                    when_out_of_range.sample(x, y, z)
                }
            }
            Self::IntervalSelect {
                input,
                thresholds,
                functions,
            } => {
                if functions.is_empty() {
                    return 0.0;
                }
                let v = input.sample(x, y, z);
                let idx = thresholds
                    .iter()
                    .position(|&t| v < t)
                    .unwrap_or(thresholds.len())
                    .min(functions.len() - 1);
                functions[idx].sample(x, y, z)
            }
            Self::Slice {
                axis,
                coordinate,
                input,
            } => match axis {
                GradientAxis::X => input.sample(*coordinate, y, z),
                GradientAxis::Y => input.sample(x, *coordinate, z),
                GradientAxis::Z => input.sample(x, y, *coordinate),
            },
            Self::DistanceToPoint { metric, point } => {
                let dx = f64::from(x - point[0]);
                let dy = f64::from(y - point[1]);
                let dz = f64::from(z - point[2]);
                match metric {
                    PointDistanceMetric::Euclidean => (dx * dx + dy * dy + dz * dz).sqrt(),
                    PointDistanceMetric::EuclideanSquared => dx * dx + dy * dy + dz * dz,
                    PointDistanceMetric::Manhattan => dx.abs() + dy.abs() + dz.abs(),
                    PointDistanceMetric::Chebyshev => dx.abs().max(dy.abs()).max(dz.abs()),
                }
            }
            Self::Noise {
                sampler,
                xz_scale,
                y_scale,
            } => f64::from(sampler.sample(
                f64::from(x) * *xz_scale,
                f64::from(y) * *y_scale,
                f64::from(z) * *xz_scale,
            )),
            Self::ShiftedNoise {
                sampler,
                xz_scale,
                y_scale,
                shift_x,
                shift_y,
                shift_z,
            } => {
                let sx = f64::from(x) * *xz_scale + shift_x.sample(x, y, z);
                let sy = f64::from(y) * *y_scale + shift_y.sample(x, y, z);
                let sz = f64::from(z) * *xz_scale + shift_z.sample(x, y, z);
                f64::from(sampler.sample(sx, sy, sz))
            }
            Self::ShiftA(sampler) => {
                f64::from(sampler.sample(f64::from(x) * 0.25, 0.0, f64::from(z) * 0.25)) * 4.0
            }
            Self::ShiftB(sampler) => {
                f64::from(sampler.sample(f64::from(z) * 0.25, f64::from(x) * 0.25, 0.0)) * 4.0
            }
            Self::Shift(sampler) => {
                f64::from(sampler.sample(
                    f64::from(x) * 0.25,
                    f64::from(y) * 0.25,
                    f64::from(z) * 0.25,
                )) * 4.0
            }
            Self::WeirdScaledSampler {
                input,
                sampler,
                type2,
            } => {
                let v = input.sample(x, y, z);
                let rarity = if *type2 {
                    if v < -0.75 {
                        0.5
                    } else if v < -0.5 {
                        0.75
                    } else if v < 0.5 {
                        1.0
                    } else if v < 0.75 {
                        2.0
                    } else {
                        3.0
                    }
                } else if v < -0.5 {
                    0.75
                } else if v < 0.0 {
                    1.0
                } else if v < 0.5 {
                    1.5
                } else {
                    2.0
                };
                rarity
                    * f64::from(sampler.sample(
                        f64::from(x) / rarity,
                        f64::from(y) / rarity,
                        f64::from(z) / rarity,
                    ))
                    .abs()
            }
            Self::Spline { coordinate, points } => {
                let c = coordinate.sample(x, y, z);
                if points.len() == 1 || c <= points[0].location {
                    let p0 = &points[0];
                    let y0 = p0.value.sample(x, y, z);
                    return if p0.derivative == 0.0 {
                        y0
                    } else {
                        p0.derivative * (c - p0.location) + y0
                    };
                }
                let last = &points[points.len() - 1];
                if c >= last.location {
                    let yl = last.value.sample(x, y, z);
                    return if last.derivative == 0.0 {
                        yl
                    } else {
                        last.derivative * (c - last.location) + yl
                    };
                }
                let idx = points
                    .partition_point(|pt| pt.location < c)
                    .saturating_sub(1);
                let p0 = &points[idx];
                let p1 = &points[idx + 1];
                let dx = p1.location - p0.location;
                if dx.abs() < 1e-9 {
                    return p0.value.sample(x, y, z);
                }
                let t = (c - p0.location) / dx;
                let y0 = p0.value.sample(x, y, z);
                let y1 = p1.value.sample(x, y, z);
                let h00 = (2.0 * t - 3.0) * t * t + 1.0;
                let h10 = ((t - 2.0) * t + 1.0) * t;
                let h01 = (-2.0 * t + 3.0) * t * t;
                let h11 = (t - 1.0) * t * t;
                h00 * y0 + h10 * dx * p0.derivative + h01 * y1 + h11 * dx * p1.derivative
            }
        }
    }
}

// ============================================================================
// Compiled Datapack Surface Rule Evaluator
// ============================================================================

/// Compiled AST for datapack `surface_rule` (`MaterialRule`) JSON.
#[derive(Clone)]
pub enum CompiledSurfaceRule {
    Sequence(Vec<Self>),
    Block(&'static BlockState),
    Condition {
        if_true: CompiledSurfaceCondition,
        then_run: Box<Self>,
    },
    Bandlands,
}

#[derive(Clone)]
pub enum CompiledSurfaceCondition {
    Biome(FxHashSet<u8>),
    AbovePreliminarySurface,
    YAbove {
        anchor: VerticalAnchor,
        surface_depth_multiplier: i32,
        add_stone_depth: bool,
    },
    StoneDepth {
        offset: i32,
        add_surface_depth: bool,
        secondary_depth_range: i32,
        is_floor: bool,
    },
    Water {
        offset: i32,
        surface_depth_multiplier: i32,
        add_stone_depth: bool,
    },
    NoiseThreshold {
        sampler: Arc<DoublePerlinNoiseSampler>,
        min_threshold: f64,
        max_threshold: f64,
    },
    VerticalGradient {
        random_name: String,
        true_at_and_below: VerticalAnchor,
        false_at_and_above: VerticalAnchor,
    },
    Steep,
    Hole,
    Temperature,
    Not(Box<Self>),
    AlwaysFalse,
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

pub struct SurfaceEvalCtx<'a> {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub min_y: i32,
    pub height: i32,
    pub biome_id: u8,
    pub stone_depth_above: i32,
    pub stone_depth_below: i32,
    pub surface_depth: i32,
    pub secondary_depth: f32,
    pub fluid_height: i32,
    pub preliminary_surface_y: i32,
    pub is_steep: bool,
    pub snapshot: &'a DatapackWorldgenSnapshot,
    pub random_deriver: &'a XoroshiroSplitter,
}

impl CompiledSurfaceRule {
    #[must_use]
    pub fn compile(
        val: &Value,
        snapshot: &DatapackWorldgenSnapshot,
        random_deriver: &XoroshiroSplitter,
        legacy: bool,
    ) -> Option<Self> {
        let mut noise_cache = HashMap::new();
        Self::compile_inner(val, snapshot, random_deriver, legacy, &mut noise_cache, 0)
    }

    fn compile_inner(
        val: &Value,
        snapshot: &DatapackWorldgenSnapshot,
        random_deriver: &XoroshiroSplitter,
        legacy: bool,
        noise_cache: &mut HashMap<String, Arc<DoublePerlinNoiseSampler>>,
        depth: usize,
    ) -> Option<Self> {
        if depth > 64 {
            return None;
        }
        // JE 26.4 `worldgen/material_rule` string reference (e.g. `"terralith:preliminary_surface"`).
        if let Some(ref_id) = val.as_str() {
            let referenced = snapshot.get_material_rule(ref_id)?;
            return Self::compile_inner(
                referenced,
                snapshot,
                random_deriver,
                legacy,
                noise_cache,
                depth + 1,
            );
        }
        let obj = val.as_object()?;
        let kind = obj
            .get("type")
            .and_then(Value::as_str)?
            .strip_prefix("minecraft:")
            .unwrap_or_else(|| obj.get("type").and_then(Value::as_str).unwrap_or(""));
        match kind {
            "reference" => {
                let ref_id = obj
                    .get("rule")
                    .or_else(|| obj.get("material_rule"))
                    .and_then(Value::as_str)?;
                let referenced = snapshot.get_material_rule(ref_id)?;
                Self::compile_inner(
                    referenced,
                    snapshot,
                    random_deriver,
                    legacy,
                    noise_cache,
                    depth + 1,
                )
            }
            "sequence" => {
                let rules: Vec<Self> = obj
                    .get("sequence")?
                    .as_array()?
                    .iter()
                    .filter_map(|r| {
                        Self::compile_inner(
                            r,
                            snapshot,
                            random_deriver,
                            legacy,
                            noise_cache,
                            depth + 1,
                        )
                    })
                    .collect();
                Some(Self::Sequence(rules))
            }
            "block" => {
                let state = parse_block_state_json(obj.get("result_state")?)?;
                Some(Self::Block(state))
            }
            "condition" => {
                let if_true = compile_surface_condition(
                    obj.get("if_true")?,
                    snapshot,
                    random_deriver,
                    legacy,
                    noise_cache,
                    depth + 1,
                );
                let then_run = Self::compile_inner(
                    obj.get("then_run")?,
                    snapshot,
                    random_deriver,
                    legacy,
                    noise_cache,
                    depth + 1,
                )?;
                Some(Self::Condition {
                    if_true,
                    then_run: Box::new(then_run),
                })
            }
            "bandlands" => Some(Self::Bandlands),
            _ => None,
        }
    }

    #[must_use]
    pub fn try_apply(&self, ctx: &SurfaceEvalCtx<'_>) -> Option<&'static BlockState> {
        match self {
            Self::Sequence(rules) => {
                for rule in rules {
                    if let Some(state) = rule.try_apply(ctx) {
                        return Some(state);
                    }
                }
                None
            }
            Self::Block(state) => Some(*state),
            Self::Condition { if_true, then_run } => {
                if if_true.test(ctx) {
                    then_run.try_apply(ctx)
                } else {
                    None
                }
            }
            Self::Bandlands => {
                // Simplified vanilla terracotta stratification band.
                const BANDS: [&Block; 8] = [
                    &Block::TERRACOTTA,
                    &Block::ORANGE_TERRACOTTA,
                    &Block::YELLOW_TERRACOTTA,
                    &Block::TERRACOTTA,
                    &Block::WHITE_TERRACOTTA,
                    &Block::LIGHT_GRAY_TERRACOTTA,
                    &Block::RED_TERRACOTTA,
                    &Block::BROWN_TERRACOTTA,
                ];
                let idx =
                    (ctx.y + (ctx.x >> 4) + (ctx.z >> 4)).rem_euclid(BANDS.len() as i32) as usize;
                Some(BANDS[idx].default_state)
            }
        }
    }
}

#[allow(clippy::too_many_lines)]
fn compile_surface_condition(
    val: &Value,
    snapshot: &DatapackWorldgenSnapshot,
    random_deriver: &XoroshiroSplitter,
    legacy: bool,
    noise_cache: &mut HashMap<String, Arc<DoublePerlinNoiseSampler>>,
    depth: usize,
) -> CompiledSurfaceCondition {
    if depth > 64 {
        return CompiledSurfaceCondition::AlwaysFalse;
    }
    // JE 26.4 material condition shorthands (e.g. `"minecraft:on_floor"`).
    if let Some(shorthand) = val.as_str() {
        let clean = shorthand.strip_prefix("minecraft:").unwrap_or(shorthand);
        return match clean {
            "on_floor" => CompiledSurfaceCondition::StoneDepth {
                offset: 0,
                add_surface_depth: false,
                secondary_depth_range: 0,
                is_floor: true,
            },
            "under_floor" => CompiledSurfaceCondition::StoneDepth {
                offset: 0,
                add_surface_depth: true,
                secondary_depth_range: 0,
                is_floor: true,
            },
            "deep_under_floor" => CompiledSurfaceCondition::StoneDepth {
                offset: 0,
                add_surface_depth: true,
                secondary_depth_range: 6,
                is_floor: true,
            },
            "very_deep_under_floor" => CompiledSurfaceCondition::StoneDepth {
                offset: 0,
                add_surface_depth: true,
                secondary_depth_range: 30,
                is_floor: true,
            },
            "on_ceiling" => CompiledSurfaceCondition::StoneDepth {
                offset: 0,
                add_surface_depth: false,
                secondary_depth_range: 0,
                is_floor: false,
            },
            "under_ceiling" => CompiledSurfaceCondition::StoneDepth {
                offset: 0,
                add_surface_depth: true,
                secondary_depth_range: 0,
                is_floor: false,
            },
            "above_preliminary_surface" => CompiledSurfaceCondition::AbovePreliminarySurface,
            "steep" => CompiledSurfaceCondition::Steep,
            "hole" => CompiledSurfaceCondition::Hole,
            "temperature" => CompiledSurfaceCondition::Temperature,
            _ => CompiledSurfaceCondition::AlwaysFalse,
        };
    }
    let Some(obj) = val.as_object() else {
        return CompiledSurfaceCondition::AlwaysFalse;
    };
    let kind = obj
        .get("type")
        .and_then(Value::as_str)
        .map_or("", |s| s.strip_prefix("minecraft:").unwrap_or(s));
    match kind {
        "biome" => {
            let mut ids = FxHashSet::default();
            if let Some(biomes) = obj.get("biome_is") {
                for id in resolve_biome_selector_ids(biomes) {
                    ids.insert(id);
                }
            }
            CompiledSurfaceCondition::Biome(ids)
        }
        "above_preliminary_surface" => CompiledSurfaceCondition::AbovePreliminarySurface,
        "y_above" => CompiledSurfaceCondition::YAbove {
            anchor: obj
                .get("anchor")
                .map_or(VerticalAnchor::Absolute(0), VerticalAnchor::parse),
            surface_depth_multiplier: obj
                .get("surface_depth_multiplier")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32,
            add_stone_depth: obj
                .get("add_stone_depth")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        },
        "stone_depth" => CompiledSurfaceCondition::StoneDepth {
            offset: obj.get("offset").and_then(Value::as_i64).unwrap_or(0) as i32,
            add_surface_depth: obj
                .get("add_surface_depth")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            secondary_depth_range: obj
                .get("secondary_depth_range")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32,
            is_floor: obj
                .get("surface_type")
                .and_then(Value::as_str)
                .is_none_or(|s| s != "ceiling"),
        },
        "water" => CompiledSurfaceCondition::Water {
            offset: obj.get("offset").and_then(Value::as_i64).unwrap_or(0) as i32,
            surface_depth_multiplier: obj
                .get("surface_depth_multiplier")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32,
            add_stone_depth: obj
                .get("add_stone_depth")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        },
        "noise_threshold" => {
            let noise_id = obj
                .get("noise")
                .and_then(Value::as_str)
                .unwrap_or("minecraft:surface");
            let sampler = CompiledDensityFn::resolve_noise(
                noise_id,
                snapshot,
                random_deriver,
                legacy,
                noise_cache,
            );
            CompiledSurfaceCondition::NoiseThreshold {
                sampler,
                min_threshold: obj
                    .get("min_threshold")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0),
                max_threshold: obj
                    .get("max_threshold")
                    .and_then(Value::as_f64)
                    .unwrap_or(1.0),
            }
        }
        "vertical_gradient" => CompiledSurfaceCondition::VerticalGradient {
            random_name: obj
                .get("random_name")
                .and_then(Value::as_str)
                .unwrap_or("minecraft:bedrock_floor")
                .to_owned(),
            true_at_and_below: obj
                .get("true_at_and_below")
                .map_or(VerticalAnchor::AboveBottom(0), VerticalAnchor::parse),
            false_at_and_above: obj
                .get("false_at_and_above")
                .map_or(VerticalAnchor::AboveBottom(5), VerticalAnchor::parse),
        },
        "steep" => CompiledSurfaceCondition::Steep,
        "hole" => CompiledSurfaceCondition::Hole,
        "temperature" => CompiledSurfaceCondition::Temperature,
        "not" => {
            let inner = obj
                .get("invert")
                .map_or(CompiledSurfaceCondition::AlwaysFalse, |inv| {
                    compile_surface_condition(
                        inv,
                        snapshot,
                        random_deriver,
                        legacy,
                        noise_cache,
                        depth + 1,
                    )
                });
            CompiledSurfaceCondition::Not(Box::new(inner))
        }
        _ => CompiledSurfaceCondition::AlwaysFalse,
    }
}

impl CompiledSurfaceCondition {
    #[must_use]
    pub fn test(&self, ctx: &SurfaceEvalCtx<'_>) -> bool {
        match self {
            Self::Biome(ids) => ids.contains(&ctx.biome_id),
            Self::AbovePreliminarySurface => ctx.y >= ctx.preliminary_surface_y,
            Self::YAbove {
                anchor,
                surface_depth_multiplier,
                add_stone_depth,
            } => {
                let threshold = anchor.resolve(ctx.min_y, ctx.height);
                let stone_off = if *add_stone_depth {
                    ctx.stone_depth_above
                } else {
                    0
                };
                ctx.y + stone_off >= threshold + ctx.surface_depth * *surface_depth_multiplier
            }
            Self::StoneDepth {
                offset,
                add_surface_depth,
                secondary_depth_range,
                is_floor,
            } => {
                let depth = if *is_floor {
                    ctx.stone_depth_above
                } else {
                    ctx.stone_depth_below
                };
                let mut threshold = 1 + *offset;
                if *add_surface_depth {
                    threshold += ctx.surface_depth;
                }
                if *secondary_depth_range != 0 {
                    let frac = f64::midpoint(f64::from(ctx.secondary_depth), 1.0).clamp(0.0, 1.0);
                    threshold += (frac * f64::from(*secondary_depth_range)) as i32;
                }
                depth <= threshold
            }
            Self::Water {
                offset,
                surface_depth_multiplier,
                add_stone_depth,
            } => {
                if ctx.fluid_height == i32::MIN {
                    return true;
                }
                let stone_off = if *add_stone_depth {
                    ctx.stone_depth_above
                } else {
                    0
                };
                ctx.y + stone_off
                    >= ctx.fluid_height + *offset + ctx.surface_depth * *surface_depth_multiplier
            }
            Self::NoiseThreshold {
                sampler,
                min_threshold,
                max_threshold,
            } => {
                let n = f64::from(sampler.sample(f64::from(ctx.x), 0.0, f64::from(ctx.z)));
                n >= *min_threshold && n <= *max_threshold
            }
            Self::VerticalGradient {
                random_name,
                true_at_and_below,
                false_at_and_above,
            } => {
                let lo = true_at_and_below.resolve(ctx.min_y, ctx.height);
                let hi = false_at_and_above.resolve(ctx.min_y, ctx.height);
                if ctx.y <= lo {
                    true
                } else if ctx.y >= hi {
                    false
                } else {
                    let t = f64::from(hi - ctx.y) / f64::from(hi - lo);
                    let mut rng = ctx
                        .random_deriver
                        .split_string(random_name)
                        .next_splitter()
                        .split_pos(ctx.x, ctx.y, ctx.z);
                    f64::from(rng.next_f32()) < t
                }
            }
            Self::Steep => ctx.is_steep,
            Self::Hole => ctx.surface_depth <= 0,
            Self::Temperature => {
                let temp = ctx
                    .snapshot
                    .biomes
                    .get(&ctx.biome_id)
                    .map(|b| b.temperature)
                    .or_else(|| {
                        lodatium_data::chunk::Biome::from_id(ctx.biome_id)
                            .map(|b| b.weather.base_temperature())
                    })
                    .unwrap_or(0.5);
                temp < 0.15
            }
            Self::Not(inner) => !inner.test(ctx),
            Self::AlwaysFalse => false,
        }
    }
}

// ============================================================================
// Datapack Chunk Generator (for custom noise_settings / custom dimensions)
// ============================================================================

/// Full datapack chunk generator supporting custom `noise_settings`, custom `density_function`
/// routers, custom `surface_rule`s, and custom `ActiveBiomeSupplier`s.
pub struct DatapackNoiseGenerator {
    pub dimension: Dimension,
    pub seed: u64,
    pub settings: DatapackNoiseSettings,
    pub biome_supplier: ActiveBiomeSupplier,
    pub biome_mixer_seed: i64,
    pub random_deriver: XoroshiroSplitter,
    pub surface_noise: DoublePerlinNoiseSampler,
    pub secondary_noise: DoublePerlinNoiseSampler,
    pub final_density: Option<CompiledDensityFn>,
    pub surface_rule: Option<CompiledSurfaceRule>,
    pub snapshot: Arc<DatapackWorldgenSnapshot>,
}

impl DatapackNoiseGenerator {
    #[must_use]
    pub fn new(
        seed: Seed,
        dimension: Dimension,
        settings: DatapackNoiseSettings,
        biome_supplier: ActiveBiomeSupplier,
        snapshot: Arc<DatapackWorldgenSnapshot>,
    ) -> Self {
        let random_deriver = Xoroshiro::from_seed(seed.0).next_splitter();
        let legacy = settings.legacy_random_source;
        let surface_noise = {
            let mut rng = random_deriver.split_string("minecraft:surface");
            DoublePerlinNoiseSampler::from_params(
                &mut rng,
                &DoublePerlinNoiseParameters::SURFACE,
                legacy,
            )
        };
        let secondary_noise = {
            let mut rng = random_deriver.split_string("minecraft:surface_secondary");
            DoublePerlinNoiseSampler::from_params(
                &mut rng,
                &DoublePerlinNoiseParameters::SURFACE_SECONDARY,
                legacy,
            )
        };
        let final_density = settings
            .noise_router
            .as_ref()
            .and_then(|r| r.get("final_density"))
            .map(|fd| CompiledDensityFn::compile(fd, &snapshot, &random_deriver, legacy));
        let surface_rule = settings
            .surface_rule
            .as_ref()
            .and_then(|sr| CompiledSurfaceRule::compile(sr, &snapshot, &random_deriver, legacy));

        Self {
            dimension,
            seed: seed.0,
            settings,
            biome_supplier,
            biome_mixer_seed: crate::biome::hash_seed(seed.0),
            random_deriver,
            surface_noise,
            secondary_noise,
            final_density,
            surface_rule,
            snapshot,
        }
    }

    /// Generates chunk blocks from the compiled datapack `final_density` using vanilla's
    /// 3D cell trilinear interpolation (`cell_w = size_horizontal * 4`, `cell_h = size_vertical * 4`).
    fn generate_custom_noise(&self, chunk: &mut ProtoChunk) {
        let Some(ref density_fn) = self.final_density else {
            return;
        };
        let min_y = self.settings.min_y.max(i32::from(chunk.bottom_y()));
        let max_y = (self.settings.min_y + self.settings.height)
            .min(i32::from(chunk.bottom_y()) + i32::from(chunk.height()));
        let height = (max_y - min_y).max(0);
        if height == 0 {
            return;
        }

        let cell_w = (self.settings.size_horizontal * 4).max(4);
        let cell_h = (self.settings.size_vertical * 4).max(4);
        let cells_x = (16 / cell_w).max(1) as usize;
        let cells_z = (16 / cell_w).max(1) as usize;
        let cells_y = (height / cell_h).max(1) as usize;

        let start_x = start_block_x(chunk.x);
        let start_z = start_block_z(chunk.z);

        // Sample cell corners once: (cells_x + 1) * (cells_z + 1) * (cells_y + 1).
        let stride_y = cells_y + 1;
        let stride_z = (cells_z + 1) * stride_y;
        let mut grid = vec![0.0f64; (cells_x + 1) * stride_z];
        for cx in 0..=cells_x {
            let bx = start_x + (cx as i32) * cell_w;
            for cz in 0..=cells_z {
                let bz = start_z + (cz as i32) * cell_w;
                let base = cx * stride_z + cz * stride_y;
                for cy in 0..=cells_y {
                    let by = min_y + (cy as i32) * cell_h;
                    grid[base + cy] = density_fn.sample(bx, by, bz);
                }
            }
        }

        let default_block = self.settings.default_block;
        let default_fluid = self.settings.default_fluid;
        let sea_level = self.settings.sea_level;
        let inv_w = 1.0 / f64::from(cell_w);
        let inv_h = 1.0 / f64::from(cell_h);

        for cx in 0..cells_x {
            for cz in 0..cells_z {
                let i00 = cx * stride_z + cz * stride_y;
                let i10 = (cx + 1) * stride_z + cz * stride_y;
                let i01 = cx * stride_z + (cz + 1) * stride_y;
                let i11 = (cx + 1) * stride_z + (cz + 1) * stride_y;
                for cy in 0..cells_y {
                    let d000 = grid[i00 + cy];
                    let d001 = grid[i00 + cy + 1];
                    let d100 = grid[i10 + cy];
                    let d101 = grid[i10 + cy + 1];
                    let d010 = grid[i01 + cy];
                    let d011 = grid[i01 + cy + 1];
                    let d110 = grid[i11 + cy];
                    let d111 = grid[i11 + cy + 1];

                    for ly in 0..cell_h {
                        let by = min_y + (cy as i32) * cell_h + ly;
                        if by >= max_y {
                            break;
                        }
                        let ty = f64::from(ly) * inv_h;
                        let d00 = d000 + ty * (d001 - d000);
                        let d10 = d100 + ty * (d101 - d100);
                        let d01 = d010 + ty * (d011 - d010);
                        let d11 = d110 + ty * (d111 - d110);

                        for lx in 0..cell_w {
                            let local_x = (cx as i32) * cell_w + lx;
                            let tx = f64::from(lx) * inv_w;
                            let d0 = d00 + tx * (d10 - d00);
                            let d1 = d01 + tx * (d11 - d01);

                            for lz in 0..cell_w {
                                let local_z = (cz as i32) * cell_w + lz;
                                let tz = f64::from(lz) * inv_w;
                                let density = d0 + tz * (d1 - d0);
                                if density > 0.0 {
                                    chunk.set_block_state(local_x, by, local_z, default_block);
                                } else if by < sea_level {
                                    chunk.set_block_state(local_x, by, local_z, default_fluid);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Applies the compiled datapack `surface_rule` across every column of `chunk`.
    pub(crate) fn apply_custom_surface(
        &self,
        chunk: &mut ProtoChunk,
        surface_biomes: Option<&SurfaceBiomeNeighborhood>,
    ) {
        let Some(ref rule) = self.surface_rule else {
            return;
        };
        let min_y = i32::from(chunk.bottom_y());
        let height = i32::from(chunk.height());
        let start_x = start_block_x(chunk.x);
        let start_z = start_block_z(chunk.z);

        for local_x in 0..16 {
            for local_z in 0..16 {
                let wx = start_x + local_x;
                let wz = start_z + local_z;
                let top_y = chunk.top_block_height_exclusive(local_x, local_z);
                if top_y <= min_y {
                    continue;
                }
                let surface_depth =
                    (f64::from(self.surface_noise.sample(f64::from(wx), 0.0, f64::from(wz))) * 2.75
                        + 3.0) as i32;
                let secondary_depth =
                    self.secondary_noise
                        .sample(f64::from(wx), 0.0, f64::from(wz));

                // Simple steepness check from neighboring columns inside chunk.
                let h_n = chunk.top_block_height_exclusive(local_x, (local_z - 1).max(0));
                let h_s = chunk.top_block_height_exclusive(local_x, (local_z + 1).min(15));
                let h_w = chunk.top_block_height_exclusive((local_x - 1).max(0), local_z);
                let h_e = chunk.top_block_height_exclusive((local_x + 1).min(15), local_z);
                let is_steep = (h_s - h_n).abs() >= 4 || (h_e - h_w).abs() >= 4;

                let preliminary_surface_y = top_y.saturating_sub(8);
                let mut stone_depth_above = 0;
                let mut fluid_height = i32::MIN;

                for y in (min_y..=top_y).rev() {
                    let state_id = chunk.get_block_state(&Vector3::new(local_x, y, local_z));
                    if state_id == BlockStateId::AIR {
                        stone_depth_above = 0;
                        fluid_height = i32::MIN;
                        continue;
                    }
                    let state = state_id.to_state();
                    if state.is_air() {
                        stone_depth_above = 0;
                        fluid_height = i32::MIN;
                        continue;
                    }
                    if state.is_liquid() {
                        if fluid_height == i32::MIN {
                            fluid_height = y + 1;
                        }
                        continue;
                    }
                    stone_depth_above += 1;
                    let stone_depth_below = (y - min_y + 1).max(1);
                    let biome_id = surface_biomes
                        .and_then(|sb| {
                            chunk.get_terrain_gen_biome_id_from_neighborhood(sb, wx, y, wz)
                        })
                        .unwrap_or_else(|| {
                            chunk.get_biome_id(local_x >> 2, (y - min_y) >> 2, local_z >> 2)
                        });
                    let ctx = SurfaceEvalCtx {
                        x: wx,
                        y,
                        z: wz,
                        min_y,
                        height,
                        biome_id,
                        stone_depth_above,
                        stone_depth_below,
                        surface_depth,
                        secondary_depth,
                        fluid_height,
                        preliminary_surface_y,
                        is_steep,
                        snapshot: &self.snapshot,
                        random_deriver: &self.random_deriver,
                    };
                    if let Some(new_state) = rule.try_apply(&ctx) {
                        chunk.set_block_state(local_x, y, local_z, new_state);
                    }
                }
            }
        }
    }
}

impl CustomChunkGenerator for DatapackNoiseGenerator {
    fn dimension(&self) -> &Dimension {
        &self.dimension
    }

    fn seed(&self) -> u64 {
        self.seed
    }

    fn default_block(&self) -> &'static BlockState {
        self.settings.default_block
    }

    fn biome_mixer_seed(&self) -> i64 {
        self.biome_mixer_seed
    }

    fn step_to_biomes_with_vanilla(
        &self,
        chunk: &mut ProtoChunk,
        vanilla: Option<&VanillaGenerator>,
        run_vanilla: Option<&dyn Fn(&mut ProtoChunk)>,
    ) {
        if let Some(run) = run_vanilla {
            run(chunk);
        } else if let Some(v) = vanilla {
            chunk.step_to_biomes(v);
        } else {
            let biome_id = match &self.biome_supplier {
                ActiveBiomeSupplier::DynamicFixed(id) => *id,
                ActiveBiomeSupplier::Fixed(f) => f.biome.id,
                ActiveBiomeSupplier::DynamicCheckerboard(cb) => {
                    let sx = start_block_x(chunk.x) >> 2;
                    let sz = start_block_z(chunk.z) >> 2;
                    let min_y = i32::from(chunk.bottom_y());
                    let height = i32::from(chunk.height());
                    let y_biomes = height >> 2;
                    for bx in 0..4 {
                        for bz in 0..4 {
                            let id = cb.biome_id(sx + bx, sz + bz);
                            for by in 0..y_biomes {
                                let idx = chunk.local_biome_pos_to_biome_index(bx, by, bz);
                                chunk.flat_biome_map[idx] = id;
                            }
                        }
                    }
                    chunk.stage = StagedChunkEnum::Biomes;
                    let _ = min_y;
                    return;
                }
                _ => lodatium_data::chunk::Biome::PLAINS.id,
            };
            chunk.flat_biome_map.fill(biome_id);
        }
        chunk.stage = StagedChunkEnum::Biomes;
    }

    fn step_to_noise_with_vanilla(
        &self,
        chunk: &mut ProtoChunk,
        _vanilla: Option<&VanillaGenerator>,
        run_vanilla: Option<&dyn Fn(&mut ProtoChunk)>,
    ) -> bool {
        if self.final_density.is_some() {
            self.generate_custom_noise(chunk);
            chunk.prime_heightmaps();
            chunk.snapshot_wg_heightmaps();
        } else if let Some(run) = run_vanilla {
            run(chunk);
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
        if self.surface_rule.is_some() {
            self.apply_custom_surface(chunk, None);
        } else if let Some(run) = run_vanilla {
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
        } else if let Some(v) = vanilla {
            ProtoChunk::generate_features_and_structure(cache, block_registry, &v.random_config);
        } else {
            let random_config = crate::generation::GlobalRandomConfig::new(
                self.seed,
                self.settings.legacy_random_source,
            );
            ProtoChunk::generate_features_and_structure(cache, block_registry, &random_config);
        }
    }
}

// ============================================================================
// Datapack Feature Placement & Execution Engine
// ============================================================================

/// Runs datapack-defined biome features (both vanilla `PlacedFeature`s referenced by custom
/// biomes and custom datapack `placed_feature`/`configured_feature` definitions) for `step`.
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
    let snapshot = datapack_worldgen();
    if snapshot.biomes.is_empty() && snapshot.placed_features.is_empty() {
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

    for (idx, feat_id) in feature_ids.iter().enumerate() {
        let decorator_seed =
            get_decorator_seed(population_seed, (10_000 + idx) as u64, step as u64);
        let mut random = RandomGenerator::Worldgen(WorldgenRandom::from_seed(decorator_seed));

        // 1. Custom datapack `placed_feature` takes priority over vanilla built-in features.
        if let Some(placed_json) = snapshot.get_placed_feature(feat_id) {
            run_custom_placed_feature(
                &snapshot,
                placed_json,
                cache,
                block_registry,
                i32::from(generation_min_y),
                i32::from(generation_height),
                &mut random,
                origin_pos,
            );
            continue;
        }

        // 2. Otherwise, if a custom biome references a vanilla `PlacedFeature` (extremely common
        // in Terralith / Incendium / Nullscape!), execute Lodatium's real vanilla feature!
        let clean = feat_id.strip_prefix("minecraft:").unwrap_or(feat_id);
        if let Some(vanilla_enum) = PlacedFeature::from_name(clean)
            && let Some(feature) = PLACED_FEATURES.get(&vanilla_enum)
        {
            feature.generate(
                cache,
                block_registry,
                generation_min_y,
                generation_height,
                vanilla_enum,
                &mut random,
                origin_pos,
            );
        }
    }
}

#[expect(clippy::too_many_arguments)]
fn run_custom_placed_feature<T: GenerationCache>(
    snapshot: &DatapackWorldgenSnapshot,
    placed_json: &Value,
    cache: &mut T,
    _block_registry: &dyn WorldPortalExt,
    min_y: i32,
    height: i32,
    random: &mut RandomGenerator,
    origin: BlockPos,
) {
    let Some(feature_ref) = placed_json.get("feature") else {
        return;
    };
    let configured = match feature_ref {
        Value::String(id) => snapshot.get_configured_feature(id),
        Value::Object(_) => Some(feature_ref),
        _ => None,
    };
    let Some(configured_json) = configured else {
        return;
    };

    let mut positions = vec![origin];
    if let Some(placements) = placed_json.get("placement").and_then(Value::as_array) {
        for modifier in placements {
            positions = apply_placement_modifier(modifier, positions, cache, min_y, height, random);
            if positions.is_empty() {
                return;
            }
        }
    }

    for pos in positions {
        run_configured_feature(
            snapshot,
            configured_json,
            cache,
            min_y,
            height,
            random,
            pos,
            0,
        );
    }
}

fn eval_int_provider(val: Option<&Value>, random: &mut RandomGenerator, default: i32) -> i32 {
    let Some(v) = val else {
        return default;
    };
    if let Some(n) = v.as_i64() {
        return n as i32;
    }
    let Some(obj) = v.as_object() else {
        return default;
    };
    let kind = obj
        .get("type")
        .and_then(Value::as_str)
        .map_or("", |s| s.strip_prefix("minecraft:").unwrap_or(s));
    match kind {
        "constant" => obj
            .get("value")
            .and_then(Value::as_i64)
            .unwrap_or(i64::from(default)) as i32,
        "uniform" => {
            let val_obj = obj.get("value").unwrap_or(v);
            let min = val_obj
                .get("min_inclusive")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            let max = val_obj
                .get("max_inclusive")
                .and_then(Value::as_i64)
                .unwrap_or(min.into()) as i32;
            if max <= min {
                min
            } else {
                min + random.next_bounded_i32(max - min + 1)
            }
        }
        "biased_to_bottom" => {
            let val_obj = obj.get("value").unwrap_or(v);
            let min = val_obj
                .get("min_inclusive")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            let max = val_obj
                .get("max_inclusive")
                .and_then(Value::as_i64)
                .unwrap_or(min.into()) as i32;
            if max <= min {
                min
            } else {
                let span = max - min + 1;
                let inner = random.next_bounded_i32(span) + 1;
                min + random.next_bounded_i32(inner)
            }
        }
        "clamped" => {
            let min = obj
                .get("min_inclusive")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            let max = obj
                .get("max_inclusive")
                .and_then(Value::as_i64)
                .unwrap_or(min.into()) as i32;
            eval_int_provider(obj.get("source"), random, min).clamp(min, max)
        }
        _ => default,
    }
}

fn eval_height_provider(
    val: Option<&Value>,
    min_y: i32,
    height: i32,
    random: &mut RandomGenerator,
) -> i32 {
    let Some(v) = val else {
        return min_y;
    };
    if v.is_i64()
        || v.get("absolute").is_some()
        || v.get("above_bottom").is_some()
        || v.get("below_top").is_some()
    {
        return VerticalAnchor::parse(v).resolve(min_y, height);
    }
    let Some(obj) = v.as_object() else {
        return min_y;
    };
    let kind = obj
        .get("type")
        .and_then(Value::as_str)
        .map_or("uniform", |s| s.strip_prefix("minecraft:").unwrap_or(s));
    let min_v = obj
        .get("min_inclusive")
        .map_or(min_y, |a| VerticalAnchor::parse(a).resolve(min_y, height));
    let max_v = obj.get("max_inclusive").map_or(min_y + height - 1, |a| {
        VerticalAnchor::parse(a).resolve(min_y, height)
    });
    if max_v <= min_v {
        return min_v;
    }
    match kind {
        "trapezoid" => {
            let plateau = obj.get("plateau").and_then(Value::as_i64).unwrap_or(0) as i32;
            let span = max_v - min_v;
            if plateau >= span {
                min_v + random.next_bounded_i32(span + 1)
            } else {
                let half = (span - plateau) / 2;
                let a = random.next_bounded_i32(span - half + 1);
                let b = random.next_bounded_i32(half + 1);
                (min_v + a + b).clamp(min_v, max_v)
            }
        }
        _ => min_v + random.next_bounded_i32(max_v - min_v + 1),
    }
}

#[allow(clippy::too_many_lines)]
fn apply_placement_modifier<T: GenerationCache>(
    modifier: &Value,
    positions: Vec<BlockPos>,
    cache: &T,
    min_y: i32,
    height: i32,
    random: &mut RandomGenerator,
) -> Vec<BlockPos> {
    let Some(obj) = modifier.as_object() else {
        return positions;
    };
    let kind = obj
        .get("type")
        .and_then(Value::as_str)
        .map_or("", |s| s.strip_prefix("minecraft:").unwrap_or(s));
    let mut out = Vec::with_capacity(positions.len());

    match kind {
        "count" => {
            for pos in positions {
                let count = eval_int_provider(obj.get("count"), random, 1).clamp(0, 256);
                for _ in 0..count {
                    out.push(pos);
                }
            }
        }
        "rarity_filter" => {
            let chance = obj
                .get("chance")
                .and_then(Value::as_i64)
                .unwrap_or(1)
                .max(1) as i32;
            for pos in positions {
                if random.next_bounded_i32(chance) == 0 {
                    out.push(pos);
                }
            }
        }
        "in_square" => {
            for pos in positions {
                let dx = random.next_bounded_i32(16);
                let dz = random.next_bounded_i32(16);
                out.push(BlockPos::new(pos.0.x + dx, pos.0.y, pos.0.z + dz));
            }
        }
        "heightmap" => {
            let hm = obj
                .get("heightmap")
                .and_then(Value::as_str)
                .unwrap_or("MOTION_BLOCKING");
            for pos in positions {
                let y = sample_chunk_height(cache, pos.0.x, pos.0.z, min_y, height, hm);
                out.push(BlockPos::new(pos.0.x, y, pos.0.z));
            }
        }
        "height_range" => {
            let h_val = obj.get("height");
            for pos in positions {
                let y = eval_height_provider(h_val, min_y, height, random);
                out.push(BlockPos::new(pos.0.x, y, pos.0.z));
            }
        }
        "count_on_every_layer" => {
            for pos in positions {
                let count = eval_int_provider(obj.get("count"), random, 1).clamp(0, 64);
                for _ in 0..count {
                    let dx = random.next_bounded_i32(16);
                    let dz = random.next_bounded_i32(16);
                    let y = sample_chunk_height(
                        cache,
                        pos.0.x + dx,
                        pos.0.z + dz,
                        min_y,
                        height,
                        "MOTION_BLOCKING",
                    );
                    out.push(BlockPos::new(pos.0.x + dx, y, pos.0.z + dz));
                }
            }
        }
        "random_offset" => {
            let xz = obj.get("xz_spread");
            let y = obj.get("y_spread");
            for pos in positions {
                let dx = eval_int_provider(xz, random, 0);
                let dy = eval_int_provider(y, random, 0);
                let dz = eval_int_provider(xz, random, 0);
                out.push(BlockPos::new(pos.0.x + dx, pos.0.y + dy, pos.0.z + dz));
            }
        }
        "surface_water_depth_filter" => {
            let max_depth = obj
                .get("max_water_depth")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            for pos in positions {
                let surface =
                    sample_chunk_height(cache, pos.0.x, pos.0.z, min_y, height, "WORLD_SURFACE_WG");
                let floor =
                    sample_chunk_height(cache, pos.0.x, pos.0.z, min_y, height, "OCEAN_FLOOR_WG");
                if surface - floor <= max_depth {
                    out.push(pos);
                }
            }
        }
        "biome"
        | "noise_based_count"
        | "noise_threshold_count"
        | "block_predicate_filter"
        | "environment_scan"
        | "fixed_placement" => {
            // Pass through positions safely (filter predicates can refine further).
            return positions;
        }
        _ => return positions,
    }
    out
}

fn sample_chunk_height<T: GenerationCache>(
    cache: &T,
    x: i32,
    z: i32,
    min_y: i32,
    height: i32,
    heightmap: &str,
) -> i32 {
    let chunk_x = x >> 4;
    let chunk_z = z >> 4;
    let Some(chunk) = cache.get_chunk(chunk_x, chunk_z) else {
        return min_y;
    };
    let lx = x & 15;
    let lz = z & 15;
    let top = min_y + height - 1;
    let ignore_liquid = matches!(heightmap, "OCEAN_FLOOR" | "OCEAN_FLOOR_WG");
    for y in (min_y..=top).rev() {
        let state = chunk.get_block_state(&Vector3::new(lx, y, lz)).to_state();
        if state.is_air() || (ignore_liquid && state.is_liquid()) {
            continue;
        }
        return y + 1;
    }
    min_y
}

fn set_block_in_cache<T: GenerationCache>(
    cache: &mut T,
    x: i32,
    y: i32,
    z: i32,
    state: &'static BlockState,
) {
    let cx = x >> 4;
    let cz = z >> 4;
    if let Some(chunk) = cache.get_chunk_mut(cx, cz) {
        let min_y = i32::from(chunk.bottom_y());
        let max_y = min_y + i32::from(chunk.height());
        if y >= min_y && y < max_y {
            chunk.set_block_state(x & 15, y, z & 15, state);
        }
    }
}

fn get_block_in_cache<T: GenerationCache>(
    cache: &T,
    x: i32,
    y: i32,
    z: i32,
) -> Option<&'static BlockState> {
    let cx = x >> 4;
    let cz = z >> 4;
    let chunk = cache.get_chunk(cx, cz)?;
    let min_y = i32::from(chunk.bottom_y());
    let max_y = min_y + i32::from(chunk.height());
    if y < min_y || y >= max_y {
        return None;
    }
    Some(
        chunk
            .get_block_state(&Vector3::new(x & 15, y, z & 15))
            .to_state(),
    )
}

fn resolve_state_provider(
    val: Option<&Value>,
    random: &mut RandomGenerator,
) -> Option<&'static BlockState> {
    let obj = val?.as_object()?;
    let kind = obj
        .get("type")
        .and_then(Value::as_str)
        .map_or("simple_state_provider", |s| {
            s.strip_prefix("minecraft:").unwrap_or(s)
        });
    match kind {
        "simple_state_provider" => parse_block_state_json(obj.get("state")?),
        "weighted_state_provider" => {
            let entries = obj.get("entries")?.as_array()?;
            let total: i32 = entries
                .iter()
                .filter_map(|e| e.get("weight").and_then(Value::as_i64))
                .map(|w| w.max(0) as i32)
                .sum();
            if total <= 0 {
                return None;
            }
            let mut roll = random.next_bounded_i32(total);
            for e in entries {
                let w = e.get("weight").and_then(Value::as_i64).unwrap_or(0).max(0) as i32;
                roll -= w;
                if roll < 0 {
                    return parse_block_state_json(e.get("data")?);
                }
            }
            None
        }
        _ => obj.get("state").and_then(parse_block_state_json),
    }
}

fn matches_rule_test(rule: Option<&Value>, state: &'static BlockState) -> bool {
    let Some(obj) = rule.and_then(Value::as_object) else {
        return true;
    };
    let kind = obj
        .get("predicate_type")
        .and_then(Value::as_str)
        .map_or("", |s| s.strip_prefix("minecraft:").unwrap_or(s));
    let block = Block::from_state_id(state.id);
    match kind {
        "always_true" => true,
        "block_match" => obj
            .get("block")
            .and_then(Value::as_str)
            .is_some_and(|b| b.strip_prefix("minecraft:").unwrap_or(b) == block.name),
        "tag_match" => obj.get("tag").and_then(Value::as_str).is_some_and(|t| {
            let key = normalize_id(t);
            lodatium_data::tag_runtime::contains_name(
                lodatium_data::tag::RegistryKey::Block,
                &key,
                block.name,
            )
        }),
        "blockstate_match" => obj
            .get("block_state")
            .and_then(parse_block_state_json)
            .is_some_and(|expected| expected.id == state.id),
        _ => false,
    }
}

#[allow(clippy::too_many_lines, clippy::only_used_in_recursion)]
#[expect(clippy::too_many_arguments)]
fn run_configured_feature<T: GenerationCache>(
    snapshot: &DatapackWorldgenSnapshot,
    configured: &Value,
    cache: &mut T,
    min_y: i32,
    height: i32,
    random: &mut RandomGenerator,
    origin: BlockPos,
    depth: usize,
) {
    if depth > 16 {
        return;
    }
    let Some(obj) = configured.as_object() else {
        return;
    };
    let kind = obj
        .get("type")
        .and_then(Value::as_str)
        .map_or("", |s| s.strip_prefix("minecraft:").unwrap_or(s));
    let config = obj.get("config");

    match kind {
        "no_op" => {}
        "simple_block" => {
            if let Some(state) =
                resolve_state_provider(config.and_then(|c| c.get("to_place")), random)
                && get_block_in_cache(cache, origin.0.x, origin.0.y, origin.0.z)
                    .is_some_and(BlockState::is_air)
            {
                set_block_in_cache(cache, origin.0.x, origin.0.y, origin.0.z, state);
            }
        }
        "ore" => {
            let Some(cfg) = config.and_then(Value::as_object) else {
                return;
            };
            let size = cfg
                .get("size")
                .and_then(Value::as_i64)
                .unwrap_or(4)
                .clamp(1, 64) as i32;
            let Some(targets) = cfg.get("targets").and_then(Value::as_array) else {
                return;
            };
            let radius = ((f64::from(size)).cbrt().ceil() as i32).max(1);
            let mut placed = 0;
            for dx in -radius..=radius {
                for dy in -radius..=radius {
                    for dz in -radius..=radius {
                        if placed >= size {
                            return;
                        }
                        if dx * dx + dy * dy + dz * dz > radius * radius + 1 {
                            continue;
                        }
                        let x = origin.0.x + dx;
                        let y = origin.0.y + dy;
                        let z = origin.0.z + dz;
                        let Some(existing) = get_block_in_cache(cache, x, y, z) else {
                            continue;
                        };
                        for target in targets {
                            if matches_rule_test(target.get("target"), existing)
                                && let Some(state) =
                                    target.get("state").and_then(parse_block_state_json)
                            {
                                set_block_in_cache(cache, x, y, z, state);
                                placed += 1;
                                break;
                            }
                        }
                    }
                }
            }
        }
        "forest_rock" => {
            if let Some(state) = config
                .and_then(|c| c.get("state"))
                .and_then(parse_block_state_json)
            {
                let rx = 1 + random.next_bounded_i32(2);
                let ry = 1 + random.next_bounded_i32(2);
                let rz = 1 + random.next_bounded_i32(2);
                for dx in -rx..=rx {
                    for dy in -ry..=ry {
                        for dz in -rz..=rz {
                            if dx * dx + dy * dy + dz * dz <= rx * rx + 1 {
                                set_block_in_cache(
                                    cache,
                                    origin.0.x + dx,
                                    origin.0.y + dy,
                                    origin.0.z + dz,
                                    state,
                                );
                            }
                        }
                    }
                }
            }
        }
        "tree" => {
            let Some(cfg) = config.and_then(Value::as_object) else {
                return;
            };
            let trunk_state = resolve_state_provider(cfg.get("trunk_provider"), random)
                .unwrap_or(Block::OAK_LOG.default_state);
            let foliage_state = resolve_state_provider(cfg.get("foliage_provider"), random)
                .unwrap_or(Block::OAK_LEAVES.default_state);
            let base_height = cfg
                .get("trunk_placer")
                .and_then(|tp| tp.get("base_height"))
                .and_then(Value::as_i64)
                .unwrap_or(5)
                .clamp(2, 24) as i32;
            let rand_a = cfg
                .get("trunk_placer")
                .and_then(|tp| tp.get("height_rand_a"))
                .and_then(Value::as_i64)
                .unwrap_or(2)
                .clamp(0, 12) as i32;
            let trunk_h = base_height
                + if rand_a > 0 {
                    random.next_bounded_i32(rand_a + 1)
                } else {
                    0
                };
            // Ensure ground below is solid and space is free.
            if get_block_in_cache(cache, origin.0.x, origin.0.y - 1, origin.0.z)
                .is_none_or(|b| b.is_air() || b.is_liquid())
            {
                return;
            }
            for dy in 0..trunk_h {
                set_block_in_cache(cache, origin.0.x, origin.0.y + dy, origin.0.z, trunk_state);
            }
            for dy in (trunk_h - 3).max(1)..=trunk_h + 1 {
                let rad: i32 = if dy >= trunk_h { 1 } else { 2 };
                for dx in -rad..=rad {
                    for dz in -rad..=rad {
                        if dx == 0 && dz == 0 && dy < trunk_h {
                            continue;
                        }
                        if dx.abs() == rad && dz.abs() == rad && dy >= trunk_h {
                            continue;
                        }
                        let x = origin.0.x + dx;
                        let y = origin.0.y + dy;
                        let z = origin.0.z + dz;
                        if get_block_in_cache(cache, x, y, z).is_some_and(BlockState::is_air) {
                            set_block_in_cache(cache, x, y, z, foliage_state);
                        }
                    }
                }
            }
        }
        "random_patch" | "flower" | "no_bonemeal_flower" => {
            let Some(cfg) = config.and_then(Value::as_object) else {
                return;
            };
            let tries = cfg
                .get("tries")
                .and_then(Value::as_i64)
                .unwrap_or(32)
                .clamp(1, 96) as i32;
            let xz_spread = cfg
                .get("xz_spread")
                .and_then(Value::as_i64)
                .unwrap_or(7)
                .clamp(1, 15) as i32;
            let y_spread = cfg
                .get("y_spread")
                .and_then(Value::as_i64)
                .unwrap_or(3)
                .clamp(1, 8) as i32;
            let Some(inner_placed) = cfg.get("feature") else {
                return;
            };
            let resolved_inner = match inner_placed {
                Value::String(id) => snapshot.get_placed_feature(id),
                Value::Object(_) => Some(inner_placed),
                _ => None,
            };
            let Some(inner) = resolved_inner else {
                return;
            };
            for _ in 0..tries {
                let dx =
                    random.next_bounded_i32(xz_spread + 1) - random.next_bounded_i32(xz_spread + 1);
                let dy =
                    random.next_bounded_i32(y_spread + 1) - random.next_bounded_i32(y_spread + 1);
                let dz =
                    random.next_bounded_i32(xz_spread + 1) - random.next_bounded_i32(xz_spread + 1);
                let target = BlockPos::new(origin.0.x + dx, origin.0.y + dy, origin.0.z + dz);
                if let Some(inner_feat) = inner.get("feature") {
                    let cfg_inner = match inner_feat {
                        Value::String(id) => snapshot.get_configured_feature(id),
                        Value::Object(_) => Some(inner_feat),
                        _ => None,
                    };
                    if let Some(cfg_val) = cfg_inner {
                        run_configured_feature(
                            snapshot,
                            cfg_val,
                            cache,
                            min_y,
                            height,
                            random,
                            target,
                            depth + 1,
                        );
                    }
                }
            }
        }
        "simple_random_selector" => {
            if let Some(features) = config
                .and_then(|c| c.get("features"))
                .and_then(Value::as_array)
                && !features.is_empty()
            {
                let pick = &features[random.next_bounded_i32(features.len() as i32) as usize];
                let inner = match pick {
                    Value::String(id) => snapshot.get_placed_feature(id),
                    Value::Object(_) => Some(pick),
                    _ => None,
                };
                if let Some(placed) = inner
                    && let Some(feat) = placed.get("feature")
                {
                    let cfg_inner = match feat {
                        Value::String(id) => snapshot.get_configured_feature(id),
                        Value::Object(_) => Some(feat),
                        _ => None,
                    };
                    if let Some(cfg_val) = cfg_inner {
                        run_configured_feature(
                            snapshot,
                            cfg_val,
                            cache,
                            min_y,
                            height,
                            random,
                            origin,
                            depth + 1,
                        );
                    }
                }
            }
        }
        "random_selector" => {
            let Some(cfg) = config.and_then(Value::as_object) else {
                return;
            };
            if let Some(entries) = cfg.get("features").and_then(Value::as_array) {
                for entry in entries {
                    let chance = entry.get("chance").and_then(Value::as_f64).unwrap_or(0.5);
                    if f64::from(random.next_f32()) < chance
                        && let Some(feat_ref) = entry.get("feature")
                    {
                        let inner = match feat_ref {
                            Value::String(id) => snapshot.get_placed_feature(id),
                            Value::Object(_) => Some(feat_ref),
                            _ => None,
                        };
                        if let Some(placed) = inner
                            && let Some(feat) = placed.get("feature")
                        {
                            let cfg_inner = match feat {
                                Value::String(id) => snapshot.get_configured_feature(id),
                                Value::Object(_) => Some(feat),
                                _ => None,
                            };
                            if let Some(cfg_val) = cfg_inner {
                                run_configured_feature(
                                    snapshot,
                                    cfg_val,
                                    cache,
                                    min_y,
                                    height,
                                    random,
                                    origin,
                                    depth + 1,
                                );
                                return;
                            }
                        }
                    }
                }
            }
            if let Some(default_ref) = cfg.get("default") {
                let inner = match default_ref {
                    Value::String(id) => snapshot.get_placed_feature(id),
                    Value::Object(_) => Some(default_ref),
                    _ => None,
                };
                if let Some(placed) = inner
                    && let Some(feat) = placed.get("feature")
                {
                    let cfg_inner = match feat {
                        Value::String(id) => snapshot.get_configured_feature(id),
                        Value::Object(_) => Some(feat),
                        _ => None,
                    };
                    if let Some(cfg_val) = cfg_inner {
                        run_configured_feature(
                            snapshot,
                            cfg_val,
                            cache,
                            min_y,
                            height,
                            random,
                            origin,
                            depth + 1,
                        );
                    }
                }
            }
        }
        "disk" => {
            let Some(cfg) = config.and_then(Value::as_object) else {
                return;
            };
            let radius = eval_int_provider(cfg.get("radius"), random, 2).clamp(1, 8);
            let half_h = cfg
                .get("half_height")
                .and_then(Value::as_i64)
                .unwrap_or(1)
                .clamp(1, 4) as i32;
            let state = cfg
                .get("state_provider")
                .and_then(|sp| sp.get("fallback"))
                .and_then(|fb| resolve_state_provider(Some(fb), random))
                .or_else(|| resolve_state_provider(cfg.get("state_provider"), random));
            let Some(state) = state else {
                return;
            };
            for dx in -radius..=radius {
                for dz in -radius..=radius {
                    if dx * dx + dz * dz > radius * radius {
                        continue;
                    }
                    for dy in -half_h..=half_h {
                        let x = origin.0.x + dx;
                        let y = origin.0.y + dy;
                        let z = origin.0.z + dz;
                        if get_block_in_cache(cache, x, y, z)
                            .is_some_and(|b| !b.is_air() && !b.is_liquid())
                        {
                            set_block_in_cache(cache, x, y, z, state);
                        }
                    }
                }
            }
        }
        "block_column" => {
            let Some(layers) = config
                .and_then(|c| c.get("layers"))
                .and_then(Value::as_array)
            else {
                return;
            };
            let dir_y = if config
                .and_then(|c| c.get("direction"))
                .and_then(Value::as_str)
                == Some("down")
            {
                -1
            } else {
                1
            };
            let mut y = origin.0.y;
            for layer in layers {
                let h = eval_int_provider(layer.get("height"), random, 1).clamp(0, 32);
                if let Some(state) = resolve_state_provider(layer.get("provider"), random) {
                    for _ in 0..h {
                        set_block_in_cache(cache, origin.0.x, y, origin.0.z, state);
                        y += dir_y;
                    }
                }
            }
        }
        "vegetation_patch" | "waterlogged_vegetation_patch" => {
            let Some(cfg) = config.and_then(Value::as_object) else {
                return;
            };
            let xz_radius = eval_int_provider(cfg.get("xz_radius"), random, 4).clamp(1, 10);
            let depth_blocks = eval_int_provider(cfg.get("depth"), random, 1).clamp(1, 4);
            let veg_chance = cfg
                .get("vegetation_chance")
                .and_then(Value::as_f64)
                .unwrap_or(0.5);
            let replaceable = cfg
                .get("replaceable")
                .and_then(Value::as_str)
                .map(|s| s.trim_start_matches('#'));
            let ground_state = resolve_state_provider(cfg.get("ground_state"), random);
            let veg_feature = cfg.get("vegetation_feature").and_then(|vf| match vf {
                Value::String(id) => snapshot.get_placed_feature(id),
                Value::Object(_) => Some(vf),
                _ => None,
            });
            let is_ceiling = cfg.get("surface").and_then(Value::as_str) == Some("ceiling");
            let dy_step = if is_ceiling { 1 } else { -1 };

            for dx in -xz_radius..=xz_radius {
                for dz in -xz_radius..=xz_radius {
                    if dx * dx + dz * dz > xz_radius * xz_radius + 1 {
                        continue;
                    }
                    let wx = origin.0.x + dx;
                    let wz = origin.0.z + dz;
                    // Find ground surface near origin.y
                    let mut surface_y = None;
                    for off in -2..=2 {
                        let y = origin.0.y + off;
                        let Some(cur) = get_block_in_cache(cache, wx, y, wz) else {
                            continue;
                        };
                        let Some(above) = get_block_in_cache(cache, wx, y - dy_step, wz) else {
                            continue;
                        };
                        if !cur.is_air() && !cur.is_liquid() && above.is_air() {
                            surface_y = Some(y);
                            break;
                        }
                    }
                    let Some(sy) = surface_y else {
                        continue;
                    };
                    if let Some(gs) = ground_state {
                        for d in 0..depth_blocks {
                            let y = sy + d * dy_step;
                            let Some(existing) = get_block_in_cache(cache, wx, y, wz) else {
                                break;
                            };
                            let ok = replaceable.is_none_or(|tag| {
                                let key = normalize_id(tag);
                                lodatium_data::tag_runtime::contains_name(
                                    lodatium_data::tag::RegistryKey::Block,
                                    &key,
                                    Block::from_state_id(existing.id).name,
                                )
                            });
                            if ok {
                                set_block_in_cache(cache, wx, y, wz, gs);
                            }
                        }
                    }
                    if f64::from(random.next_f32()) < veg_chance
                        && let Some(placed) = veg_feature
                        && let Some(feat) = placed.get("feature")
                    {
                        let cfg_inner = match feat {
                            Value::String(id) => snapshot.get_configured_feature(id),
                            Value::Object(_) => Some(feat),
                            _ => None,
                        };
                        if let Some(cfg_val) = cfg_inner {
                            run_configured_feature(
                                snapshot,
                                cfg_val,
                                cache,
                                min_y,
                                height,
                                random,
                                BlockPos::new(wx, sy - dy_step, wz),
                                depth + 1,
                            );
                        }
                    }
                }
            }
        }
        "root_system" => {
            let Some(cfg) = config.and_then(Value::as_object) else {
                return;
            };
            let max_height = cfg
                .get("required_vertical_space_for_tree")
                .and_then(Value::as_i64)
                .unwrap_or(4)
                .clamp(1, 16) as i32;
            let root_max = cfg
                .get("root_column_max_height")
                .and_then(Value::as_i64)
                .unwrap_or(24)
                .clamp(1, 64) as i32;
            let root_state = resolve_state_provider(cfg.get("root_state_provider"), random);
            let hanging_state =
                resolve_state_provider(cfg.get("hanging_root_state_provider"), random);
            // Search upward from origin for surface and place root column + tree feature.
            for dy in 1..=root_max {
                let y = origin.0.y + dy;
                let Some(cur) = get_block_in_cache(cache, origin.0.x, y, origin.0.z) else {
                    break;
                };
                if cur.is_air() {
                    let has_room = (0..max_height).all(|h| {
                        get_block_in_cache(cache, origin.0.x, y + h, origin.0.z)
                            .is_some_and(BlockState::is_air)
                    });
                    if has_room {
                        if let Some(rs) = root_state {
                            for ry in origin.0.y..y {
                                set_block_in_cache(cache, origin.0.x, ry, origin.0.z, rs);
                            }
                        }
                        if let Some(hs) = hanging_state
                            && get_block_in_cache(cache, origin.0.x, origin.0.y - 1, origin.0.z)
                                .is_some_and(BlockState::is_air)
                        {
                            set_block_in_cache(cache, origin.0.x, origin.0.y - 1, origin.0.z, hs);
                        }
                        if let Some(tree_ref) = cfg.get("feature") {
                            let placed = match tree_ref {
                                Value::String(id) => snapshot.get_placed_feature(id),
                                Value::Object(_) => Some(tree_ref),
                                _ => None,
                            };
                            if let Some(p) = placed
                                && let Some(feat) = p.get("feature")
                            {
                                let cfg_inner = match feat {
                                    Value::String(id) => snapshot.get_configured_feature(id),
                                    Value::Object(_) => Some(feat),
                                    _ => None,
                                };
                                if let Some(cfg_val) = cfg_inner {
                                    run_configured_feature(
                                        snapshot,
                                        cfg_val,
                                        cache,
                                        min_y,
                                        height,
                                        random,
                                        BlockPos::new(origin.0.x, y, origin.0.z),
                                        depth + 1,
                                    );
                                }
                            }
                        }
                    }
                    break;
                }
            }
        }
        other => {
            static WARNED_TYPES: LazyLock<dashmap::DashSet<String>> =
                LazyLock::new(dashmap::DashSet::new);
            if WARNED_TYPES.insert(other.to_owned()) {
                warn!("Unsupported custom configured_feature type '{kind}' skipped");
            }
        }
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
                    let a = lo + inner + random.next_bounded_i32((hi - lo - inner + 1).max(1));
                    let b = lo + random.next_bounded_i32((a - lo).max(1));
                    lo + random.next_bounded_i32((b - lo + 1).max(1))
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
                    .max(1) as u32;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_density_function_evaluates_gradients_math_and_splines() {
        let mut snap = DatapackWorldgenSnapshot::default();
        snap.density_functions.insert(
            "test:base_grad".to_owned(),
            serde_json::json!({
                "type": "minecraft:y_clamped_gradient",
                "from_y": 0,
                "to_y": 100,
                "from_value": 1.0,
                "to_value": -1.0
            }),
        );
        let expr = serde_json::json!({
            "type": "minecraft:add",
            "argument1": "test:base_grad",
            "argument2": {
                "type": "minecraft:constant",
                "argument": 0.25
            }
        });
        let deriver = Xoroshiro::from_seed(42).next_splitter();
        let compiled = CompiledDensityFn::compile(&expr, &snap, &deriver, false);
        assert!((compiled.sample(0, 0, 0) - 1.25).abs() < 1e-6);
        assert!((compiled.sample(0, 50, 0) - 0.25).abs() < 1e-6);
        assert!((compiled.sample(0, 100, 0) - (-0.75)).abs() < 1e-6);
    }

    #[test]
    fn compiled_surface_rule_matches_custom_biome_ids() {
        crate::biome::custom::register(215, "custom:amber_mesa");
        let snap = DatapackWorldgenSnapshot::default();
        let deriver = Xoroshiro::from_seed(7).next_splitter();
        let rule_json = serde_json::json!({
            "type": "minecraft:condition",
            "if_true": {
                "type": "minecraft:biome",
                "biome_is": ["custom:amber_mesa"]
            },
            "then_run": {
                "type": "minecraft:block",
                "result_state": {"Name": "minecraft:red_sandstone"}
            }
        });
        let rule = CompiledSurfaceRule::compile(&rule_json, &snap, &deriver, false)
            .expect("compile surface rule");
        let ctx_match = SurfaceEvalCtx {
            x: 0,
            y: 64,
            z: 0,
            min_y: -64,
            height: 384,
            biome_id: 215,
            stone_depth_above: 1,
            stone_depth_below: 10,
            surface_depth: 3,
            secondary_depth: 0.0,
            fluid_height: i32::MIN,
            preliminary_surface_y: 60,
            is_steep: false,
            snapshot: &snap,
            random_deriver: &deriver,
        };
        assert_eq!(
            rule.try_apply(&ctx_match),
            Some(Block::RED_SANDSTONE.default_state)
        );
        let mut ctx_miss = ctx_match;
        ctx_miss.biome_id = 1;
        assert_eq!(rule.try_apply(&ctx_miss), None);
    }

    #[test]
    fn je_26_4_density_functions_and_climate_router_work() {
        let mut snap = DatapackWorldgenSnapshot::default();
        snap.density_functions.insert(
            "test:erosion_grad".to_owned(),
            serde_json::json!({
                "type": "minecraft:cache",
                "input": {
                    "type": "minecraft:gradient",
                    "axis": "x",
                    "from_coordinate": -100,
                    "to_coordinate": 100,
                    "from_value": -1.0,
                    "to_value": 1.0,
                    "tiling": "clamp_to_edge"
                }
            }),
        );
        let router_json = serde_json::json!({
            "temperature": {
                "type": "minecraft:lerp",
                "alpha": {"type": "minecraft:blend_alpha"},
                "first": {"type": "minecraft:blend_offset"},
                "second": {
                    "type": "minecraft:sub",
                    "left": 0.5,
                    "right": 0.25
                }
            },
            "vegetation": {
                "type": "minecraft:slice",
                "axis": "y",
                "coordinate": 0,
                "input": {
                    "type": "minecraft:div",
                    "left": {
                        "type": "minecraft:distance_to_point",
                        "metric": "manhattan",
                        "point": [0, 0, 0]
                    },
                    "right": 100.0
                }
            },
            "continents": 0.0,
            "erosion": "test:erosion_grad",
            "depth": 0.0,
            "ridges": 0.0
        });
        let router = CompiledClimateRouter::compile(&router_json, &snap, 42, false)
            .expect("compile climate router");
        // biome_x = -25 -> block_x = -100 -> erosion = -1.0 -> -10000
        // biome_z = 5 -> block_z = 20 -> manhattan(|-100| + |0| + |20|) = 120 / 100 = 1.2 -> 12000
        let sample = router.sample_quantized(-25, 16, 5);
        assert_eq!(sample[0], 2500);
        assert_eq!(sample[1], 12000);
        assert_eq!(sample[3], -10000);

        // Vanilla CubicSpline linear extrapolation outside endpoint range (used by Terralith
        // `warped_depth` and `effective_continentalness`).
        let spline_json = serde_json::json!({
            "type": "minecraft:spline",
            "spline": {
                "coordinate": {
                    "type": "minecraft:gradient",
                    "axis": "x",
                    "from_coordinate": -10,
                    "to_coordinate": 10,
                    "from_value": -1.0,
                    "to_value": 1.0
                },
                "points": [
                    {"location": 0.3, "derivative": 1.0, "value": 0.3},
                    {"location": 0.7, "derivative": 1.0, "value": 0.7}
                ]
            }
        });
        let deriver = Xoroshiro::from_seed(1).next_splitter();
        let spline = CompiledDensityFn::compile(&spline_json, &snap, &deriver, false);
        // x = 0 -> coord = 0.0 < 0.3 -> 0.3 + 1.0 * (0.0 - 0.3) = 0.0
        assert!(spline.sample(0, 0, 0).abs() < 1e-6);
        // x = 10 -> coord = 1.0 > 0.7 -> 0.7 + 1.0 * (1.0 - 0.7) = 1.0
        assert!((spline.sample(10, 0, 0) - 1.0).abs() < 1e-6);
    }
}
