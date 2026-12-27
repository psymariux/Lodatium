use lodatium_data::configured_feature::ConfiguredFeature as ConfiguredFeatureKey;
use lodatium_data::dimension::Dimension;
use lodatium_data::placed_feature::PlacedFeature as PlacedFeatureKey;
use lodatium_data::{Block, BlockDirection, BlockStateId};
use lodatium_util::math::position::BlockPos;
use lodatium_util::random::{RandomGenerator, RandomImpl, xoroshiro128::Xoroshiro};
use lodatium_util::world_seed::Seed;
use serde_json::{Value, json};

use super::{decode_configured_feature, decode_placed_feature};
use crate::ProtoChunk;
use crate::generation::block_state_provider::BlockStateProvider;
use crate::generation::datapack_worldgen::{
    DatapackBiomeDef, DatapackWorldgenSnapshot, run_datapack_features_for_step,
    set_datapack_worldgen,
};
use crate::generation::feature::configured_features::{CONFIGURED_FEATURES, ConfiguredFeature};
use crate::generation::get_world_gen;
use crate::generation::proto_chunk::GenerationCache;
use crate::generation::proto_chunk_test::stage_parity::TestBlockRegistry;

const MIN_Y: i8 = -64;
const HEIGHT: u16 = 384;

fn new_chunk() -> ProtoChunk {
    new_chunk_of_world(1)
}

fn new_chunk_of_world(seed: u64) -> ProtoChunk {
    let world_gen = get_world_gen(
        Seed(seed),
        Dimension::OVERWORLD,
        false,
        Vec::new(),
        String::new(),
    );
    ProtoChunk::new(0, 0, &world_gen)
}

fn fill(chunk: &mut ProtoChunk, ys: std::ops::RangeInclusive<i32>, block: &Block) {
    for y in ys {
        for x in 0..16 {
            for z in 0..16 {
                GenerationCache::set_block_state(
                    chunk,
                    &BlockPos::new(x, y, z).0,
                    block.default_state,
                );
            }
        }
    }
    // Features such as ores read the worldgen heightmaps.
    chunk.snapshot_wg_heightmaps();
}

fn blocks(chunk: &ProtoChunk) -> Vec<BlockStateId> {
    let mut states = Vec::new();
    for y in -64..320 {
        for x in 0..16 {
            for z in 0..16 {
                states.push(GenerationCache::get_block_state(
                    chunk,
                    &BlockPos::new(x, y, z).0,
                ));
            }
        }
    }
    states
}

fn count(chunk: &ProtoChunk, block: &Block) -> usize {
    blocks(chunk)
        .into_iter()
        .filter(|state| state.to_block_id() == block.id)
        .count()
}

fn block_at(chunk: &ProtoChunk, x: i32, y: i32, z: i32) -> &'static Block {
    GenerationCache::get_block_state(chunk, &BlockPos::new(x, y, z).0).to_block()
}

fn generate(feature: &ConfiguredFeature, chunk: &mut ProtoChunk, pos: BlockPos) -> bool {
    let mut random = RandomGenerator::Xoroshiro(Xoroshiro::from_seed(1234));
    feature.generate(
        chunk,
        &TestBlockRegistry,
        MIN_Y,
        HEIGHT,
        PlacedFeatureKey::Acacia,
        &mut random,
        pos,
    )
}

