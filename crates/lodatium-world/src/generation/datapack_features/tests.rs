use lodatium_data::chunk::Biome;
use lodatium_data::configured_feature::ConfiguredFeature as ConfiguredFeatureKey;
use lodatium_data::dimension::Dimension;
use lodatium_data::material_rule::{
    MaterialCondition, MaterialRule, OVERWORLD, OVERWORLD_CAVES, OVERWORLD_FLOATING_ISLANDS,
};
use lodatium_data::noise_parameter::DoublePerlinNoiseParameters;
use lodatium_data::placed_feature::PlacedFeature as PlacedFeatureKey;
use lodatium_data::{Block, BlockDirection, BlockState, BlockStateId};
use lodatium_util::math::position::BlockPos;
use lodatium_util::random::{
    RandomGenerator, RandomImpl, legacy_rand::LegacyRand, xoroshiro128::Xoroshiro,
};
use lodatium_util::world_seed::Seed;
use serde_json::{Value, json};

use super::{decode_configured_feature, decode_placed_feature};
use crate::ProtoChunk;
use crate::generation::block_state_provider::BlockStateProvider;
use crate::generation::datapack_worldgen::{
    DatapackBiomeDef, DatapackWorldgenSnapshot, run_datapack_features_for_step,
    set_datapack_worldgen,
};
use crate::generation::feature::configured_features::{
    CONFIGURED_FEATURES, ConfiguredFeature, with_configured_feature,
};
use crate::generation::feature::features::{
    coral::coral_claw::CoralClawFeature, ice_spike::IceSpikeFeature,
    tree::decorator::shelf_mushroom::ShelfMushroomTreeDecorator,
};
use crate::generation::feature::placed_features::with_placed_configured_feature;
use crate::generation::get_world_gen;
use crate::generation::proto_chunk::GenerationCache;
use crate::generation::proto_chunk_test::stage_parity::TestBlockRegistry;
use crate::generation::surface::NOISE_THRESHOLD_3D;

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
    fill_layers(chunk, ys, block);
    // Features such as ores read the worldgen heightmaps.
    chunk.snapshot_wg_heightmaps();
}

fn fill_layers(chunk: &mut ProtoChunk, ys: std::ops::RangeInclusive<i32>, block: &Block) {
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
    // Both are marked to take their shape when the chunk is promoted.
    let mut lichen: Vec<i64> = [(8, 8), (7, 8), (9, 8), (8, 7), (8, 9)]
        .into_iter()
        .filter(|&(x, z)| state_at(&chunk, x, 64, z) == on_floor)
        .map(|(x, z)| BlockPos::new(x, 64, z).as_long())
        .collect();
    lichen.sort_unstable();
    let mut marked = chunk.post_processing.clone();
    marked.sort_unstable();
    assert_eq!(marked, lichen);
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
fn built_in_geode_reads_its_block_tags() {
    let geode = &CONFIGURED_FEATURES[&ConfiguredFeatureKey::AmethystGeode];
    let grown = |ground: &Block| {
        let mut chunk = new_chunk();
        fill(&mut chunk, 0..=63, ground);
        generate(geode, &mut chunk, BlockPos::new(4, 30, 4));
        chunk
    };
    assert!(count(&grown(&Block::STONE), &Block::AMETHYST_BLOCK) > 0);
    // `geode_invalid_blocks` has water, `features_cannot_replace` has bedrock.
    assert_eq!(count(&grown(&Block::WATER), &Block::AMETHYST_BLOCK), 0);
    assert_eq!(count(&grown(&Block::BEDROCK), &Block::BEDROCK), 64 * 256);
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
    // Only what is above a log when it is placed gets marked, here the stone over the stump.
    assert_eq!(chunk.post_processing, [BlockPos::new(8, 65, 8).as_long()]);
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
    let root = crate::vanilla_datapack_dir()
        .join("data/minecraft/worldgen")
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
                let name = name.to_str().unwrap().replace('\\', "/");
                entries.push((format!("minecraft:{name}"), json));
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

type Scaffold = (BlockPos, &'static [(i32, i32, &'static Block)]);

