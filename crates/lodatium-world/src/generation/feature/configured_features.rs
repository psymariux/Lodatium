use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use lodatium_util::{math::position::BlockPos, random::RandomGenerator};

use super::features::{
    bamboo::BambooFeature,
    basalt_columns::BasaltColumnsFeature,
    basalt_pillar::BasaltPillarFeature,
    block_column::BlockColumnFeature,
    block_pile::BlockPileFeature,
    blue_ice::BlueIceFeature,
    bonus_chest::BonusChestFeature,
    chorus_plant::ChorusPlantFeature,
    coral::{
        coral_claw::CoralClawFeature, coral_mushroom::CoralMushroomFeature,
        coral_tree::CoralTreeFeature,
    },
    crevasse::CrevasseFeature,
    delta_feature::DeltaFeatureFeature,
    desert_well::DesertWellFeature,
    disk::DiskFeature,
    end_gateway::EndGatewayFeature,
    end_island::EndIslandFeature,
    end_platform::EndPlatformFeature,
    end_podium::EndPodiumFeature,
    end_spike::EndSpikeFeature,
    fallen_tree::FallenTreeFeature,
    fill_layer::FillLayerFeature,
    forest_rock::{BlockBlobFeature, ForestRockFeature},
    fossil::FossilFeature,
    freeze_top_layer::FreezeTopLayerFeature,
    geode::GeodeFeature,
    glowstone_blob::GlowstoneBlobFeature,
    huge_brown_mushroom::{HugeBrownMushroomFeature, HugeMushroomConfig},
    huge_fungus::HugeFungusFeature,
    huge_red_mushroom::HugeRedMushroomFeature,
    ice_spike::{IceSpikeFeature, SpikeFeature},
    iceberg::IcebergFeature,
    kelp::KelpFeature,
    lake::LakeFeature,
    monster_room::DungeonFeature,
    multiface_growth::MultifaceGrowthFeature,
    nether_forest_vegetation::NetherForestVegetationFeature,
    netherrack_replace_blobs::ReplaceBlobsFeature,
    ore::OreFeature,
    overlay::OverlayFeature,
    projected_random_patchy_square::ProjectedRandomPatchySquareFeature,
    random_boolean_selector::RandomBooleanFeature,
    random_neighbor_spread::RandomNeighborSpreadFeature,
    random_patch::RandomPatchFeature,
    random_selector::RandomFeature,
    replace_single_block::ReplaceSingleBlockFeature,
    root_system::RootSystemFeature,
    scattered_ore::ScatteredOreFeature,
    sculk_patch::SculkPatchFeature,
    sea_pickle::SeaPickleFeature,
    seagrass::SeagrassFeature,
    simple_block::SimpleBlockFeature,
    simple_random_selector::SimpleRandomFeature,
    single_block_pillar::SingleBlockPillarFeature,
    speleothem::{
        cluster::SpeleothemClusterFeature, large::LargeSpeleothemFeature, single::SpeleothemFeature,
    },
    spring_feature::SpringFeatureFeature,
    stepped_column_cluster::SteppedColumnClusterFeature,
    template::TemplateFeature,
    tree::TreeFeature,
    twisting_vines::TwistingVinesFeature,
    underwater_magma::UnderwaterMagmaFeature,
    vegetation_patch,
    vegetation_patch::VegetationPatchFeature,
    vines::VinesFeature,
    void_start_platform::VoidStartPlatformFeature,
    waterlogged_vegetation_patch,
    waterlogged_vegetation_patch::WaterloggedVegetationPatchFeature,
    weeping_vines::WeepingVinesFeature,
    weighted_random_selector::WeightedRandomFeature,
};
use super::placed_features::PlacedFeature;
use crate::generation::datapack_features::{self, Override};
use crate::generation::datapack_worldgen::has_datapack_worldgen;
use crate::generation::proto_chunk::GenerationCache;
use crate::world::WorldPortalExt;

pub static CONFIGURED_FEATURES: LazyLock<
    HashMap<lodatium_data::configured_feature::ConfiguredFeature, ConfiguredFeature>,
> = LazyLock::new(build_configured_features);

/// Runs `use_it` on the configured feature `key` names, as the loaded data packs define it.
pub fn with_configured_feature<R>(
    key: lodatium_data::configured_feature::ConfiguredFeature,
    use_it: impl FnOnce(&ConfiguredFeature) -> R,
) -> Option<R> {
    let replacement = if has_datapack_worldgen() {
        datapack_features::configured_override(key)
    } else {
        Override::Unchanged
    };
    replacement.apply(CONFIGURED_FEATURES.get(&key)).map(use_it)
}