fn decode(json: &Value) -> ConfiguredFeature {
    decode_configured_feature(&DatapackWorldgenSnapshot::default(), "test:feature", json)
        .unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn sequence_stops_at_the_first_failure() {
    let mut snapshot = DatapackWorldgenSnapshot::default();
    snapshot.block_state_providers.insert(
        "test:second".to_owned(),
        json!({"type": "minecraft:simple", "state": "minecraft:gold_block"}),
    );
    let step = |block: &str, placement: Value| {
        json!({
            "feature": {"type": "minecraft:simple_block", "to_place": block},
            "placement": placement
        })
    };
    let offset = |x: i32| json!({"type": "minecraft:offset", "x": x, "y": 0, "z": 0});
    let feature = decode_configured_feature(
        &snapshot,
        "test:sequence",
        &json!({"type": "minecraft:sequence", "features": [
            step("minecraft:stone", json!([])),
            step("test:second", json!([offset(1)])),
            step("minecraft:dirt", json!([{
                "type": "minecraft:block_predicate_filter",
                "predicate": {"type": "minecraft:matching_blocks", "blocks": "minecraft:diamond_block"}
            }])),
            step("minecraft:iron_block", json!([offset(2)])),
        ]}),
    )
    .unwrap_or_else(|e| panic!("{e}"));

    let mut chunk = new_chunk();
    assert!(!generate(&feature, &mut chunk, BlockPos::new(4, 100, 4)));
    assert_eq!(block_at(&chunk, 4, 100, 4), &Block::STONE);
    assert_eq!(block_at(&chunk, 5, 100, 4), &Block::GOLD_BLOCK);
    assert_eq!(block_at(&chunk, 6, 100, 4), &Block::AIR);
}

fn state(value: &Value) -> BlockStateId {
    super::value::block_state(value).unwrap().id
}

fn state_at(chunk: &ProtoChunk, x: i32, y: i32, z: i32) -> BlockStateId {
    GenerationCache::get_block_state(chunk, &BlockPos::new(x, y, z).0)
}

#[test]
fn vines_climb_the_neighbouring_wall() {
    let mut chunk = new_chunk();
    GenerationCache::set_block_state(
        &mut chunk,
        &BlockPos::new(7, 100, 8).0,
        Block::STONE.default_state,
    );
    let feature = decode(&json!({"type": "minecraft:vines"}));
    assert!(generate(&feature, &mut chunk, BlockPos::new(8, 100, 8)));
    assert_eq!(
        state_at(&chunk, 8, 100, 8),
        state(&json!({"id": "minecraft:vine", "properties": {"west": "true"}}))
    );
}

#[test]
fn multiface_growth_covers_the_allowed_ground() {
    let mut chunk = new_chunk();
    fill(&mut chunk, 0..=63, &Block::STONE);
    let feature = decode(&json!({
        "type": "minecraft:multiface_growth", "block": "minecraft:glow_lichen",
        "can_be_placed_on": ["minecraft:stone"], "can_place_on_ceiling": true,
        "can_place_on_floor": true, "can_place_on_wall": true,
        "chance_of_spreading": 1.0, "search_range": 9
    }));
    assert!(generate(&feature, &mut chunk, BlockPos::new(8, 64, 8)));

    // Only the floor can hold it, and the spread stays on that floor.
    let on_floor = state(&json!({"id": "minecraft:glow_lichen", "properties": {"down": "true"}}));
    assert_eq!(state_at(&chunk, 8, 64, 8), on_floor);
    let spread = [(7, 8), (9, 8), (8, 7), (8, 9)]
        .into_iter()
        .filter(|&(x, z)| state_at(&chunk, x, 64, z) == on_floor)
        .count();
    assert_eq!(spread, 1);
    assert_eq!(count(&chunk, &Block::GLOW_LICHEN), 2);
}

/// One distribution point three blocks along each axis from the origin, without noise.
fn geode_json(crack_chance: f64, noise: f64, outer_layer: f64) -> Value {
    let block = |name: &str| json!({"id": name});
    json!({
        "type": "minecraft:geode",
        "blocks": {
            "filling_provider": block("minecraft:gold_block"),
            "inner_layer_provider": block("minecraft:diamond_block"),
            "alternate_inner_layer_provider": block("minecraft:gold_block"),
            "middle_layer_provider": block("minecraft:iron_block"),
            "outer_layer_provider": block("minecraft:emerald_block"),
            "inner_placements": ["minecraft:stone"],
            "cannot_replace": "#minecraft:features_cannot_replace",
            "invalid_blocks": "#minecraft:ice"
        },
        "crack": {"generate_crack_chance": crack_chance},
        "layers": {"outer_layer": outer_layer},
        "distribution_points": 1, "outer_wall_distance": 3, "point_offset": 1,
        "noise_multiplier": noise, "invalid_blocks_threshold": 1,
        "use_potential_placements_chance": 0.0
    })
}

fn geode_in(ground: &Block, seed: u64, geode: &Value) -> ProtoChunk {
    let mut chunk = new_chunk_of_world(seed);
    fill(&mut chunk, 0..=63, ground);
    assert!(generate(
        &decode(geode),
        &mut chunk,
        BlockPos::new(4, 32, 4)
    ));
    chunk
}

#[test]
fn geode_builds_its_layers() {
    let chunk = geode_in(&Block::DIRT, 1, &geode_json(0.0, 0.0, 4.2));
    assert_eq!(block_at(&chunk, 7, 35, 7), &Block::GOLD_BLOCK);
    assert_eq!(block_at(&chunk, 8, 35, 7), &Block::DIAMOND_BLOCK);
    assert_eq!(block_at(&chunk, 8, 36, 7), &Block::IRON_BLOCK);
    assert_eq!(block_at(&chunk, 8, 36, 8), &Block::EMERALD_BLOCK);
    assert_eq!(block_at(&chunk, 9, 35, 7), &Block::DIRT);
}

/// Java draws the crack size, the crack chance and one number per inner layer block from the
/// feature random, and builds the noise from the world seed.
#[test]
fn geode_noise_comes_from_the_world_seed() {
    let mut chunk = new_chunk();
    fill(&mut chunk, 0..=63, &Block::DIRT);
    let mut random = RandomGenerator::Xoroshiro(Xoroshiro::from_seed(1234));
    decode(&geode_json(0.0, 0.0, 4.2)).generate(
        &mut chunk,
        &TestBlockRegistry,
        MIN_Y,
        HEIGHT,
        PlacedFeatureKey::Acacia,
        &mut random,
        BlockPos::new(4, 32, 4),
    );
    let mut expected = RandomGenerator::Xoroshiro(Xoroshiro::from_seed(1234));
    expected.next_f64();
    for _ in 0..7 {
        expected.next_f32();
    }
    assert_eq!(random.next_i64(), expected.next_i64());

    let noisy = geode_json(0.0, 0.5, 20.0);
    assert_ne!(
        blocks(&geode_in(&Block::DIRT, 1, &noisy)),
        blocks(&geode_in(&Block::DIRT, 2, &noisy))
    );
}

#[test]
fn geode_crack_ticks_the_fluids_beside_it() {
    let chunk = geode_in(&Block::WATER, 1, &geode_json(1.0, 0.0, 30.0));
    assert!(!chunk.fluid_ticks.is_empty());
    for tick in &chunk.fluid_ticks {
        let pos = tick.position.0;
        assert!(
            BlockDirection::all().into_iter().any(|side| {
                let next = tick.position.offset(side.to_offset()).0;
                block_at(&chunk, next.x, next.y, next.z) == &Block::AIR
            }),
            "no crack beside {pos:?}"
        );
    }
}

/// Codegen gives the built-in geode no distribution point, so seeding its noise differently
/// cannot change vanilla terrain: it places nothing either way.
#[test]
fn built_in_amethyst_geode_places_nothing() {
    let mut chunk = new_chunk();
    fill(&mut chunk, 0..=63, &Block::STONE);
    let before = blocks(&chunk);
    generate(
        &CONFIGURED_FEATURES[&ConfiguredFeatureKey::AmethystGeode],
        &mut chunk,
        BlockPos::new(4, 30, 4),
    );
    assert_eq!(blocks(&chunk), before);
    assert!(chunk.fluid_ticks.is_empty());
}

#[test]
fn fallen_tree_lays_a_stump_and_a_log() {
    let mut chunk = new_chunk();
    fill(&mut chunk, 0..=63, &Block::GRASS_BLOCK);
    GenerationCache::set_block_state(
        &mut chunk,
        &BlockPos::new(8, 65, 8).0,
        Block::STONE.default_state,
    );
    let feature = decode(&json!({
        "type": "minecraft:fallen_tree",
        "log_decorators": [{
            "type": "minecraft:attached_to_logs", "probability": 1.0,
            "block_provider": {"id": "minecraft:moss_carpet"}, "directions": ["up"]
        }],
        "log_length": {"type": "minecraft:uniform", "min_inclusive": 5, "max_inclusive": 8},
        "stump_decorators": [],
        "trunk_provider": {"type": "minecraft:simple", "state": {
            "id": "minecraft:birch_log", "properties": {"axis": "y"}
        }}
    }));
    assert!(generate(&feature, &mut chunk, BlockPos::new(8, 64, 8)));
    let log =
        |axis: &str| state(&json!({"id": "minecraft:birch_log", "properties": {"axis": axis}}));
    assert_eq!(state_at(&chunk, 8, 64, 8), log("y"));

    // The log starts two or three blocks away in one direction, three to six blocks long.
    let rays: Vec<_> = [(1, 0), (-1, 0), (0, 1), (0, -1)]
        .into_iter()
        .filter_map(|(dx, dz)| {
            let axis = if dx == 0 { "z" } else { "x" };
            // A lone chunk wraps coordinates outside it, so stay inside.
            let found: Vec<i32> = (1..=8)
                .filter(|d| (0..16).contains(&(8 + dx * d)) && (0..16).contains(&(8 + dz * d)))
                .filter(|d| state_at(&chunk, 8 + dx * d, 64, 8 + dz * d) == log(axis))
                .collect();
            (!found.is_empty()).then_some((dx, dz, found))
        })
        .collect();
    assert_eq!(rays.len(), 1, "{rays:?}");
    let (dx, dz, logs) = &rays[0];
    assert!((2..=3).contains(&logs[0]) && (3..=6).contains(&logs.len()));
    assert!(logs.windows(2).all(|pair| pair[1] == pair[0] + 1));
    assert_eq!(count(&chunk, &Block::BIRCH_LOG), logs.len() + 1);
    for d in logs {
        assert_eq!(
            block_at(&chunk, 8 + dx * d, 65, 8 + dz * d),
            &Block::MOSS_CARPET
        );
    }
}

#[test]
fn speleothem_cluster_lines_a_cave() {
    let mut chunk = new_chunk();
    fill(&mut chunk, 0..=63, &Block::STONE);
    fill(&mut chunk, 30..=35, &Block::AIR);
    // Terralith's `savanna/dripstone`.
    let feature = decode(&json!({
        "type": "minecraft:speleothem_cluster", "base_block": "minecraft:dripstone_block",
        "chance_of_speleothem_at_max_distance_from_center": 0.5, "density": 0.1,
        "speleothem_block_layer_thickness": 1, "floor_to_ceiling_search_range": 256,
        "height": {"type": "minecraft:biased_to_bottom", "min_inclusive": 1, "max_inclusive": 1},
        "height_deviation": 1, "max_distance_from_center_affecting_height_bias": 2,
        "max_distance_from_edge_affecting_chance_of_speleothem": 1,
        "max_stalagmite_stalactite_height_diff": 1,
        "pointed_block": {"id": "minecraft:pointed_dripstone", "properties": {
            "thickness": "tip", "vertical_direction": "up", "waterlogged": "false"
        }},
        "radius": {"type": "minecraft:clamped", "min_inclusive": 1, "max_inclusive": 1,
            "source": {"type": "minecraft:biased_to_bottom", "min_inclusive": -3, "max_inclusive": 5}},
        "replaceable_blocks": "#minecraft:dripstone_replaceable_blocks", "wetness": 0
    }));
    assert!(generate(&feature, &mut chunk, BlockPos::new(8, 32, 8)));
    // The centre column always gets both its ceiling and its floor lined.
    assert_eq!(block_at(&chunk, 8, 36, 8), &Block::DRIPSTONE_BLOCK);
    assert_eq!(block_at(&chunk, 8, 29, 8), &Block::DRIPSTONE_BLOCK);
}

#[test]
fn custom_biome_freezes_with_its_own_climate() {
    const BIOME: u8 = 200;
    let mut snapshot = DatapackWorldgenSnapshot::default();
    snapshot.biomes.insert(BIOME, biome(BIOME, 0.0, Vec::new()));
    set_datapack_worldgen(snapshot);

    let mut chunk = new_chunk();
    chunk.flat_biome_map.fill(BIOME);
    fill(&mut chunk, 0..=63, &Block::STONE);
    generate(
        &decode(&json!({"type": "minecraft:freeze_top_layer"})),
        &mut chunk,
        BlockPos::new(0, 0, 0),
    );
    set_datapack_worldgen(DatapackWorldgenSnapshot::default());

    assert_eq!(block_at(&chunk, 8, 64, 8), &Block::SNOW);
}

#[test]
fn provider_noise_is_normalized_unless_disabled() {
    // Vanilla's own flower noises store the base amplitude that comes out as 1.
    const UNIT: f64 = 0.955_388_882_960_065;
    let amplitude = |base_amplitude: f64| {
        let ConfiguredFeature::SimpleBlock(feature) = decode(&json!({
            "type": "minecraft:simple_block",
            "to_place": {
                "type": "minecraft:noise", "seed": 1, "states": ["minecraft:stone"],
                "noise": {"base_octave": -3, "base_amplitude": base_amplitude}
            }
        })) else {
            panic!("not a simple block");
        };
        let BlockStateProvider::NoiseProvider(provider) = feature.to_place else {
            panic!("not a noise provider");
        };
        provider.base.noise.amplitudes[0]
    };
    assert!((amplitude(UNIT) - 1.0).abs() < 1.0e-9);
    assert!((amplitude(1.3) - 1.3 / UNIT).abs() < 1.0e-9);
}

#[test]
fn doubling_references_are_bounded() {
    let mut snapshot = DatapackWorldgenSnapshot::default();
    snapshot
        .block_state_providers
        .insert("test:0".to_owned(), json!({"id": "minecraft:stone"}));
    // 2^12 providers once expanded.
    for i in 1..=12 {
        let previous = format!("test:{}", i - 1);
        snapshot.block_state_providers.insert(
            format!("test:{i}"),
            json!({"type": "minecraft:rule_based", "fallback": previous, "rules": [
                {"if_true": {"type": "minecraft:true"}, "then": previous}
            ]}),
        );
    }
    let error = decode_configured_feature(
        &snapshot,
        "test:doubling",
        &json!({"type": "minecraft:simple_block", "to_place": "test:12"}),
    )
    .err();
    assert!(error.is_some_and(|e| e.contains("too large")));
}

/// Wraps `inner` as `key` of `outer` without copying it.
fn wrap(mut outer: Value, key: &str, inner: Value) -> Value {
    outer[key] = inner;
    outer
}

#[test]
fn deep_nesting_is_refused_on_a_small_stack() {
    const LENGTH: usize = 4096;
    let run = || {
        let mut snapshot = DatapackWorldgenSnapshot::default();
        for i in 0..LENGTH {
            let next = format!("test:{}", i + 1);
            snapshot.configured_features.insert(
                format!("test:{i}"),
                json!({"type": "minecraft:sequence",
                    "features": [{"feature": next, "placement": []}]}),
            );
            snapshot.placed_features.insert(
                format!("test:{i}"),
                json!({"feature": {"type": "minecraft:random_boolean_selector",
                    "feature_true": next, "feature_false": next}}),
            );
            snapshot.block_state_providers.insert(
                format!("test:{i}"),
                json!({"type": "minecraft:rule_based", "fallback": next, "rules": []}),
            );
        }
        let refused = |json: Value| {
            decode_placed_feature(&snapshot, "test:start", &json)
                .err()
                .unwrap()
        };
        let simple = |to_place: Value| json!({"feature": {"type": "minecraft:simple_block", "to_place": to_place}});
        let not = |key: &str| {
            let mut nested =
                json!({"type": "minecraft:true", "predicate_type": "minecraft:always_true"});
            for _ in 0..LENGTH {
                nested = wrap(
                    json!({"type": "minecraft:not", "predicate_type": "minecraft:not"}),
                    key,
                    nested,
                );
            }
            nested
        };
        let errors = [
            refused(json!({"feature": "test:0"})),
            refused(json!({"feature": {"type": "minecraft:sequence", "features": ["test:0"]}})),
            refused(simple(json!("test:0"))),
            // Built by assignment: `json!` would serialize the deep value by recursion.
            refused(wrap(
                simple(json!("minecraft:stone")),
                "placement",
                Value::Array(vec![wrap(
                    json!({"type": "minecraft:block_predicate_filter"}),
                    "predicate",
                    not("predicate"),
                )]),
            )),
            refused(wrap(
                json!({}),
                "feature",
                wrap(
                    json!({"type": "minecraft:replace_single_block"}),
                    "targets",
                    Value::Array(vec![wrap(
                        json!({"state": "minecraft:stone"}),
                        "target",
                        not("rule"),
                    )]),
                ),
            )),
        ];
        for error in errors {
            assert!(error.contains("too "), "{error}");
        }
    };
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn int_provider_spanning_every_int_is_refused() {
    let error = decode_placed_feature(
        &DatapackWorldgenSnapshot::default(),
        "test:overflow",
        &json!({"feature": "minecraft:oak", "placement": [{"type": "minecraft:count", "count": {
            "type": "minecraft:clamped", "min_inclusive": 0, "max_inclusive": 8,
            "source": {"type": "minecraft:uniform",
                "min_inclusive": i32::MIN, "max_inclusive": i32::MAX}
        }}]}),
    )
    .err();
    assert!(error.is_some_and(|e| e.contains("int range")));
}

#[test]
fn self_referencing_feature_is_refused() {
    let mut snapshot = DatapackWorldgenSnapshot::default();
    let looping = json!({"type": "minecraft:sequence", "features": ["test:loop"]});
    snapshot
        .configured_features
        .insert("test:loop".to_owned(), looping.clone());
    snapshot.placed_features.insert(
        "test:loop".to_owned(),
        json!({"feature": "test:loop", "placement": []}),
    );
    let error = decode_configured_feature(&snapshot, "test:loop", &looping).err();
    assert!(error.is_some_and(|e| e.contains("cycle")));
}

fn biome(raw_id: u8, temperature: f32, features: Vec<Vec<String>>) -> DatapackBiomeDef {
    DatapackBiomeDef {
        raw_id,
        registry_id: "test:biome".to_owned(),
        temperature,
        downfall: 0.5,
        has_precipitation: true,
        frozen_temperature: false,
        features,
        carvers: Vec::new(),
    }
}

/// The bug this module fixes: a flat 26.4 definition used to place nothing.
#[test]
fn datapack_biome_places_a_flat_feature_definition() {
    const BIOME: u8 = 200;
    let mut snapshot = DatapackWorldgenSnapshot::default();
    snapshot.configured_features.insert(
        "test:gold".to_owned(),
        json!({"type": "minecraft:simple_block", "to_place": "minecraft:gold_block"}),
    );
    snapshot.placed_features.insert(
        "test:gold".to_owned(),
        json!({"feature": "test:gold", "placement": []}),
    );
    snapshot
        .biomes
        .insert(BIOME, biome(BIOME, 0.5, vec![vec!["test:gold".to_owned()]]));
    set_datapack_worldgen(snapshot);

    let mut chunk = new_chunk();
    run_datapack_features_for_step(
        &mut chunk,
        &TestBlockRegistry,
        &[BIOME],
        0,
        1,
        MIN_Y,
        HEIGHT,
        BlockPos::new(0, 100, 0),
    );
    set_datapack_worldgen(DatapackWorldgenSnapshot::default());

    assert_eq!(block_at(&chunk, 0, 100, 0), &Block::GOLD_BLOCK);
}

fn vanilla_worldgen(registry: &str) -> Vec<(String, Value)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/datapack/data/minecraft/worldgen")
        .join(registry);
    let mut directories = vec![root.clone()];
    let mut entries = Vec::new();
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                directories.push(path);
            } else {
                let name = path.strip_prefix(&root).unwrap().with_extension("");
                let json = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
                entries.push((format!("minecraft:{}", name.display()), json));
            }
        }
    }
    assert!(!entries.is_empty());
    entries
}

