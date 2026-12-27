//! Compiles datapack `noise_settings` into the routers, settings and rules vanilla terrain is
//! generated with, so both run on the same engine.
//!
//! `tools/lodatium-codegen/src/noise_router.rs` does the same at build time for vanilla's own data.

mod biomes;
mod carvers;
mod functions;
mod graph;
mod material;
mod providers;
mod terrain;
#[cfg(test)]
mod tests;

use std::fmt;
use std::sync::Arc;

use lodatium_data::Block;
use lodatium_data::biome::Parameter;
use lodatium_data::dimension::Dimension;
use lodatium_data::material_rule::{MaterialRule, SequenceMaterialRule};
use lodatium_data::noise_parameter::DoublePerlinNoiseParameters;
use lodatium_data::noise_settings::{GenerationShapeConfig, NoiseSettings};
use serde_json::{Map, Value, json};
use tracing::warn;

use crate::biome::position_finder::Climate;
use crate::generation::GlobalRandomConfig;
use crate::generation::datapack_worldgen::{DatapackNoiseSettings, DatapackWorldgenSnapshot};
use crate::generation::noise::router::proto_noise_router::{
    ProtoFunctionSet, ProtoMultiNoiseRouter, ProtoNoiseRouter, ProtoNoiseRouters,
    ProtoSurfaceEstimator, ProtoVeinRouter, RouterComponent,
};
use crate::generation::surface::BiomeTable;

pub use biomes::{PackBiomes, biome_table, pack_spawn_costs};
pub use carvers::PackCarvers;
pub use functions::VerticalAnchors;
use functions::{Compiler, MAX_Y, MIN_Y, field, number_in};
use graph::{AXES_ALL, NodeId, StackBuilder};
use material::{MaterialCompiler, VeinFunctions, block_rule};
use terrain::SpawnPoint;
pub use terrain::{DatapackSurface, DatapackTerrain};

type Result<T> = std::result::Result<T, CompileError>;

/// Why settings cannot be used. Names the registry entry the problem is in.
///
/// Boxed because the readers are recursive and hold one of these for every step that can fail.
#[derive(Debug)]
pub struct CompileError(Box<Problem>);

#[derive(Debug)]
struct Problem {
    message: String,
    entry: Option<String>,
}

impl CompileError {
    fn new(message: impl Into<String>) -> Self {
        Self(Box::new(Problem {
            message: message.into(),
            entry: None,
        }))
    }

    /// Records where the error is, unless a deeper entry already did.
    fn within(mut self, kind: &str, id: &str) -> Self {
        self.0.entry.get_or_insert_with(|| format!("{kind} `{id}`"));
        self
    }
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(entry) = &self.0.entry {
            write!(f, "{entry}: ")?;
        }
        f.write_str(&self.0.message)
    }
}

impl std::error::Error for CompileError {}

/// The generated types only hold `'static` data. Settings are compiled once per generator and
/// generators live as long as their world, so what is leaked stays bounded.
pub(crate) fn leak<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

/// Noises vanilla reads by name outside of the density functions.
const TERRAIN_NOISES: [&str; 9] = [
    "surface",
    "surface_secondary",
    "clay_bands_offset",
    "badlands_pillar",
    "badlands_pillar_roof",
    "badlands_surface",
    "iceberg_pillar",
    "iceberg_pillar_roof",
    "iceberg_surface",
];

const CLIMATE_CHANNELS: [&str; 6] = [
    "temperature",
    "vegetation",
    "continents",
    "erosion",
    "depth",
    "ridges",
];

/// Density the pre-1.21.2 surface search stopped at.
const OLD_SURFACE_DENSITY: f64 = 0.390_625;

/// Functions laid out as one stack, with the place of each requested function.
struct Stack<const N: usize> {
    components: Vec<RouterComponent<'static>>,
    roots: [usize; N],
}

/// Compiled settings, ready to be seeded.
pub struct CompiledTerrain {
    pub settings: &'static NoiseSettings,
    pub material_rule: &'static MaterialRule,
    /// Every noise the settings use, with the datapack's own parameters.
    pub noises: Vec<DoublePerlinNoiseParameters>,
    noise: Stack<8>,
    has_exclusion: bool,
    surface: Stack<1>,
    climate: Stack<6>,
    extra: Stack<0>,
    outputs: Vec<usize>,
    flat: Vec<bool>,
    surface_level: usize,
    veins: Vec<[usize; 3]>,
    spawn_outputs: Vec<usize>,
    spawn_target: Vec<SpawnPoint>,
    gradient_hashes: rustc_hash::FxHashMap<u64, i32>,
}