/// Grounds for placing any vanilla feature: solid layers from a bottom to a top y, and an origin.
const SCAFFOLDS: [Scaffold; 9] = [
    (
        BlockPos::new(8, 64, 8),
        &[
            (40, 61, &Block::DIRT),
            (62, 62, &Block::GRASS_BLOCK),
            (63, 63, &Block::SNOW_BLOCK),
        ],
    ),
    (
        BlockPos::new(8, 64, 8),
        &[(40, 62, &Block::DIRT), (63, 63, &Block::MYCELIUM)],
    ),
    (
        BlockPos::new(8, 64, 8),
        &[(40, 62, &Block::DIRT), (63, 63, &Block::GRASS_BLOCK)],
    ),
    (BlockPos::new(8, 64, 8), &[(40, 63, &Block::SAND)]),
    (
        BlockPos::new(8, 41, 8),
        &[(30, 40, &Block::SAND), (41, 63, &Block::WATER)],
    ),
    (
        BlockPos::new(8, 30, 8),
        &[(10, 29, &Block::STONE), (41, 60, &Block::STONE)],
    ),
    (
        BlockPos::new(8, 30, 8),
        &[(10, 29, &Block::NETHERRACK), (41, 60, &Block::NETHERRACK)],
    ),
    (BlockPos::new(8, 30, 8), &[(10, 50, &Block::PACKED_ICE)]),
    (BlockPos::new(8, 30, 8), &[(10, 50, &Block::STONE)]),
];

fn layer_blocks(chunk: &ProtoChunk) -> Vec<BlockStateId> {
    let mut states = Vec::with_capacity(96 * 256);
    for y in 0..96 {
        for x in 0..16 {
            for z in 0..16 {
                let pos = BlockPos::new(x, y, z);
                states.push(GenerationCache::get_block_state(chunk, &pos.0));
            }
        }
    }
    states
}

/// What a feature did on a scaffold: its result, the blocks, the marks and the next random draw.
fn outcome(
    feature: &ConfiguredFeature,
    world_gen: &crate::generation::generator::WorldGenerator,
    (origin, layers): Scaffold,
) -> (bool, Vec<BlockStateId>, Vec<i64>, i32) {
    let mut chunk = ProtoChunk::new(0, 0, world_gen);
    for &(bottom, top, block) in layers {
        fill_layers(&mut chunk, bottom..=top, block);
    }
    chunk.snapshot_wg_heightmaps();
    let mut random = RandomGenerator::Xoroshiro(Xoroshiro::from_seed(1234));
    let placed = feature.generate(
        &mut chunk,
        &TestBlockRegistry,
        MIN_Y,
        HEIGHT,
        PlacedFeatureKey::Acacia,
        &mut random,
        origin,
    );
    let blocks = layer_blocks(&chunk);
    (
        placed,
        blocks,
        chunk.post_processing.clone(),
        random.next_bounded_i32(1 << 30),
    )
}