pub static BONE_MEAL_FEATURES: LazyLock<
    HashSet<lodatium_data::configured_feature::ConfiguredFeature>,
> = LazyLock::new(|| {
    lodatium_data::tag::get_tag_values(
        lodatium_data::tag::RegistryKey::WorldgenConfiguredFeature,
        "minecraft:can_spawn_from_bone_meal",
    )
    .into_iter()
    .flatten()
    .filter_map(|name| lodatium_data::configured_feature::ConfiguredFeature::from_name(name))
    .collect()
});

#[must_use]
pub fn is_bonemeal_feature(key: lodatium_data::configured_feature::ConfiguredFeature) -> bool {
    if !lodatium_data::tag_runtime::has_overrides() {
        return BONE_MEAL_FEATURES.contains(&key);
    }
    lodatium_data::tag_runtime::contains_id(
        lodatium_data::tag::RegistryKey::WorldgenConfiguredFeature,
        "minecraft:can_spawn_from_bone_meal",
        key as u16,
    )
}

pub enum ConfiguredFeature {
    NoOp,
    Tree(Box<TreeFeature>),
    FallenTree(FallenTreeFeature),
    Flower(RandomPatchFeature),
    NoBonemealFlower(RandomPatchFeature),
    RandomPatch(RandomPatchFeature),
    BlockPile(BlockPileFeature),
    SpringFeature(SpringFeatureFeature),
    ChorusPlant(ChorusPlantFeature),
    ReplaceSingleBlock(ReplaceSingleBlockFeature),
    VoidStartPlatform(VoidStartPlatformFeature),
    DesertWell(DesertWellFeature),
    Fossil(FossilFeature),
    HugeRedMushroom(HugeRedMushroomFeature),
    HugeBrownMushroom(HugeBrownMushroomFeature),
    IceSpike(IceSpikeFeature),
    GlowstoneBlob(GlowstoneBlobFeature),
    FreezeTopLayer(FreezeTopLayerFeature),
    Vines(VinesFeature),
    BlockColumn(BlockColumnFeature),
    VegetationPatch(VegetationPatchFeature),
    WaterloggedVegetationPatch(WaterloggedVegetationPatchFeature),
    RootSystem(RootSystemFeature),
    MultifaceGrowth(MultifaceGrowthFeature),
    UnderwaterMagma(UnderwaterMagmaFeature),
    MonsterRoom(DungeonFeature),
    BlueIce(BlueIceFeature),
    Iceberg(IcebergFeature),
    ForestRock(ForestRockFeature),
    Disk(DiskFeature),
    Lake(LakeFeature),
    Ore(OreFeature),
    EndPlatform(EndPlatformFeature),
    EndPodium(EndPodiumFeature),
    EndSpike(EndSpikeFeature),
    EndIsland(EndIslandFeature),
    EndGateway(EndGatewayFeature),
    Seagrass(SeagrassFeature),
    Kelp(KelpFeature),
    CoralTree(CoralTreeFeature),
    CoralMushroom(CoralMushroomFeature),
    Crevasse(Box<CrevasseFeature>),
    CoralClaw(CoralClawFeature),
    SeaPickle(SeaPickleFeature),
    SimpleBlock(SimpleBlockFeature),
    Bamboo(BambooFeature),
    HugeFungus(HugeFungusFeature),
    NetherForestVegetation(NetherForestVegetationFeature),
    WeepingVines(WeepingVinesFeature),
    TwistingVines(TwistingVinesFeature),
    BasaltColumns(BasaltColumnsFeature),
    DeltaFeature(DeltaFeatureFeature),
    NetherrackReplaceBlobs(ReplaceBlobsFeature),
    FillLayer(FillLayerFeature),
    BonusChest(BonusChestFeature),
    BasaltPillar(BasaltPillarFeature),
    ScatteredOre(ScatteredOreFeature),
    RandomSelector(RandomFeature),
    SimpleRandomSelector(SimpleRandomFeature),
    WeightedRandomSelector(WeightedRandomFeature),
    RandomBooleanSelector(RandomBooleanFeature),
    Geode(Box<GeodeFeature>),
    SpeleothemCluster(Box<SpeleothemClusterFeature>),
    LargeSpeleothem(Box<LargeSpeleothemFeature>),
    Speleothem(SpeleothemFeature),
    SculkPatch(SculkPatchFeature),
    Overlay(OverlayFeature),
    Sequence(OverlayFeature),
    ProjectedRandomPatchySquare(ProjectedRandomPatchySquareFeature),
    RandomNeighborSpread(RandomNeighborSpreadFeature),
    SingleBlockPillar(SingleBlockPillarFeature),
    SteppedColumnCluster(SteppedColumnClusterFeature),
    // Forms only datapacks use; the built-in ones hardcode what these configure.
    Template(TemplateFeature),
    CoralTreeOf(Box<PlacedFeature>),
    CoralClawOf(Box<PlacedFeature>),
    HugeBrownMushroomOf(Box<HugeMushroomConfig>),
    HugeRedMushroomOf(Box<HugeMushroomConfig>),
    BlockBlob(BlockBlobFeature),
    Spike(SpikeFeature),
}

