use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use lodatium_data::biome::Biome;
use lodatium_data::dimension::Dimension;
use lodatium_data::noise_parameter::DoublePerlinNoiseParameters;
use lodatium_data::{Block, BlockStateId};
use lodatium_util::math::position::BlockPos;
use lodatium_util::math::vector3::Vector3;
use lodatium_util::random::{RandomImpl, xoroshiro128::Xoroshiro};
use lodatium_util::world_seed::Seed;
use serde_json::{Value, json};

use super::functions::{Compiler, VerticalAnchors};
use super::graph::{AXES_ALL, StackBuilder};
use super::{CompiledTerrain, PackCarvers, biome_table, pack_spawn_costs};
use crate::chunk_system::StagedChunkEnum;
use crate::generation::GlobalRandomConfig;
use crate::generation::datapack_worldgen::{
    DatapackWorldgenSnapshot, parse_biome_json, parse_noise_params_json, parse_noise_settings_json,
};
use crate::generation::generator::{VanillaGenerator, WorldGenerator};
use crate::generation::get_world_gen_with_datapack_settings;
use crate::generation::noise::router::chunk_noise_router::ChunkFunctionSet;
use crate::generation::noise::router::density_function::NoiseFunctionComponentRange;
use crate::generation::noise::router::density_volume::{DensityBuffer, DensityVolume};
use crate::generation::noise::router::multi_noise_sampler::MultiNoiseSampler;
use crate::generation::noise::router::proto_noise_router::{ProtoFunctionSet, ProtoNoiseRouters};
use crate::generation::proto_chunk::ProtoChunk;
use crate::generation::proto_chunk_test::surface_biomes;
use crate::world_info::GeneratorSettings;

const SEED: Seed = Seed(12345);
/// Has copper and iron veins.
const VEIN_CHUNK: (i32, i32) = (63, 63);

fn read_registry(name: &str) -> HashMap<String, Value> {
    fn read(root: &Path, directory: &Path, entries: &mut HashMap<String, Value>) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                read(root, &path, entries);
            } else {
                let id = path.strip_prefix(root).unwrap().with_extension("");
                let json = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                let id = id.to_str().unwrap().replace('\\', "/");
                entries.insert(format!("minecraft:{id}"), json);
            }
        }
    }
    let root = crate::vanilla_datapack_dir()
        .join("data/minecraft/worldgen")
        .join(name);
    let mut entries = HashMap::new();
    read(&root, &root, &mut entries);
    entries
}

/// Vanilla's own worldgen files, read the way a datapack's are.
fn vanilla_snapshot() -> DatapackWorldgenSnapshot {
    DatapackWorldgenSnapshot {
        noises: read_registry("noise")
            .into_iter()
            .map(|(id, json)| {
                let noise = parse_noise_params_json(&json).unwrap_or_else(|| panic!("noise {id}"));
                (id, noise)
            })
            .collect(),
        density_functions: read_registry("density_function"),
        material_rules: read_registry("material_rule"),
        material_conditions: read_registry("material_condition"),
        carvers: read_registry("carver"),
        ..Default::default()
    }
}

fn vanilla_settings(name: &str) -> Value {
    read_registry("noise_settings")
        .remove(&format!("minecraft:{name}"))
        .unwrap()
}

fn compile(
    settings: &Value,
    snapshot: &DatapackWorldgenSnapshot,
    dimension: Dimension,
) -> VanillaGenerator {
    let settings = parse_noise_settings_json("test:settings".to_owned(), settings).unwrap();
    VanillaGenerator::new_with_datapack_settings(SEED, dimension, &settings, snapshot, None, None)
        .unwrap_or_else(|error| panic!("{error}"))
}

fn compile_error(settings: &Value, snapshot: &DatapackWorldgenSnapshot) -> String {
    let settings = parse_noise_settings_json("test:settings".to_owned(), settings).unwrap();
    CompiledTerrain::compile(
        &settings,
        snapshot,
        &Dimension::OVERWORLD,
        biome_table(snapshot),
    )
    .map_or_else(|error| error.to_string(), |_| panic!("settings compiled"))
}

/// Runs a chunk up to and including carving, and returns its blocks after surface and carving.
fn build_chunk(generator: VanillaGenerator, x: i32, z: i32) -> [Vec<BlockStateId>; 2] {
    let world_gen = WorldGenerator::Noise(Arc::new(generator));
    let generator = world_gen.vanilla().unwrap();
    let mut chunk = ProtoChunk::new(x, z, &world_gen);
    chunk.step_to_biomes(generator);
    chunk.stage = StagedChunkEnum::StructureReferences;
    chunk.step_to_noise(generator);
    chunk.step_to_surface(generator, &surface_biomes(&world_gen, x, z));
    let blocks = |chunk: &ProtoChunk| {
        let bottom = i32::from(chunk.bottom_y());
        let mut blocks = Vec::new();
        for y in bottom..bottom + i32::from(chunk.height()) {
            for index in 0..256 {
                blocks.push(chunk.get_block_state(&Vector3::new(index & 15, y, index >> 4)));
            }
        }
        blocks
    };
    let surface = blocks(&chunk);
    chunk.step_to_carvers(generator);
    [surface, blocks(&chunk)]
}

#[test]
fn vanilla_noise_files_match_the_generated_parameters() {
    let snapshot = vanilla_snapshot();
    assert_eq!(snapshot.noises.len(), DoublePerlinNoiseParameters::COUNT);
    for (id, noise) in &snapshot.noises {
        let generated = DoublePerlinNoiseParameters::id_to_parameters(id).unwrap();
        assert_eq!(noise.first_octave, generated.first_octave, "{id}");
        assert_eq!(noise.amplitudes, generated.amplitudes, "{id}");
    }
}