/// Channels of either schema, as functions of the graph.
struct Channels {
    /// Barrier, floodedness, spread, lava.
    aquifer: [NodeId; 4],
    exclusion: Option<NodeId>,
    aquifer_surface: NodeId,
    chunk_surface: NodeId,
    climate: [NodeId; 6],
    final_density: NodeId,
}

fn object<'v>(json: Option<&'v Value>, name: &str) -> Result<&'v Map<String, Value>> {
    json.and_then(Value::as_object)
        .ok_or_else(|| CompileError::new(format!("`{name}` is missing or not an object")))
}

impl Channels {
    /// The schema of 26.4, where everything is required.
    fn read(compiler: &mut Compiler, settings: &DatapackNoiseSettings) -> Result<Self> {
        let router = object(settings.noise_router.as_ref(), "noise_router")?;
        let mut channel =
            |object: &Map<String, Value>, name: &str| compiler.function(field(object, &[name])?);
        let mut climate = Vec::with_capacity(CLIMATE_CHANNELS.len());
        for name in CLIMATE_CHANNELS {
            climate.push(channel(router, name)?);
        }
        let chunk_surface = channel(router, "chunk_surface_level")?;
        let final_density = channel(router, "final_density")?;
        let (aquifer, exclusion, aquifer_surface) = if let Some(aquifers) = &settings.aquifers {
            let aquifers = object(Some(aquifers), "aquifers")?;
            (
                [
                    channel(aquifers, "barrier")?,
                    channel(aquifers, "fluid_level_floodedness")?,
                    channel(aquifers, "fluid_level_spread")?,
                    channel(aquifers, "lava")?,
                ],
                Some(channel(aquifers, "exclusion")?),
                channel(aquifers, "surface_level")?,
            )
        } else {
            let zero = compiler.graph.constant(0.0);
            ([zero; 4], None, chunk_surface)
        };
        Ok(Self {
            aquifer,
            exclusion,
            aquifer_surface,
            chunk_surface,
            climate: std::array::from_fn(|i| climate[i]),
            final_density,
        })
    }

    /// Schemas before 26.4. Channels a pack leaves out are zero.
    fn read_old(
        compiler: &mut Compiler,
        settings: &DatapackNoiseSettings,
        anchors: VerticalAnchors,
    ) -> Result<Self> {
        let router = object(settings.noise_router.as_ref(), "noise_router")?;
        let final_density = compiler.function(field(router, &["final_density"])?)?;
        let mut missing = Vec::new();
        let mut channel = |compiler: &mut Compiler, name: &'static str| {
            if let Some(json) = router.get(name) {
                return compiler.function(json);
            }
            missing.push(name);
            Ok(compiler.graph.constant(0.0))
        };
        let mut climate = Vec::with_capacity(CLIMATE_CHANNELS.len());
        for name in CLIMATE_CHANNELS {
            climate.push(channel(compiler, name)?);
        }
        let zero = compiler.graph.constant(0.0);
        let aquifer = if settings.aquifers_enabled {
            [
                channel(compiler, "barrier")?,
                channel(compiler, "fluid_level_floodedness")?,
                channel(compiler, "fluid_level_spread")?,
                channel(compiler, "lava")?,
            ]
        } else {
            [zero; 4]
        };
        let surface = if let Some(density) = router.get("initial_density_without_jaggedness") {
            json!({
                "type": "find_top_surface",
                "density": {"type": "sub", "left": density, "right": OLD_SURFACE_DENSITY},
                "upper_bound": anchors.min_y + anchors.height,
                "lower_bound": anchors.min_y,
                "cell_height": compiler.old_cell_size.1
            })
        } else if let Some(surface) = router.get("preliminary_surface_level") {
            surface.clone()
        } else {
            missing.push("preliminary_surface_level");
            // Below everything, so the surface rules run wherever the density is solid.
            json!(anchors.min_y)
        };
        if !missing.is_empty() {
            warn!(
                "Noise settings {} are missing {}",
                settings.id,
                missing.join(", ")
            );
        }
        let axis = |cell_size: i32| json!({"cell_size": cell_size, "mode": "interpolate_linear"});
        Ok(Self {
            aquifer,
            exclusion: None,
            aquifer_surface: compiler.function(&surface)?,
            chunk_surface: compiler.function(&json!({
                "type": "upscale", "input": surface, "x": axis(16), "y": axis(1), "z": axis(16)
            }))?,
            climate: std::array::from_fn(|i| climate[i]),
            final_density,
        })
    }

    /// The functions sampled while filling the terrain, in the order [`CompiledTerrain::seed`]
    /// reads them. The aquifer comes first because carving only builds the stack up to its
    /// functions.
    fn noise_roots(&self, aquifers_enabled: bool) -> [NodeId; 8] {
        let [barrier, floodedness, spread, lava] = self.aquifer;
        let [_, _, _, erosion, depth, _] = self.climate;
        let (erosion, depth) = if self.exclusion.is_some() || !aquifers_enabled {
            (barrier, barrier)
        } else {
            (erosion, depth)
        };
        [
            barrier,
            floodedness,
            spread,
            lava,
            self.exclusion.unwrap_or(barrier),
            erosion,
            depth,
            self.final_density,
        ]
    }
}