// Yes this may look ugly and you wonder why this is hard coded, but it makes sense to hardcode since we have to add logic for these in code

impl ConfiguredFeature {
    #[expect(clippy::too_many_arguments)]
    #[expect(clippy::too_many_lines)]
    pub fn generate<T: GenerationCache>(
        &self,
        chunk: &mut T,
        block_registry: &dyn WorldPortalExt,
        min_y: i8,
        height: u16,
        feature_name: lodatium_data::placed_feature::PlacedFeature, // This placed feature
        random: &mut RandomGenerator,
        pos: BlockPos,
    ) -> bool {
        match self {
            Self::NetherrackReplaceBlobs(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::NetherForestVegetation(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::VegetationPatch(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::WaterloggedVegetationPatch(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::Speleothem(feature) => feature.generate(chunk, random, pos),
            Self::Crevasse(feature) => feature.generate(chunk, block_registry, random, pos),
            Self::CoralMushroom(_feature) => CoralMushroomFeature::generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::CoralTree(_feature) => CoralTreeFeature::generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::CoralClaw(_feature) => {
                CoralClawFeature::generate(chunk, block_registry, random, pos)
            }
            Self::EndPlatform(_feature) => EndPlatformFeature::generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::EndPodium(feature) => feature.generate(chunk, pos),
            Self::EndSpike(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::SpringFeature(feature) => feature.generate(block_registry, chunk, random, pos),
            Self::SimpleBlock(feature) => feature.generate(block_registry, chunk, random, pos),
            Self::RandomPatch(feature)
            | Self::Flower(feature)
            | Self::NoBonemealFlower(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::DesertWell(_feature) => {
                DesertWellFeature::generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::Fossil(feature) => feature.generate(chunk, min_y, height, random, pos),
            Self::Bamboo(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::BlockColumn(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::RandomBooleanSelector(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::Tree(feature) => feature.generate(block_registry, chunk, random, pos),
            Self::RandomSelector(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::SimpleRandomSelector(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::WeightedRandomSelector(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::Vines(_feature) => VinesFeature::generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::Seagrass(feature) => {
                feature.generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::TwistingVines(feature) => {
                feature.generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::UnderwaterMagma(feature) => {
                feature.generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::SeaPickle(feature) => {
                feature.generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::Geode(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::Kelp(_feature) => {
                KelpFeature::generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::Ore(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::ScatteredOre(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::MonsterRoom(_feature) => {
                DungeonFeature::generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::BlueIce(_feature) => BlueIceFeature::generate(chunk, random, pos),
            Self::GlowstoneBlob(_feature) => {
                GlowstoneBlobFeature::generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::Disk(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::Lake(feature) => feature.generate(block_registry, chunk, random, pos),
            Self::BasaltColumns(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::BasaltPillar(_feature) => BasaltPillarFeature::generate(chunk, random, pos),
            Self::ForestRock(feature) => feature.generate(chunk, random, pos),
            Self::FreezeTopLayer(_feature) => {
                FreezeTopLayerFeature::generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::IceSpike(_feature) => {
                IceSpikeFeature::generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::Iceberg(feature) => {
                feature.generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::ChorusPlant(_feature) => {
                ChorusPlantFeature::generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::EndIsland(_feature) => {
                EndIslandFeature::generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::SculkPatch(feature) => feature.generate(chunk, random, pos),
            Self::RootSystem(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::BonusChest(_feature) => {
                BonusChestFeature::generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::DeltaFeature(feature) => {
                feature.generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::BlockPile(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::SpeleothemCluster(feature) => feature.generate(chunk, random, pos),
            Self::LargeSpeleothem(feature) => feature.generate(chunk, random, pos),
            Self::EndGateway(feature) => feature.generate(chunk, pos),
            Self::FillLayer(feature) => {
                feature.generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::FallenTree(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::HugeBrownMushroom(feature) => {
                feature.generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::HugeFungus(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::HugeRedMushroom(feature) => {
                feature.generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::MultifaceGrowth(feature) => {
                feature.generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::ReplaceSingleBlock(feature) => {
                feature.generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::VoidStartPlatform(feature) => {
                feature.generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::WeepingVines(feature) => {
                feature.generate(chunk, min_y, height, feature_name, random, pos)
            }
            Self::Overlay(feature) | Self::Sequence(feature) => feature.generate(
                matches!(self, Self::Sequence(_)),
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::ProjectedRandomPatchySquare(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::RandomNeighborSpread(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::SingleBlockPillar(feature) => feature.generate(
                chunk,
                block_registry,
                min_y,
                height,
                feature_name,
                random,
                pos,
            ),
            Self::SteppedColumnCluster(feature) => {
                feature.generate(chunk, block_registry, random, pos)
            }
            Self::NoOp => false,
            Self::Template(feature) => feature.generate(chunk, random, pos),
            Self::CoralTreeOf(piece) => {
                CoralTreeFeature::grow(chunk, random, pos, |chunk, random, pos| {
                    piece.generate(
                        chunk,
                        block_registry,
                        min_y,
                        height,
                        feature_name,
                        random,
                        pos,
                    )
                })
            }
            Self::CoralClawOf(piece) => {
                CoralClawFeature::grow(chunk, random, pos, |chunk, random, pos| {
                    piece.generate(
                        chunk,
                        block_registry,
                        min_y,
                        height,
                        feature_name,
                        random,
                        pos,
                    )
                })
            }
            Self::HugeBrownMushroomOf(config) => HugeBrownMushroomFeature::grow(
                Some((config, block_registry)),
                chunk,
                min_y,
                height,
                random,
                pos,
            ),
            Self::HugeRedMushroomOf(config) => HugeRedMushroomFeature::grow(
                Some((config, block_registry)),
                chunk,
                min_y,
                height,
                random,
                pos,
            ),
            Self::BlockBlob(feature) => feature.generate(chunk, block_registry, random, pos),
            Self::Spike(feature) => feature.generate(chunk, block_registry, random, pos),
        }
    }
}

// generated code is now placed alongside other codegen outputs
// in `src/generated` so we don’t hide it deep under `generation/feature`.
include!("../../../../lodatium-data/src/generated/configured_features_generated.rs");

#[cfg(test)]
mod tests {
    use super::{BONE_MEAL_FEATURES, CONFIGURED_FEATURES, ConfiguredFeature};
    use lodatium_util::{
        math::position::BlockPos,
        random::{RandomGenerator, xoroshiro128::Xoroshiro},
    };

    #[test]
    fn bonemeal_feature_tag_resolves_to_placeable_blocks() {
        assert_eq!(BONE_MEAL_FEATURES.len(), 8);
        let mut random = RandomGenerator::Xoroshiro(Xoroshiro::from_seed(0));
        for key in BONE_MEAL_FEATURES.iter() {
            let Some(ConfiguredFeature::SimpleBlock(feature)) = CONFIGURED_FEATURES.get(key) else {
                panic!("bonemeal feature {key:?} must place a block");
            };
            assert!(
                feature
                    .to_place
                    .get_for_bonemeal(&mut random, BlockPos::new(0, 64, 0))
                    .is_some()
            );
        }
    }

    #[test]
    fn bonemeal_features_use_tag_output() {
        let tag_values = lodatium_data::tag::get_tag_values(
            lodatium_data::tag::RegistryKey::WorldgenConfiguredFeature,
            "minecraft:can_spawn_from_bone_meal",
        );
        assert!(tag_values.is_some());
        let values = tag_values.unwrap();
        assert_eq!(values.len(), 8);
        assert!(values.contains(&"flower_default"));
        assert!(values.contains(&"wildflower"));
    }
}