/// Compares vanilla's files, compiled at runtime, with the routers generated at build time.
fn assert_matches_generated(name: &str, dimension: &Dimension, chunks: &[(i32, i32)]) {
    let snapshot = vanilla_snapshot();
    let settings = vanilla_settings(name);
    let compiled = || compile(&settings, &snapshot, dimension.clone());
    let generated = || VanillaGenerator::new_with_settings(SEED, dimension.clone(), Some(name));
    let (ours, theirs) = (compiled(), generated());

    assert_eq!(ours.settings.sea_level, theirs.settings.sea_level);
    assert_eq!(
        ours.settings.default_fluid.id,
        theirs.settings.default_fluid.id
    );
    // 26.4 files have no cell sizes, which now belong to each function.
    let bounds = |generator: &VanillaGenerator| {
        let shape = &generator.settings.shape;
        (shape.min_y, shape.height)
    };
    assert_eq!(bounds(&ours), bounds(&theirs));
    assert_eq!(
        ours.settings.aquifers_enabled,
        theirs.settings.aquifers_enabled
    );
    assert_eq!(ours.find_spawn_position(), theirs.find_spawn_position());

    let mut climates = (
        MultiNoiseSampler::generate(&ours.base_router.multi_noise),
        MultiNoiseSampler::generate(&theirs.base_router.multi_noise),
    );
    let mut heights = (HashMap::default(), HashMap::default());
    for i in -20..20 {
        let (x, y, z) = (i * 37, i, i * -53);
        assert_eq!(
            climates.0.sample(x, y, z).convert_to_list(),
            climates.1.sample(x, y, z).convert_to_list(),
            "climate at {x} {y} {z}"
        );
        assert_eq!(
            ours.sample_surface_height(x * 4, z * 4, &mut heights.0),
            theirs.sample_surface_height(x * 4, z * 4, &mut heights.1),
            "surface estimate at {x} {z}"
        );
    }

    for &(x, z) in chunks {
        let volume = DensityVolume::with_block_step(
            16,
            usize::from(ours.settings.shape.height),
            16,
            x * 16,
            i32::from(ours.settings.shape.min_y),
            z * 16,
        );
        let density = |generator: &VanillaGenerator| {
            let options =
                crate::generation::noise::router::chunk_density_function::ChunkNoiseFunctionBuilderOptions::new(
                    Vec::new(),
                    Vec::new(),
                    None,
                );
            let mut router =
                crate::generation::noise::router::chunk_noise_router::ChunkNoiseRouter::generate_without_veins(
                    &generator.base_router.noise,
                    &options,
                );
            let mut buffer = DensityBuffer::acquire(&volume);
            router.final_density_volume(&mut buffer, &volume);
            buffer
                .iter()
                .map(|value| value.to_bits())
                .collect::<Vec<_>>()
        };
        assert!(
            density(&ours) == density(&theirs),
            "density of chunk {x} {z}"
        );

        let ours = build_chunk(compiled(), x, z);
        let theirs = build_chunk(generated(), x, z);
        for (stage, (ours, theirs)) in ["surface", "carvers"].iter().zip(ours.iter().zip(&theirs)) {
            let name = |id: &BlockStateId| id.to_state().id.to_block().name;
            let different: Vec<_> = ours
                .iter()
                .zip(theirs)
                .enumerate()
                .filter(|(_, (ours, theirs))| ours != theirs)
                .map(|(i, (ours, theirs))| (i % 16, i / 256, i / 16 % 16, name(ours), name(theirs)))
                .collect();
            assert!(
                different.is_empty(),
                "{} blocks differ in {stage} of chunk {x} {z} (x, y from the bottom, z, ours, generated): {:?}",
                different.len(),
                &different[..different.len().min(12)]
            );
        }
    }
}

#[test]
fn compiled_overworld_matches_the_generated_one() {
    assert_matches_generated(
        "overworld",
        &Dimension::OVERWORLD,
        &[(0, 0), (-595, 544), VEIN_CHUNK],
    );
}

#[test]
fn compiled_large_biomes_match_the_generated_ones() {
    assert_matches_generated("large_biomes", &Dimension::OVERWORLD, &[(7, -4)]);
}

#[test]
fn compiled_amplified_matches_the_generated_one() {
    assert_matches_generated("amplified", &Dimension::OVERWORLD, &[(7, -4)]);
}

#[test]
fn compiled_nether_matches_the_generated_one() {
    assert_matches_generated("nether", &Dimension::THE_NETHER, &[(0, 0), (31, -17)]);
}

#[test]
fn compiled_end_matches_the_generated_one() {
    assert_matches_generated("end", &Dimension::THE_END, &[(0, 0), (80, 80)]);
}

#[test]
fn settings_mixing_both_schemas_keep_their_terrain() {
    let settings = json!({
        "sea_level": 0, "aquifers": false, "legacy_random_source": false,
        "default_block": {"Name": "minecraft:emerald_block"},
        "default_fluid": {"Name": "minecraft:water"},
        "noise": {"min_y": 0, "height": 128},
        "noise_router": {"final_density": {
            "type": "minecraft:y_clamped_gradient",
            "from_y": 0, "to_y": 64, "from_value": 1.0, "to_value": -1.0
        }},
        "material_rule": {
            "type": "minecraft:condition", "if_true": "minecraft:on_floor",
            "then_run": {
                "type": "minecraft:block", "result_state": {"Name": "minecraft:moss_block"}
            }
        }
    });
    let generator = compile(&settings, &vanilla_snapshot(), Dimension::OVERWORLD);
    let [_, blocks] = build_chunk(generator, 0, 0);
    assert!(blocks.contains(&Block::EMERALD_BLOCK.default_state.id));
    assert!(blocks.contains(&Block::MOSS_BLOCK.default_state.id));
}