fn stack<const N: usize>(compiler: &mut Compiler, roots: [NodeId; N]) -> Stack<N> {
    let roots = roots.map(|root| compiler.graph.slice_uniform_axes(root, AXES_ALL));
    let mut builder = StackBuilder::new(&compiler.graph, &compiler.noises);
    let roots = roots.map(|root| builder.push(root));
    Stack {
        components: builder.finish(),
        roots,
    }
}

/// Position of `value` in `list`, adding it when it is new.
fn intern(list: &mut Vec<NodeId>, value: NodeId) -> usize {
    list.iter()
        .position(|&other| other == value)
        .unwrap_or_else(|| {
            list.push(value);
            list.len() - 1
        })
}

/// Java `Climate.Parameter.CODEC`.
fn climate_parameter(json: &Value) -> Result<Parameter> {
    let invalid = || CompileError::new(format!("invalid climate parameter {json}"));
    let (min, max) = match json {
        Value::Number(_) => (json, json),
        Value::Array(range) => match range.as_slice() {
            [min, max] => (min, max),
            _ => return Err(invalid()),
        },
        Value::Object(range) => (field(range, &["min"])?, field(range, &["max"])?),
        _ => return Err(invalid()),
    };
    let min = number_in(min, "min", -2.0..=2.0)?;
    let max = number_in(max, "max", -2.0..=2.0)?;
    if min > max {
        return Err(invalid());
    }
    Ok(Parameter::span(min, max))
}

/// Reads the spawn target, with every function it samples added once to `functions`.
fn spawn_target(
    compiler: &mut Compiler,
    settings: &DatapackNoiseSettings,
    climate: &[NodeId; 6],
    functions: &mut Vec<NodeId>,
) -> Result<Vec<SpawnPoint>> {
    // Names of the climate channels in points before 26.4.
    const OLD_NAMES: [&str; 6] = [
        "temperature",
        "humidity",
        "continentalness",
        "erosion",
        "depth",
        "weirdness",
    ];
    let Some(points) = settings.spawn_target.as_ref() else {
        return Ok(Vec::new());
    };
    let points = points
        .as_array()
        .ok_or_else(|| CompileError::new("`spawn_target` is not a list"))?;
    let mut target = Vec::with_capacity(points.len());
    for point in points {
        let point = object(Some(point), "spawn_target")?;
        let mut parameters = Vec::with_capacity(point.len());
        let mut bias = 0;
        for (name, json) in point {
            if !settings.old_schema {
                let function = compiler.reference(name)?;
                parameters.push((intern(functions, function), climate_parameter(json)?));
            } else if name == "offset" {
                bias += Climate::quantize_coord(number_in(json, name, 0.0..=1.0)?).pow(2);
            } else if name == "depth" {
                // Spawn is always searched at depth zero.
                bias += climate_parameter(json)?.distance(0).pow(2);
            } else if let Some(channel) = OLD_NAMES.iter().position(|old| old == name) {
                parameters.push((
                    intern(functions, climate[channel]),
                    climate_parameter(json)?,
                ));
            }
        }
        target.push(SpawnPoint { parameters, bias });
    }
    Ok(target)
}