/// The generated tables and the runtime decoder read the same files, so they must agree.
#[test]
fn every_built_in_feature_places_what_its_definition_says() {
    let world_gen = get_world_gen(
        Seed(1),
        Dimension::OVERWORLD,
        false,
        Vec::new(),
        String::new(),
    );
    let empty: Vec<_> = SCAFFOLDS
        .iter()
        .map(|&(_, layers)| {
            let mut chunk = ProtoChunk::new(0, 0, &world_gen);
            for &(bottom, top, block) in layers {
                fill_layers(&mut chunk, bottom..=top, block);
            }
            layer_blocks(&chunk)
        })
        .collect();
    let mut differing = Vec::new();
    let mut placing = std::collections::HashSet::new();
    for (id, json) in vanilla_worldgen("feature") {
        let key = ConfiguredFeatureKey::from_name(&id).unwrap();
        let generated = &CONFIGURED_FEATURES[&key];
        let decoded = decode(&json);
        for (index, scaffold) in SCAFFOLDS.into_iter().enumerate() {
            let built_in = outcome(generated, &world_gen, scaffold);
            if built_in.1 != empty[index] {
                placing.insert(id.clone());
            }
            if built_in != outcome(&decoded, &world_gen, scaffold) {
                differing.push(format!("{id} on scaffold {index}"));
            }
        }
    }
    assert!(differing.is_empty(), "{}", differing.join("\n"));
    // Each of these placed nothing, or not all of its blocks, when codegen misread it.
    for id in [
        "amethyst_geode",
        "desert_well",
        "ice_cave_ore_iron",
        "sulfur_spring",
        "warm_ocean_vegetation",
    ] {
        assert!(placing.contains(&format!("minecraft:{id}")), "{id}");
    }
}

fn legacy_random(seed: u64) -> RandomGenerator {
    RandomGenerator::Legacy(LegacyRand::from_seed(seed))
}

/// Expected values come from `SpikeFeature.place` run on `java.util.Random`.
#[test]
fn ice_spike_draws_for_the_edge_only_inside_the_circle() {
    for (seed, blocks, next) in [(1, 14, 998_473), (2, 134, 992_256)] {
        let mut chunk = new_chunk();
        fill(&mut chunk, 0..=40, &Block::SNOW_BLOCK);
        let mut random = legacy_random(seed);
        assert!(IceSpikeFeature::generate(
            &mut chunk,
            MIN_Y,
            HEIGHT,
            PlacedFeatureKey::IceSpike,
            &mut random,
            BlockPos::new(8, 41, 8),
        ));
        let above = (41..96)
            .flat_map(|y| (0..256).map(move |column| (column % 16, y, column / 16)))
            .filter(|&(x, y, z)| block_at(&chunk, x, y, z) == &Block::PACKED_ICE)
            .count();
        assert_eq!(
            (above, random.next_bounded_i32(1_000_000)),
            (blocks, next),
            "{seed}"
        );
    }
}

/// Expected values come from `CoralClawFeature.place` run on `java.util.Random`.
#[test]
fn coral_claw_picks_the_side_direction_like_java() {
    let mut chunk = new_chunk();
    let mut random = legacy_random(3);
    let mut pieces = Vec::new();
    CoralClawFeature::grow(
        &mut chunk,
        &mut random,
        BlockPos::new(8, 64, 8),
        |_, _, p| {
            pieces.push((p.0.x, p.0.y, p.0.z));
            true
        },
    );
    assert_eq!(
        pieces,
        [
            (8, 64, 8),
            (9, 65, 8),
            (9, 66, 9),
            (9, 66, 10),
            (9, 67, 11),
            (7, 65, 8),
            (6, 65, 8),
            (6, 66, 9),
            (6, 67, 10),
            (6, 68, 11),
            (6, 68, 12),
            (6, 68, 13),
            (8, 64, 9),
            (8, 64, 10),
            (8, 65, 11),
            (8, 66, 12),
            (8, 66, 13),
        ]
    );
    assert_eq!(random.next_bounded_i32(1_000_000), 264_795);
}