/// The vanilla overworld in the schema 26.4 replaced, with its veins next to the surface rule.
#[test]
fn settings_of_older_versions_make_the_same_terrain() {
    let snapshot = vanilla_snapshot();
    let new = vanilla_settings("overworld");
    let noise =
        |name: &str| json!({"type": "noise", "noise": name, "xz_scale": 1.0, "y_scale": 1.0});
    let mut router = new["noise_router"].clone();
    for (name, function) in [
        ("barrier", new["aquifers"]["barrier"].clone()),
        (
            "fluid_level_floodedness",
            new["aquifers"]["fluid_level_floodedness"].clone(),
        ),
        (
            "fluid_level_spread",
            new["aquifers"]["fluid_level_spread"].clone(),
        ),
        ("lava", new["aquifers"]["lava"].clone()),
        (
            "preliminary_surface_level",
            json!("minecraft:overworld/preliminary_surface_level"),
        ),
        ("vein_toggle", json!("minecraft:overworld/ore_vein/toggle")),
        (
            "vein_ridged",
            json!({"type": "mul", "argument1": -1.0, "argument2": "overworld/ore_vein/mask"}),
        ),
        ("vein_gap", noise("minecraft:ore_gap")),
    ] {
        router[name] = function;
    }
    let point = |weirdness: Value| {
        json!({
            "temperature": [-1.0, 1.0], "humidity": [-1.0, 1.0], "continentalness": [-0.11, 1.0],
            "erosion": [-1.0, 1.0], "depth": 0.0, "weirdness": weirdness, "offset": 0.0
        })
    };
    let old = json!({
        "noise": {"min_y": -64, "height": 384, "size_horizontal": 1, "size_vertical": 2},
        "sea_level": 63,
        "default_block": {"Name": "minecraft:stone"},
        "default_fluid": {"Name": "minecraft:water", "Properties": {"level": "0"}},
        "aquifers_enabled": true,
        "ore_veins_enabled": true,
        "disable_mob_generation": false,
        "legacy_random_source": false,
        "noise_router": router,
        "spawn_target": [point(json!([-1.0, -0.16])), point(json!([0.16, 1.0]))],
        "surface_rule": {"type": "minecraft:sequence", "sequence": [
            "minecraft:bedrock_floor",
            {
                "type": "minecraft:condition",
                "if_true": {"type": "minecraft:above_preliminary_surface"},
                "then_run": "minecraft:overworld/surface"
            },
            "minecraft:overworld/underground"
        ]}
    });
    let ours = compile(&old, &snapshot, Dimension::OVERWORLD);
    let theirs = VanillaGenerator::new_with_settings(SEED, Dimension::OVERWORLD, Some("overworld"));
    assert_eq!(ours.find_spawn_position(), theirs.find_spawn_position());
    let (x, z) = VEIN_CHUNK;
    let ours = build_chunk(ours, x, z);
    let theirs = build_chunk(theirs, x, z);
    for vein_block in [Block::GRANITE, Block::TUFF] {
        assert!(theirs[0].contains(&vein_block.default_state.id));
    }
    assert_eq!(ours, theirs);
}

/// Settings with everything 26.4 requires around `final_density` and `material_rule`.
fn custom_settings(final_density: &Value, material_rule: &Value) -> Value {
    json!({
        "noise": {"min_y": -64, "height": 384},
        "sea_level": 40,
        "default_fluid": "minecraft:water",
        "disable_mob_generation": false,
        "legacy_random_source": false,
        "noise_router": {
            "temperature": 0.0, "vegetation": 0.0, "continents": 0.0, "erosion": 0.0,
            "depth": 0.0, "ridges": 0.0, "chunk_surface_level": 0.0,
            "final_density": final_density
        },
        "material_rule": material_rule,
        "spawn_target": []
    })
}

fn stone() -> Value {
    json!({"type": "block", "result_state": "minecraft:stone"})
}

/// Solid up to about `top`, with some noise on it.
fn hills(top: i32) -> Value {
    json!({
        "type": "add",
        "left": {"type": "interpolated", "argument": {"type": "flat_cache", "argument": {
            "type": "mul",
            "argument1": 0.1,
            "argument2": {
                "type": "old_blended_noise", "xz_scale": 0.25, "y_scale": 0.125,
                "xz_factor": 80.0, "y_factor": 160.0, "smear_scale_multiplier": 8.0
            }
        }}},
        "right": {"type": "add", "left": {"type": "beardifier"}, "right": {
            "type": "y_clamped_gradient",
            "from_y": top - 64, "to_y": top + 64, "from_value": 1.0, "to_value": -1.0
        }}
    })
}

#[test]
fn custom_density_moves_terrain_and_structures() {
    let settings = GeneratorSettings::Compound(custom_settings(&hills(200), &stone()));
    let world_gen = get_world_gen_with_datapack_settings(
        SEED,
        Dimension::OVERWORLD,
        false,
        Vec::new(),
        String::new(),
        Some(&settings),
        None,
        None,
    );
    let WorldGenerator::Hybrid(hybrid) = &*world_gen else {
        panic!("custom settings fell back to vanilla");
    };
    let mut chunk = ProtoChunk::new(3, -2, &world_gen);
    hybrid.run_biomes(&mut chunk);
    chunk.stage = StagedChunkEnum::StructureReferences;
    assert!(hybrid.run_noise(&mut chunk));

    world_gen
        .with_structure_context(|context| {
            for (x, z) in [(0, 0), (5, 11), (15, 15)] {
                let height = chunk.top_block_height_exclusive(x, z);
                assert!((180..220).contains(&height), "terrain at {height}");
                assert_eq!(
                    context.height_sampler.estimate_height(48 + x, -32 + z),
                    height
                );
                let base = hybrid.base.as_ref().unwrap();
                assert_eq!(
                    base.structure_surface(48 + x, -32 + z),
                    Ok(Some(height - 1))
                );
            }
        })
        .unwrap();
}