fn material_rule(
    compiler: &mut MaterialCompiler,
    settings: &DatapackNoiseSettings,
) -> Result<&'static MaterialRule> {
    let mut rules = Vec::new();
    if settings.old_schema
        && settings.ore_veins_enabled
        && let Some(router) = settings.noise_router.as_ref().and_then(Value::as_object)
        && router.contains_key("vein_toggle")
    {
        rules.extend(compiler.old_ore_veins(router)?);
    }
    if let Some(rule) = &settings.surface_rule {
        rules.push(compiler.rule(rule)?);
    } else if !settings.old_schema {
        return Err(CompileError::new("missing field `material_rule`"));
    }
    // Java places nothing where no rule applies. The noise step already filled the terrain.
    rules.push(block_rule(if settings.old_schema {
        settings.default_block
    } else {
        Block::AIR.default_state
    }));
    Ok(leak(MaterialRule::Sequence(SequenceMaterialRule {
        sequence: rules.leak(),
    })))
}

/// Java `NoiseSettings.guardY` and `clampToHeightAccessor`.
fn shape(settings: &DatapackNoiseSettings, dimension: &Dimension) -> Result<GenerationShapeConfig> {
    for (name, value, range) in [
        ("min_y", settings.min_y, MIN_Y..=MAX_Y),
        ("height", settings.height, 0..=MAX_Y - MIN_Y + 1),
    ] {
        if !range.contains(&value) || value % 16 != 0 {
            return Err(CompileError::new(format!(
                "`{name}` has to be a multiple of 16 in {range:?}, not {value}"
            )));
        }
    }
    if settings.min_y + settings.height > MAX_Y + 1 {
        return Err(CompileError::new(format!(
            "`min_y` + `height` cannot be higher than {}",
            MAX_Y + 1
        )));
    }
    let min_y = settings.min_y.max(dimension.min_y);
    let max_y = (settings.min_y + settings.height).min(dimension.min_y + dimension.height);
    let unsupported = || {
        CompileError::new(format!(
            "terrain from y={} to y={} does not fit the dimension",
            settings.min_y,
            settings.min_y + settings.height
        ))
    };
    Ok(GenerationShapeConfig {
        min_y: i8::try_from(min_y).map_err(|_| unsupported())?,
        height: u16::try_from(max_y - min_y)
            .ok()
            .filter(|&height| height > 0)
            .ok_or_else(unsupported)?,
        size_horizontal: settings.size_horizontal as u8,
        size_vertical: settings.size_vertical as u8,
    })
}

impl CompiledTerrain {
    pub fn compile(
        settings: &DatapackNoiseSettings,
        snapshot: &DatapackWorldgenSnapshot,
        dimension: &Dimension,
        biomes: &'static BiomeTable,
    ) -> Result<Self> {
        Self::compile_settings(settings, snapshot, dimension, biomes)
            .map_err(|error| error.within("noise settings", &settings.id))
    }