#[test]
fn root_system_wants_level_ground_and_grows_through_cave_air() {
    let feature = decode(&json!({
        "type": "minecraft:root_system",
        "feature": {"feature": {"type": "minecraft:simple_block",
            "to_place": "minecraft:gold_block"}, "placement": []},
        "required_vertical_space_for_tree": 1, "level_test_distance": 3,
        "max_level_deviation": 1, "root_radius": 1, "root_replaceable": [],
        "root_state_provider": "minecraft:dirt", "root_placement_attempts": 1,
        "root_column_max_height": 30, "hanging_root_radius": 1,
        "hanging_roots_vertical_span": 1, "hanging_root_state_provider": "minecraft:dirt",
        "hanging_root_placement_attempts": 1, "allowed_vertical_water_for_tree": 1,
        "allowed_tree_position": {"type": "minecraft:matching_blocks", "blocks": "minecraft:air"}
    }));
    let grown = |pit: bool| {
        let mut chunk = new_chunk();
        fill(&mut chunk, 0..=63, &Block::STONE);
        let mut set = |x, y, block: &Block| {
            let pos = BlockPos::new(x, y, 8);
            GenerationCache::set_block_state(&mut chunk, &pos.0, block.default_state);
        };
        set(8, 60, &Block::AIR);
        set(8, 65, &Block::CAVE_AIR);
        if pit {
            set(11, 63, &Block::AIR);
        }
        chunk.snapshot_wg_heightmaps();
        generate(&feature, &mut chunk, BlockPos::new(8, 60, 8));
        count(&chunk, &Block::GOLD_BLOCK)
    };
    assert_eq!(grown(false), 1);
    assert_eq!(grown(true), 0);
}

#[test]
fn shelf_mushrooms_follow_the_log() {
    let decorator = ShelfMushroomTreeDecorator { probability: 1.0 };
    let decorate = |logs: &[BlockPos], seed| {
        let mut chunk = new_chunk();
        let mut decorations = Vec::new();
        decorator.generate(&mut chunk, &mut legacy_random(seed), logs, &mut decorations);
        assert_eq!(count(&chunk, &Block::SHELF_MUSHROOM), decorations.len());
        decorations
    };
    let fallen: Vec<_> = (4..=11).map(|x| BlockPos::new(x, 64, 8)).collect();
    let standing: Vec<_> = (64..=72).map(|y| BlockPos::new(8, y, 8)).collect();
    let (mut on_fallen, mut on_standing) = (0, 0);
    for seed in 0..20 {
        let mushrooms = decorate(&fallen, seed);
        on_fallen += mushrooms.len();
        assert!(mushrooms.iter().all(|p| p.0.z == 7 || p.0.z == 9));
        assert!(mushrooms.iter().all(|a| {
            mushrooms
                .iter()
                .all(|b| (a.0.x - b.0.x).abs() + (a.0.z - b.0.z).abs() != 1)
        }));
        let mushrooms = decorate(&standing, seed);
        on_standing += mushrooms.len();
        assert!(mushrooms.iter().all(|p| (65..=68).contains(&p.0.y)));
        assert!(mushrooms.iter().all(|p| !mushrooms.contains(&p.down())));
    }
    assert!(on_fallen > 0 && on_standing > 0);
}

#[test]
fn matching_biomes_tests_the_biome_at_the_block() {
    let placed_block = |biomes: Value| {
        let mut chunk = new_chunk();
        let feature = decode(&json!({"type": "minecraft:simple_block", "to_place": {
            "type": "minecraft:rule_based_state_provider",
            "fallback": "minecraft:stone",
            "rules": [{
                "if_true": {"type": "minecraft:matching_biomes", "biomes": biomes},
                "then": "minecraft:gold_block"
            }]
        }}));
        assert!(generate(&feature, &mut chunk, BlockPos::new(8, 64, 8)));
        block_at(&chunk, 8, 64, 8)
    };
    let here = GenerationCache::get_biome_id_for_terrain_gen(&new_chunk(), 8, 64, 8);
    let here = Biome::from_id(here).unwrap().registry_id;
    let elsewhere = if here == "desert" { "plains" } else { "desert" };
    assert_eq!(placed_block(json!(here)), &Block::GOLD_BLOCK);
    assert_eq!(placed_block(json!([elsewhere])), &Block::STONE);
}