#[test]
fn datapack_ore_veins_follow_their_own_functions() {
    let vein = json!({
        "type": "ore_vein",
        "ore_block": "minecraft:orange_terracotta",
        "raw_ore_block": "minecraft:raw_iron_block",
        "filler_block": "minecraft:red_terracotta",
        "raw_ore_chance": 0.0,
        "density": {
            "type": "range_choice", "input": gradient_y(),
            "min_inclusive": 10.0, "max_exclusive": 14.0,
            "when_in_range": 1.0, "when_out_of_range": -1.0
        },
        "richness": {
            "type": "range_choice", "input": gradient_y(),
            "min_inclusive": 12.0, "max_exclusive": 14.0,
            "when_in_range": 1.0, "when_out_of_range": -1.0
        },
        "filler_gap": -1.0
    });
    // The part above y=20 matches no rule, which leaves it empty.
    let rule = json!({"type": "sequence", "sequence": [vein, {
        "type": "condition",
        "if_true": {"type": "not", "invert": {
            "type": "y_above", "anchor": {"absolute": 20},
            "surface_depth_multiplier": 0, "add_stone_depth": false
        }},
        "then_run": stone()
    }]});
    let settings = custom_settings(&hills(100), &rule);
    let generator = compile(
        &settings,
        &DatapackWorldgenSnapshot::default(),
        Dimension::OVERWORLD,
    );
    let [surface, _] = build_chunk(generator, 0, 0);
    let block_at = |y: i32| surface[((y + 64) * 256 + 77) as usize];
    for (y, block) in [
        (9, Block::STONE),
        (10, Block::RED_TERRACOTTA),
        (11, Block::RED_TERRACOTTA),
        (12, Block::ORANGE_TERRACOTTA),
        (13, Block::ORANGE_TERRACOTTA),
        (14, Block::STONE),
        (19, Block::STONE),
        (20, Block::AIR),
        (60, Block::AIR),
    ] {
        assert_eq!(block_at(y), block.default_state.id, "block at y={y}");
    }
}

#[test]
fn three_dimensional_noise_thresholds_change_with_height() {
    let column = |is_3d: bool| {
        let rule = json!({"type": "sequence", "sequence": [{
            "type": "condition",
            "if_true": {
                "type": "noise_threshold", "noise": "minecraft:ice_cave_gradient",
                "min_threshold": 0.0, "max_threshold": 100.0, "is_3d": is_3d
            },
            "then_run": {"type": "block", "result_state": "minecraft:calcite"}
        }, stone()]});
        let settings = custom_settings(&hills(100), &rule);
        let snapshot = DatapackWorldgenSnapshot::default();
        let [surface, _] = build_chunk(compile(&settings, &snapshot, Dimension::OVERWORLD), 0, 0);
        let mut column: Vec<_> = (0..140).map(|y| surface[y * 256 + 77]).collect();
        column.dedup();
        column.len()
    };
    assert_eq!(column(false), 1);
    assert!(column(true) > 1);
}

fn gradient_y() -> Value {
    json!({
        "type": "gradient", "axis": "y", "from_coordinate": -64, "from_value": -64.0,
        "to_coordinate": 320, "to_value": 320.0
    })
}

#[test]
fn unusable_settings_name_the_entry_at_fault() {
    let mut snapshot = DatapackWorldgenSnapshot::default();
    for (id, json) in [
        (
            "test:broken",
            json!({"type": "add", "left": 1.0, "right": "test:missing"}),
        ),
        ("test:loop", json!({"type": "abs", "input": "test:back"})),
        ("test:back", json!({"type": "cache", "input": "test:loop"})),
        (
            "test:odd",
            json!({"type": "minecraft:sideways", "input": 1.0}),
        ),
    ] {
        snapshot.density_functions.insert(id.to_owned(), json);
    }
    for (function, problem) in [
        ("test:broken", "test:missing"),
        ("test:loop", "test:loop"),
        ("test:odd", "sideways"),
    ] {
        let error = compile_error(&custom_settings(&json!(function), &stone()), &snapshot);
        assert!(error.contains(problem), "{error}");
    }

    let error = compile_error(
        &custom_settings(&json!(1.0), &json!("test:rule")),
        &snapshot,
    );
    assert!(error.contains("test:rule"), "{error}");
}

#[test]
fn values_outside_the_vanilla_codecs_are_refused() {
    let top_surface = |lower_bound: i32| {
        json!({
            "type": "find_top_surface", "density": 1.0, "upper_bound": 0.0,
            "lower_bound": lower_bound, "cell_height": 8
        })
    };
    let vein = json!({
        "type": "ore_vein", "ore_block": "minecraft:stone", "raw_ore_block": "minecraft:stone",
        "filler_block": "minecraft:stone", "raw_ore_chance": 1.5, "density": 1.0,
        "richness": 1.0, "filler_gap": 1.0
    });
    let anchored = json!({
        "type": "gradient", "axis": "y", "from_coordinate": {"above_bottom": i32::MAX},
        "from_value": 0.0, "to_coordinate": {"below_top": i32::MIN}, "to_value": 1.0
    });
    let shaped = |min_y: i32, height: i32| {
        let mut settings = custom_settings(&json!(1.0), &stone());
        settings["noise"] = json!({"min_y": min_y, "height": height});
        settings
    };
    let mut spawn = custom_settings(&json!(1.0), &stone());
    spawn["spawn_target"] = json!([{"test:one": 1e30}]);
    let mut snapshot = DatapackWorldgenSnapshot::default();
    snapshot
        .density_functions
        .insert("test:one".to_owned(), json!(1.0));
    for (settings, problem) in [
        (
            custom_settings(&top_surface(i32::MIN), &stone()),
            "lower_bound",
        ),
        (custom_settings(&top_surface(4063), &stone()), "lower_bound"),
        (custom_settings(&anchored, &stone()), "above_bottom"),
        (custom_settings(&json!(1.0), &vein), "raw_ore_chance"),
        (shaped(-60, 384), "min_y"),
        (shaped(-64, 100), "height"),
        (shaped(0, 4080), "height"),
        (shaped(i32::MAX - 15, i32::MAX - 15), "min_y"),
        (spawn, "`min`"),
    ] {
        let error = compile_error(&settings, &snapshot);
        assert!(error.contains(problem), "{problem}: {error}");
    }
    let mut worded = custom_settings(&json!(1.0), &stone());
    worded["noise"]["min_y"] = json!("bottom");
    let error = parse_noise_settings_json("test:settings".to_owned(), &worded).unwrap_err();
    assert!(error.contains("min_y"), "{error}");
    let octaves = |count: i32| json!({"base_octave": -3, "octave_count": count});
    assert!(parse_noise_params_json(&octaves(32)).is_some());
    assert!(parse_noise_params_json(&octaves(33)).is_none());
}

fn above(y: i32) -> Value {
    json!({
        "type": "y_above", "anchor": {"absolute": y},
        "surface_depth_multiplier": 0, "add_stone_depth": false
    })
}