    fn compile_settings(
        settings: &DatapackNoiseSettings,
        snapshot: &DatapackWorldgenSnapshot,
        dimension: &Dimension,
        biomes: &'static BiomeTable,
    ) -> Result<Self> {
        let shape = shape(settings, dimension)?;
        let anchors = VerticalAnchors {
            min_y: i32::from(shape.min_y),
            height: i32::from(shape.height),
            sea_level: settings.sea_level,
        };
        let old_cell_size = (settings.size_horizontal * 4, settings.size_vertical * 4);
        let mut compiler = Compiler::new(snapshot, anchors, old_cell_size);
        for name in TERRAIN_NOISES {
            compiler.noise(name)?;
        }

        let channels = if settings.old_schema {
            Channels::read_old(&mut compiler, settings, anchors)?
        } else {
            Channels::read(&mut compiler, settings)?
        };
        let mut rules = MaterialCompiler::new(&mut compiler, biomes);
        let material_rule = material_rule(&mut rules, settings)?;
        let gradient_hashes = std::mem::take(&mut rules.gradient_hashes);
        let vein_functions: Vec<VeinFunctions> = std::mem::take(&mut rules.veins);

        let mut spawn_functions = Vec::new();
        let spawn_target = spawn_target(
            &mut compiler,
            settings,
            &channels.climate,
            &mut spawn_functions,
        )?;

        let mut extra = Vec::new();
        let veins = vein_functions
            .iter()
            .map(|vein| vein.map(|function| intern(&mut extra, function)))
            .collect();
        let spawn_outputs = spawn_functions
            .iter()
            .map(|&function| intern(&mut extra, function))
            .collect();
        let mut flat: Vec<bool> = extra
            .iter()
            .map(|&function| compiler.graph.is_flat(function))
            .collect();
        // Java only samples the surface level at y=0, whatever it depends on.
        let surface_level = extra.len();
        extra.push(channels.chunk_surface);
        flat.push(true);
        let sliced: Vec<NodeId> = extra
            .iter()
            .map(|&function| compiler.graph.slice_uniform_axes(function, AXES_ALL))
            .collect();
        let mut builder = StackBuilder::new(&compiler.graph, &compiler.noises);
        let outputs = sliced
            .iter()
            .map(|&function| builder.push(function))
            .collect();
        let extra = Stack {
            components: builder.finish(),
            roots: [],
        };

        let noise = stack(
            &mut compiler,
            channels.noise_roots(settings.aquifers_enabled),
        );
        let surface = stack(&mut compiler, [channels.aquifer_surface]);
        let climate = stack(&mut compiler, channels.climate);

        Ok(Self {
            settings: leak(NoiseSettings {
                aquifers_enabled: settings.aquifers_enabled,
                // Veins are part of the material rule.
                ore_veins_enabled: false,
                legacy_random_source: settings.legacy_random_source,
                sea_level: settings.sea_level,
                default_fluid: settings.default_fluid,
                shape,
                default_block: settings.default_block,
                spawn_target: &[],
            }),
            material_rule,
            noises: compiler.noises,
            noise,
            has_exclusion: channels.exclusion.is_some(),
            surface,
            climate,
            extra,
            outputs,
            flat,
            surface_level,
            veins,
            spawn_outputs,
            spawn_target,
            gradient_hashes,
        })
    }

    /// The parameters this world uses for `noise`, which a datapack may have replaced.
    #[must_use]
    pub fn noise_parameters<'n>(
        &'n self,
        noise: &'n DoublePerlinNoiseParameters,
    ) -> &'n DoublePerlinNoiseParameters {
        self.noises
            .iter()
            .find(|other| other.id == noise.id)
            .unwrap_or(noise)
    }

    /// Seeds every function.
    #[must_use]
    pub fn seed(self, random_config: &GlobalRandomConfig) -> (ProtoNoiseRouters, DatapackTerrain) {
        let seeded = |components: Vec<RouterComponent<'static>>| {
            ProtoNoiseRouters::generate_stack(components.into_iter(), random_config)
        };
        let [
            barrier_noise,
            fluid_level_floodedness_noise,
            fluid_level_spread_noise,
            lava_noise,
            exclusion,
            erosion,
            depth,
            final_density,
        ] = self.noise.roots;
        let routers = ProtoNoiseRouters {
            noise: ProtoNoiseRouter {
                full_component_stack: seeded(self.noise.components),
                barrier_noise,
                fluid_level_floodedness_noise,
                fluid_level_spread_noise,
                lava_noise,
                erosion,
                depth,
                exclusion: self.has_exclusion.then_some(exclusion),
                final_density,
                vein_toggle: 0,
                vein_ridged: 0,
                vein_gap: 0,
            },
            surface_estimator: ProtoSurfaceEstimator {
                full_component_stack: seeded(self.surface.components),
                exact: true,
            },
            multi_noise: {
                let [temperature, vegetation, continents, erosion, depth, ridges] =
                    self.climate.roots;
                Arc::new(ProtoMultiNoiseRouter {
                    full_component_stack: seeded(self.climate.components),
                    temperature,
                    vegetation,
                    continents,
                    erosion,
                    depth,
                    ridges,
                })
            },
            vein: ProtoVeinRouter {
                full_component_stack: Box::default(),
                vein_toggle: 0,
                vein_ridged: 0,
                vein_gap: 0,
            },
        };
        let terrain = DatapackTerrain {
            functions: ProtoFunctionSet {
                full_component_stack: seeded(self.extra.components),
                outputs: self.outputs.into(),
            },
            flat: self.flat.into(),
            surface_level: self.surface_level,
            veins: self.veins.into(),
            spawn_outputs: self.spawn_outputs.into(),
            spawn_target: self.spawn_target.into(),
            gradient_hashes: self.gradient_hashes,
            ore_random: GlobalRandomConfig::named_deriver(
                random_config.seed,
                random_config.legacy_random_source,
                "minecraft:ore",
            ),
        };
        (routers, terrain)
    }
}