#[test]
fn copy_properties_keeps_what_the_new_block_takes() {
    let replaced = |existing: Value, source: &str| {
        let mut chunk = new_chunk();
        let pos = BlockPos::new(8, 64, 8);
        let existing = BlockState::from_id(state(&existing));
        GenerationCache::set_block_state(&mut chunk, &pos.0, existing);
        let feature = decode(&json!({"type": "minecraft:simple_block", "to_place":
            {"type": "minecraft:copy_properties", "source": source}}));
        assert!(generate(&feature, &mut chunk, pos));
        state_at(&chunk, 8, 64, 8)
    };
    assert_eq!(
        replaced(
            json!({"id": "minecraft:oak_log", "properties": {"axis": "x"}}),
            "minecraft:spruce_log"
        ),
        state(&json!({"id": "minecraft:spruce_log", "properties": {"axis": "x"}}))
    );
    // A furnace cannot face up, so it keeps its own facing.
    assert_eq!(
        replaced(
            json!({"id": "minecraft:end_rod", "properties": {"facing": "up"}}),
            "minecraft:furnace"
        ),
        Block::FURNACE.default_state.id
    );
}

#[test]
fn end_spike_aims_its_crystal() {
    let feature = decode(&json!({
        "type": "minecraft:end_spike", "crystal_beam_target": [1, 2, 3],
        "spikes": [{"centerX": 8, "centerZ": 8, "radius": 2, "height": 70}]
    }));
    let mut chunk = new_chunk();
    generate(&feature, &mut chunk, BlockPos::new(8, 64, 8));
    let entities = chunk.take_pending_structure_entities();
    assert_eq!(
        entities[0].get_int_array("beam_target"),
        Some([1, 2, 3].as_slice())
    );
}

#[test]
fn pack_override_reaches_code_outside_generation() {
    let mut snapshot = DatapackWorldgenSnapshot::default();
    snapshot.configured_features.insert(
        "minecraft:oak".to_owned(),
        json!({"type": "minecraft:simple_block", "to_place": "minecraft:gold_block"}),
    );
    set_datapack_worldgen(snapshot);
    let mut chunk = new_chunk();
    let mut place =
        |feature: &ConfiguredFeature, x| generate(feature, &mut chunk, BlockPos::new(x, 64, 8));
    assert_eq!(
        with_configured_feature(ConfiguredFeatureKey::Oak, |f| place(f, 4)),
        Some(true)
    );
    assert_eq!(
        with_placed_configured_feature(PlacedFeatureKey::Oak, |f| place(f, 12)),
        Some(true)
    );
    assert_eq!(count(&chunk, &Block::GOLD_BLOCK), 2);
}

fn noise_thresholds(rule: &MaterialRule, ids: &mut Vec<usize>) {
    fn condition(test: &MaterialCondition, ids: &mut Vec<usize>) {
        match test {
            MaterialCondition::NoiseThreshold(threshold) => ids.push(threshold.noise.id),
            MaterialCondition::Not(not) => condition(not.invert, ids),
            _ => {}
        }
    }
    match rule {
        MaterialRule::Sequence(rules) => {
            rules.sequence.iter().for_each(|r| noise_thresholds(r, ids));
        }
        MaterialRule::Condition(rule) => {
            condition(&rule.if_true, ids);
            noise_thresholds(rule.then_run, ids);
        }
        _ => {}
    }
}

#[test]
fn generated_cave_band_noises_vary_with_height() {
    let mut ids = Vec::new();
    for rule in [&OVERWORLD, &OVERWORLD_CAVES, &OVERWORLD_FLOATING_ISLANDS] {
        noise_thresholds(rule, &mut ids);
    }
    let bands = [
        DoublePerlinNoiseParameters::ICE_CAVE_GRADIENT.id,
        DoublePerlinNoiseParameters::SULFUR_CAVE_GRADIENT.id,
    ];
    for band in bands {
        assert!(ids.contains(&(band | NOISE_THRESHOLD_3D)));
        assert!(!ids.contains(&band));
    }
    assert!(
        ids.iter()
            .filter(|&id| id & NOISE_THRESHOLD_3D != 0)
            .all(|id| bands.contains(&(id & !NOISE_THRESHOLD_3D)))
    );
}