/// Settings whose lists name a chain of functions and one of rules, shortest first, so every
/// entry finds the one it uses already read.
fn listed_chains(functions: usize, rules: usize) -> (Value, DatapackWorldgenSnapshot) {
    let mut snapshot = DatapackWorldgenSnapshot::default();
    let id = |i: usize| format!("test:e{i}");
    snapshot.density_functions.insert(id(0), gradient_y());
    for i in 1..functions {
        let function = json!({"type": "abs", "input": id(i - 1)});
        snapshot.density_functions.insert(id(i), function);
    }
    snapshot.material_rules.insert(id(0), stone());
    for i in 1..rules {
        let rule = json!({"type": "condition", "if_true": above(-64), "then_run": id(i - 1)});
        snapshot.material_rules.insert(id(i), rule);
    }
    let density = json!({
        "type": "interval_select", "input": gradient_y(),
        "functions": (0..functions).map(id).collect::<Vec<_>>(),
        "thresholds": (1..functions).map(|i| i as f64 - 60.0).collect::<Vec<_>>()
    });
    // The list never applies, so the longest rule is the one that runs.
    let list = json!({"type": "sequence", "sequence": (0..rules).map(id).collect::<Vec<_>>()});
    let rule = json!({"type": "sequence", "sequence": [
        {"type": "condition", "if_true": above(2000), "then_run": list}, id(rules - 1)
    ]});
    (custom_settings(&density, &rule), snapshot)
}

#[test]
fn entries_read_earlier_count_towards_the_nesting_limit() {
    on_small_stack(|| {
        let (settings, snapshot) = listed_chains(5000, 5000);
        let error = compile_error(&settings, &snapshot);
        assert!(error.contains("functions are nested too deeply"), "{error}");
        let rules = custom_settings(&json!(1.0), &settings["material_rule"]);
        let error = compile_error(&rules, &snapshot);
        assert!(error.contains("rules are nested too deeply"), "{error}");
    });
}

#[test]
fn the_deepest_accepted_nesting_fits_on_a_small_stack() {
    on_small_stack(|| {
        let (settings, snapshot) = listed_chains(190, 60);
        build_chunk(compile(&settings, &snapshot, Dimension::OVERWORLD), 0, 0);

        let mut density = gradient_y();
        for _ in 0..185 {
            density = json!({
                "type": "interval_select", "input": gradient_y(), "thresholds": [400.0],
                "functions": [density, 1.0]
            });
        }
        let mut rule = json!({
            "type": "ore_vein", "ore_block": "minecraft:stone", "raw_ore_block": "minecraft:stone",
            "filler_block": "minecraft:stone", "raw_ore_chance": 0.0, "density": density,
            "richness": 1.0, "filler_gap": 1.0
        });
        for _ in 0..120 {
            rule = json!({
                "type": "condition", "then_run": rule,
                "if_true": {"type": "not", "invert": {"type": "hole"}}
            });
        }
        let settings = custom_settings(&hills(100), &rule);
        build_chunk(compile(&settings, &snapshot, Dimension::OVERWORLD), 0, 0);
    });
}