#[test]
fn trunks_accept_blocks_without_an_axis() {
    let vanilla = vanilla_worldgen("feature");
    for id in ["fancy_oak", "cherry", "yellow_poplar"] {
        let name = format!("minecraft:{id}");
        let (_, tree) = vanilla.iter().find(|(id, _)| *id == name).unwrap();
        let mut tree = tree.clone();
        tree["trunk_provider"] = json!({"id": "minecraft:mushroom_stem"});
        let mut chunk = new_chunk();
        fill(&mut chunk, 0..=63, &Block::GRASS_BLOCK);
        assert!(generate(
            &decode(&tree),
            &mut chunk,
            BlockPos::new(8, 64, 8)
        ));
        assert!(count(&chunk, &Block::MUSHROOM_STEM) > 3, "{id}");
    }
}

#[test]
fn every_vanilla_feature_decodes() {
    let snapshot = DatapackWorldgenSnapshot::default();
    let mut failures = Vec::new();
    for (id, json) in vanilla_worldgen("feature") {
        if let Err(error) = decode_configured_feature(&snapshot, &id, &json) {
            failures.push(format!("{id}: {error}"));
        }
    }
    for (id, json) in vanilla_worldgen("placed_feature") {
        if let Err(error) = decode_placed_feature(&snapshot, &id, &json) {
            failures.push(format!("{id}: {error}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn decoded_vanilla_features_match_the_generated_ones() {
    let vanilla = vanilla_worldgen("feature");
    let cases: [(&str, ConfiguredFeatureKey, &Block, BlockPos); 4] = [
        (
            "minecraft:oak",
            ConfiguredFeatureKey::Oak,
            &Block::GRASS_BLOCK,
            BlockPos::new(8, 64, 8),
        ),
        (
            "minecraft:ore_iron",
            ConfiguredFeatureKey::OreIron,
            &Block::STONE,
            BlockPos::new(8, 30, 8),
        ),
        (
            "minecraft:disk_sand",
            ConfiguredFeatureKey::DiskSand,
            &Block::DIRT,
            BlockPos::new(8, 63, 8),
        ),
        (
            "minecraft:moss_patch",
            ConfiguredFeatureKey::MossPatch,
            &Block::STONE,
            BlockPos::new(8, 64, 8),
        ),
    ];
    for (id, key, ground, pos) in cases {
        let (_, json) = vanilla.iter().find(|(name, _)| name == id).unwrap();
        let mut base = new_chunk();
        fill(&mut base, 0..=63, ground);
        let before = blocks(&base);

        let mut decoded = new_chunk();
        fill(&mut decoded, 0..=63, ground);
        let decoded_result = generate(&decode(json), &mut decoded, pos);

        let mut generated = new_chunk();
        fill(&mut generated, 0..=63, ground);
        let generated_result = generate(&CONFIGURED_FEATURES[&key], &mut generated, pos);

        assert_eq!(decoded_result, generated_result, "{id}");
        assert!(blocks(&generated) != before, "{id} placed nothing");
        assert!(blocks(&decoded) == blocks(&generated), "{id} differs");
    }
}

/// The generated amethyst geode cannot be the reference: codegen gives it zero distribution points
/// where the JSON leaves the default, so it places nothing.
#[test]
fn decoded_amethyst_geode_uses_the_vanilla_defaults() {
    let vanilla = vanilla_worldgen("feature");
    let (_, json) = vanilla
        .iter()
        .find(|(name, _)| name == "minecraft:amethyst_geode")
        .unwrap();
    let mut chunk = new_chunk();
    fill(&mut chunk, 0..=63, &Block::STONE);
    assert!(generate(&decode(json), &mut chunk, BlockPos::new(4, 30, 4)));
    assert!(count(&chunk, &Block::AMETHYST_BLOCK) > 0);
}