fn on_small_stack(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(test)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn deep_nesting_is_an_error_on_a_small_stack() {
    // References nest without limit in JSON terms: each file is shallow.
    let mut snapshot = DatapackWorldgenSnapshot::default();
    for i in 0..2000 {
        let next = if i == 1999 {
            json!(1.0)
        } else {
            json!(format!("test:f{}", i + 1))
        };
        snapshot.density_functions.insert(
            format!("test:f{i}"),
            json!({"type": "square", "input": next}),
        );
    }
    on_small_stack(move || {
        let error = compile_error(&custom_settings(&json!("test:f0"), &stone()), &snapshot);
        assert!(error.contains("nested too deeply"), "{error}");
    });
}

#[test]
fn values_past_the_integer_range_wrap_like_in_java() {
    let mut snapshot = DatapackWorldgenSnapshot::default();
    // The square of this distance fits, and what the spawn search multiplies it to does not.
    snapshot
        .density_functions
        .insert("test:far".to_owned(), json!(100_000.0));
    for sign in [-1.0, 1.0] {
        let mut huge = json!({"type": "add", "right": 3.0 * sign, "left": {
            "type": "noise", "noise": "minecraft:surface", "xz_scale": 9.0, "y_scale": 9.0
        }});
        for _ in 0..5 {
            huge = json!({"type": "mul", "left": huge, "right": 1_000_000.0});
        }
        snapshot
            .density_functions
            .insert("test:huge".to_owned(), huge);
        let huge = json!("test:huge");
        let offsets = |kind: &str| {
            json!({
                "type": kind, "offset": i32::MAX, "surface_depth_multiplier": 20,
                "add_stone_depth": true, "add_surface_depth": true,
                "secondary_depth_range": i32::MAX, "surface_type": "floor"
            })
        };
        // Nothing is placed before the last rule, so that every condition is tested.
        let nothing = json!({"type": "condition", "if_true": above(2000), "then_run": stone()});
        let when = |condition: Value| json!({"type": "condition", "if_true": condition, "then_run": nothing});
        let rule = json!({"type": "sequence", "sequence": [
            when(offsets("water")),
            when(offsets("stone_depth")),
            when(json!({"type": "above_preliminary_surface"})),
            stone()
        ]});
        let mut settings = custom_settings(&hills(60), &rule);
        settings["sea_level"] = json!(if sign < 0.0 { i32::MIN } else { i32::MAX });
        for channel in settings["noise_router"]
            .as_object_mut()
            .unwrap()
            .values_mut()
        {
            if channel.is_number() {
                *channel = huge.clone();
            }
        }
        settings["aquifers"] = json!({
            "barrier": huge, "fluid_level_floodedness": 0.5, "fluid_level_spread": huge,
            "lava": huge, "exclusion": -1.0,
            // Only far away around this chunk, or the aquifer has nothing to do in it.
            "surface_level": {
                "type": "range_choice", "min_inclusive": -32.0, "max_exclusive": 48.0,
                "when_in_range": 60.0, "when_out_of_range": huge,
                "input": {
                    "type": "gradient", "axis": "x", "from_coordinate": -64, "to_coordinate": 64,
                    "from_value": -64.0, "to_value": 64.0
                }
            }
        });
        settings["spawn_target"] = json!([{"test:huge": [-2.0, 2.0], "test:far": 0.0}]);
        let generator = compile(&settings, &snapshot, Dimension::OVERWORLD);
        // The climate is as far off everywhere, which leaves the distance to the origin.
        assert_eq!(generator.find_spawn_position(), BlockPos::ZERO);
        build_chunk(generator, 0, 0);
    }

    let far = |x: i32| Vector3::new(x, -3, -30_000_000);
    for function in [
        json!({
            "type": "distance_to_point", "metric": "chebyshev",
            "point": [i32::MIN, i32::MAX, i32::MAX]
        }),
        json!({
            "type": "find_top_surface", "density": -1.0, "upper_bound": "test:huge",
            "lower_bound": -64, "cell_height": 1 << 30
        }),
        json!({
            "type": "domain_warp", "offset_x": "test:huge", "offset_y": "test:huge",
            "input": {
                "type": "noise", "noise": "minecraft:surface", "xz_scale": 3.0, "y_scale": 2.0
            }
        }),
    ] {
        let set = function_set_with(&function, &snapshot);
        ChunkFunctionSet::generate(&set).sample(0, &far(30_000_000));
    }
}

#[test]
fn reversed_gradients_tile_like_in_java() {
    let sample = |tiling: &str, from: i32, to: i32, x: i32| {
        let set = function_set(&json!({
            "type": "gradient", "axis": "x", "tiling": tiling, "from_coordinate": from,
            "from_value": 0.0, "to_coordinate": to, "to_value": 1.0
        }));
        ChunkFunctionSet::generate(&set).sample(0, &Vector3::new(x, 0, 0))
    };
    // Worked out by hand from Java's `Math.floorMod` and `Math.floorDiv`.
    for (tiling, x, expected) in [
        ("clamp_to_edge", 5, 0.5),
        ("repeat", 5, 0.5),
        ("repeat", 12, 0.8),
        ("repeat", -3, 0.3),
        ("mirrored_repeat", 8, 0.2),
        ("mirrored_repeat", 12, 0.2),
        ("mirrored_repeat", -3, 0.7),
    ] {
        let value = sample(tiling, 10, 0, x);
        assert!((value - expected).abs() < 1e-5, "{tiling} at {x}: {value}");
    }
    // The distance from the start wraps to `i32::MIN`, which -1 cannot divide in Rust.
    for tiling in ["repeat", "mirrored_repeat"] {
        assert_eq!(sample(tiling, i32::MAX, i32::MAX - 1, -1).to_bits(), 0);
    }
}

/// Seeds a single function, sampled without its caches being shared.
fn function_set(json: &Value) -> ProtoFunctionSet {
    function_set_with(json, &DatapackWorldgenSnapshot::default())
}

fn function_set_with(json: &Value, snapshot: &DatapackWorldgenSnapshot) -> ProtoFunctionSet {
    let anchors = VerticalAnchors {
        min_y: -64,
        height: 384,
        sea_level: 63,
    };
    let mut compiler = Compiler::new(snapshot, anchors, (4, 8));
    let function = compiler
        .function(json)
        .unwrap_or_else(|error| panic!("{error}"));
    let function = compiler.graph.slice_uniform_axes(function, AXES_ALL);
    let mut builder = StackBuilder::new(&compiler.graph, &compiler.noises);
    let output = builder.push(function);
    ProtoFunctionSet {
        full_component_stack: ProtoNoiseRouters::generate_stack(
            builder.finish().into_iter(),
            &GlobalRandomConfig::new(SEED.0, false),
        ),
        outputs: Box::new([output]),
    }
}

fn assert_volume_matches_points(json: &Value, volume: &DensityVolume) {
    let set = function_set(json);
    let mut buffer = DensityBuffer::acquire(volume);
    ChunkFunctionSet::generate(&set).sample_volume(0, &mut buffer, volume);
    let mut points = ChunkFunctionSet::generate(&set);
    for z in 0..volume.size_z {
        for x in 0..volume.size_x {
            for y in 0..volume.size_y {
                let pos = Vector3::new(volume.block_x(x), volume.block_y(y), volume.block_z(z));
                let point = points.sample(0, &pos);
                let filled = buffer[volume.index_unchecked(x, y, z)];
                assert!(
                    (point - filled).abs() < 1e-4,
                    "{json} at {pos:?} in {volume:?}: {point} and {filled}"
                );
            }
        }
    }
}

fn test_volumes() -> [DensityVolume; 5] {
    [
        DensityVolume::with_block_step(16, 24, 16, -16, -8, 32),
        DensityVolume::with_block_step(5, 7, 3, -3, 5, 9),
        DensityVolume::with_block_step(1, 1, 1, 3, -5, 7),
        DensityVolume::new(5, 9, 5, -16, -8, 32, 4, 8, 4),
        DensityVolume::new(3, 4, 3, 1, 2, 3, 3, 5, 7),
    ]
}

#[test]
fn every_upscale_mode_fills_volumes_like_points() {
    let input = json!({
        "type": "noise", "noise": "minecraft:surface", "xz_scale": 3.0, "y_scale": 2.0
    });
    for mode in [
        "nearest_neighbor",
        "interpolate_linear",
        "interpolate_cosine",
        "interpolate_cubic",
        "b_spline_cubic",
    ] {
        for [x, y, z] in [[4, 8, 4], [3, 1, 8], [16, 4, 2]] {
            let axis = |cell_size: i32| json!({"cell_size": cell_size, "mode": mode});
            let json = json!({
                "type": "upscale", "input": input, "x": axis(x), "y": axis(y), "z": axis(z)
            });
            for volume in &test_volumes() {
                assert_volume_matches_points(&json, volume);
            }
        }
    }
}

#[test]
fn cubic_upscale_keeps_a_straight_slope() {
    // Every mode but nearest reproduces a line between its samples.
    for mode in ["interpolate_linear", "interpolate_cubic", "b_spline_cubic"] {
        let axis = json!({"cell_size": 8, "mode": mode});
        let set = function_set(&json!({
            "type": "upscale", "input": gradient_y(), "x": axis, "y": axis, "z": axis
        }));
        let mut functions = ChunkFunctionSet::generate(&set);
        for y in 0..32 {
            let value = functions.sample(0, &Vector3::new(1, y, 2));
            assert!((value - y as f32).abs() < 1e-3, "{mode} at {y}: {value}");
        }
    }
}

#[test]
fn domain_warp_samples_the_moved_position() {
    let warp = |offset: f64| {
        json!({
            "type": "domain_warp",
            "input": {
                "type": "noise", "noise": "minecraft:surface", "xz_scale": 3.0, "y_scale": 2.0
            },
            "offset_x": {"type": "mul", "left": offset, "right": {
                "type": "noise", "noise": "minecraft:gravel", "xz_scale": 9.0, "y_scale": 9.0
            }},
            "offset_z": -3.7
        })
    };
    // The far offset is past the point where one volume around all positions pays off.
    for offset in [6.0, 5000.0] {
        for volume in &test_volumes() {
            assert_volume_matches_points(&warp(offset), volume);
        }
    }
    let set = function_set(&json!({
        "type": "domain_warp", "input": gradient_y(), "offset_y": 10.9
    }));
    let value = ChunkFunctionSet::generate(&set).sample(0, &Vector3::new(0, 5, 0));
    assert!((value - 15.0).abs() < 1e-4, "{value}");
}

#[test]
fn value_ranges_hold_for_functions_that_leave_their_inputs_range() {
    // `min` and `max` skip an argument its range rules out, so a wrong range changes values.
    let noise = json!({
        "type": "noise", "noise": "minecraft:surface", "xz_scale": 5.0, "y_scale": 5.0
    });
    let shifted = json!({"type": "add", "left": noise, "right": 3.0});
    let positive = json!({
        "type": "add", "left": {"type": "mul", "left": noise, "right": 0.1}, "right": 0.5
    });
    let mut wrong = Vec::new();
    for inner in [
        json!({"type": "square", "input": positive}),
        json!({"type": "reciprocal", "input": shifted}),
        json!({"type": "div", "left": noise, "right": shifted}),
        json!({"type": "pow", "base": shifted, "exponent": 1.7}),
        json!({"type": "pow", "base": 2.0, "exponent": noise}),
        json!({"type": "lerp", "alpha": shifted, "first": noise, "second": 1.0}),
        json!({"type": "round", "input": noise, "multiple": 0.75}),
        json!({"type": "mul", "left": noise, "right": shifted}),
    ] {
        let set = function_set(&inner);
        let component = &set.full_component_stack[set.outputs[0]];
        let mut functions = ChunkFunctionSet::generate(&set);
        let mut random = Xoroshiro::from_seed(1);
        for _ in 0..2000 {
            let mut coordinate = || random.next_bounded_i32(4000) - 2000;
            let pos = Vector3::new(coordinate(), coordinate(), coordinate());
            let value = functions.sample(0, &pos);
            if !(component.min()..=component.max()).contains(&value) {
                wrong.push(format!(
                    "{inner} returns {value} outside of {}..={}",
                    component.min(),
                    component.max()
                ));
                break;
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

fn add_biome(snapshot: &mut DatapackWorldgenSnapshot, id: u8, name: &str, json: &Value) {
    let attributes = json["attributes"].clone();
    snapshot.biome_attributes.insert(id, attributes);
    let definition = parse_biome_json(id, name.to_owned(), json);
    snapshot.biomes.insert(id, definition);
}

#[test]
fn vanilla_biome_files_match_the_generated_biomes() {
    let mut snapshot = DatapackWorldgenSnapshot::default();
    let files = read_registry("biome");
    for (name, json) in &files {
        let biome = Biome::from_name(super::functions::strip_minecraft(name)).unwrap();
        add_biome(&mut snapshot, biome.id, name, json);
    }
    let table = biome_table(&snapshot);
    for &id in snapshot.biomes.keys() {
        let (ours, theirs) = (table[usize::from(id)], Biome::from_id(id).unwrap());
        let name = theirs.registry_id;
        assert_eq!(ours.registry_id, name);
        assert_eq!(
            format!("{:?}", ours.weather),
            format!("{:?}", theirs.weather),
            "{name}"
        );
        assert_eq!(ours.features, theirs.features, "{name}");
        assert_eq!(
            ours.creature_spawn_probability.to_bits(),
            theirs.creature_spawn_probability.to_bits(),
            "{name}"
        );
        let booleans = [ours, theirs].map(|biome| {
            let mut booleans: Vec<_> = biome
                .boolean_attributes
                .iter()
                .map(|(attribute, value)| (attribute.name(), *value))
                .collect();
            booleans.sort_unstable();
            booleans
        });
        assert_eq!(booleans[0], booleans[1], "{name}");
        let spawners = |biome: &Biome| format!("{:?}", biome.spawners).replace("minecraft:", "");
        assert_eq!(spawners(ours), spawners(theirs), "{name}");
        for (entity, theirs) in theirs.spawn_costs.entries() {
            let ours = pack_spawn_costs(&snapshot, id, entity).unwrap();
            assert_eq!(
                format!("{ours:?}"),
                format!("{theirs:?}"),
                "{entity} in {name}"
            );
        }
    }
}

#[test]
fn unreadable_spawns_leave_the_rest_of_the_biome() {
    let mut snapshot = DatapackWorldgenSnapshot::default();
    let spawner = |entity: &str, count: Value| json!({"type": entity, "weight": 5, "count": count});
    let json = json!({"attributes": {
        "gameplay/natural_mob_spawns": {
            "spawns_by_category": {"creature": [
                spawner("test:unicorn", json!(1)),
                spawner("minecraft:cow", json!({"type": "uniform", "min_inclusive": 4, "max_inclusive": 2})),
                spawner("minecraft:llama", json!({"type": "uniform", "min_inclusive": 2, "max_inclusive": 3})),
                spawner("minecraft:item", json!(1)),
            ]},
            "spawn_costs": {"minecraft:vex": {"energy_budget": 0.2, "charge": 0.5}}
        },
        // At 1 the spawner would never stop.
        "minecraft:gameplay/creature_world_gen_spawn_probability": 1.0
    }});
    add_biome(&mut snapshot, 200, "test:meadow", &json);
    let biome = biome_table(&snapshot)[200];
    let creatures: Vec<_> = biome
        .spawners
        .creature
        .iter()
        .map(|spawner| (spawner.r#type, spawner.min_count, spawner.max_count))
        .collect();
    assert_eq!(creatures, [("llama", 2, 3), ("pig", 1, 1)]);
    assert!(pack_spawn_costs(&snapshot, 200, "vex").is_some());
    assert!(biome.creature_spawn_probability < 1.0);
}

const OVERWORLD_ANCHORS: VerticalAnchors = VerticalAnchors {
    min_y: -64,
    height: 384,
    sea_level: 63,
};

/// One wide room around `y`, in every chunk.
fn pit(y: &Value) -> Value {
    json!({
        "type": "cave", "probability": 1.0, "count": 1, "y": y, "thickness": 4.0,
        "room_vertical_radius_multiplier": 1.0, "horizontal_radius_multiplier": 1.0,
        "vertical_radius_multiplier": 1.0, "floor_level": -1.0
    })
}

#[test]
fn datapacks_replace_and_add_carvers() {
    let settings = custom_settings(&hills(200), &stone());
    let carved_heights = |snapshot: &DatapackWorldgenSnapshot| {
        let generator = compile(&settings, snapshot, Dimension::OVERWORLD);
        let [surface, carved] = build_chunk(generator, 0, 0);
        let mut heights: Vec<i32> = surface
            .iter()
            .zip(&carved)
            .enumerate()
            .filter(|(_, (before, after))| before != after)
            .map(|(index, _)| index as i32 / 256 - 64)
            .collect();
        heights.dedup();
        heights
    };

    let mut never = pit(&json!({"absolute": 0}));
    never["probability"] = json!(0.0);
    let mut snapshot = DatapackWorldgenSnapshot::default();
    for name in ["cave_extra_underground", "canyon"] {
        snapshot
            .carvers
            .insert(format!("minecraft:{name}"), never.clone());
    }
    let pit = pit(&json!({"type": "constant", "value": {"absolute": 120}}));
    snapshot
        .carvers
        .insert("minecraft:cave".to_owned(), pit.clone());
    let heights = carved_heights(&snapshot);
    assert!(
        heights.contains(&120) && !heights.contains(&20),
        "{heights:?}"
    );

    // A carver's place in the list seeds it, whether or not the ones before it can be used.
    let with_list = |list: Value| {
        let mut snapshot = DatapackWorldgenSnapshot::default();
        snapshot.carvers.insert("test:pit".to_owned(), pit.clone());
        snapshot
            .carvers
            .insert("test:never".to_owned(), never.clone());
        for (name, json) in read_registry("biome") {
            let id = Biome::from_name(super::functions::strip_minecraft(&name))
                .unwrap()
                .id;
            let mut json = json;
            json["carvers"] = list.clone();
            add_biome(&mut snapshot, id, &name, &json);
        }
        let generator = compile(&settings, &snapshot, Dimension::OVERWORLD);
        build_chunk(generator, 0, 0)
    };
    let second = with_list(json!(["test:never", "test:pit"]));
    let carves = second[0] != second[1];
    // A failed `assert_eq!` would print whole chunks.
    let carves_as_second = |list: Value| with_list(list) == second;
    assert!(carves);
    assert!(carves_as_second(json!(["test:missing", "test:pit"])));
    assert!(carves_as_second(json!(["test:never", pit.clone()])));
    assert!(!carves_as_second(json!("test:pit")));
}

#[test]
fn carver_heights_draw_like_in_java() {
    use lodatium_util::random::{RandomGenerator, legacy_rand::LegacyRand};

    let anchor = |y: i32| json!({"absolute": y});
    let sample = |y: &Value| {
        let mut snapshot = DatapackWorldgenSnapshot::default();
        snapshot
            .carvers
            .insert("minecraft:nether_cave".to_owned(), pit(y));
        let biomes = std::iter::once(u16::from(Biome::NETHER_WASTES.id)).collect();
        let carvers = PackCarvers::new(&snapshot, &biomes, OVERWORLD_ANCHORS).unwrap();
        let mut random = RandomGenerator::Legacy(LegacyRand::from_seed(42));
        let start = carvers
            .of_biome(None)
            .next()?
            .1
            .start
            .sample(&mut random, -64, 384);
        Some((start, random.next_bounded_i32(1000)))
    };
    let random = || LegacyRand::from_seed(42);

    // A constant draws nothing.
    let next = random().next_bounded_i32(1000);
    assert_eq!(sample(&anchor(7)), Some((7, next)));
    assert_eq!(sample(&json!({"below_top": 1})), Some((318, next)));
    assert_eq!(
        sample(&json!({"type": "constant", "value": anchor(7)})),
        Some((7, next))
    );

    // Java: `limit = nextInt(max - min - inner + 1); nextInt(limit + inner) + min`.
    let mut expected = random();
    let limit = expected.next_bounded_i32(100 - 10 - 3 + 1);
    let y = expected.next_bounded_i32(limit + 3) + 10;
    let biased = json!({
        "type": "biased_to_bottom", "min_inclusive": anchor(10), "max_inclusive": anchor(100), "inner": 3
    });
    assert_eq!(sample(&biased), Some((y, expected.next_bounded_i32(1000))));

    let mut expected = random();
    let y = if expected.next_bounded_i32(5) < 2 {
        -10
    } else {
        90
    };
    let weighted = json!({"type": "weighted_list", "distribution": [
        {"weight": 2, "data": {"type": "constant", "value": anchor(-10)}},
        {"weight": 3, "data": {"type": "constant", "value": anchor(90)}}
    ]});
    assert_eq!(
        sample(&weighted),
        Some((y, expected.next_bounded_i32(1000)))
    );

    // Refused like by the Java codecs, so the biome goes without.
    assert_eq!(
        sample(&json!({"type": "weighted_list", "distribution": []})),
        None
    );
    assert_eq!(
        sample(&json!({"type": "trapezoid", "min_inclusive": anchor(0)})),
        None
    );
}
