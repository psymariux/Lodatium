//! Configured and placed features, and the references between them.

use lodatium_data::block_properties::{
    BlockProperties, GlowLichenLikeProperties, PointedDripstoneLikeProperties,
};
use lodatium_data::configured_feature::ConfiguredFeature as ConfiguredFeatureKey;
use lodatium_data::placed_feature::PlacedFeature as PlacedFeatureKey;
use lodatium_data::{Block, BlockState, Rotation};
use lodatium_util::math::position::BlockPos;
use lodatium_util::math::vertical_surface_type::VerticalSurfaceType;
use serde_json::Value;

use super::Decoder;
use super::placement::modifiers;
use super::provider::{block_set_predicate, predicate, rule_test};
use super::value::{
    Decoded, array, block, block_ids, block_list, block_state, block_tag, bool_or, direction,
    double_or, field, float, float_or, float_provider_field, int, int_or, int_provider,
    int_provider_field, intern_str, kind, list_or_empty, state_codec, static_block_ids, string,
    strip, vec3,
};
use crate::generation::datapack_worldgen::normalize_id;
use crate::generation::feature::configured_features::ConfiguredFeature;
use crate::generation::feature::features::{
    bamboo::BambooFeature,
    basalt_columns::BasaltColumnsFeature,
    basalt_pillar::BasaltPillarFeature,
    block_column::{BlockColumnFeature, Layer},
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
    end_spike::{EndSpikeFeature, Spike},
    fallen_tree::FallenTreeFeature,
    fill_layer::FillLayerFeature,
    forest_rock::{BlockBlobFeature, ForestRockFeature},
    fossil::{FossilFeature, FossilProcessor},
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
    ore::{OreFeature, OreTarget},
    overlay::OverlayFeature,
    projected_random_patchy_square::ProjectedRandomPatchySquareFeature,
    random_boolean_selector::RandomBooleanFeature,
    random_neighbor_spread::RandomNeighborSpreadFeature,
    random_patch::RandomPatchFeature,
    random_selector::{RandomFeature, RandomFeatureEntry},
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
        BaseBlockTransformer,
        cluster::{PlacementMode, PlacementOptions, SpeleothemClusterFeature},
        large::LargeSpeleothemFeature,
        single::SpeleothemFeature,
    },
    spring_feature::{BlockWrapper, SpringFeatureFeature},
    stepped_column_cluster::SteppedColumnClusterFeature,
    template::{TemplateEntry, TemplateFeature, TemplateProcessors},
    twisting_vines::TwistingVinesFeature,
    underwater_magma::UnderwaterMagmaFeature,
    vegetation_patch::VegetationPatchFeature,
    vines::VinesFeature,
    void_start_platform::VoidStartPlatformFeature,
    waterlogged_vegetation_patch::WaterloggedVegetationPatchFeature,
    weeping_vines::WeepingVinesFeature,
    weighted_random_selector::{WeightedRandomFeature, WeightedRandomFeatureEntry},
};
use crate::generation::feature::placed_features::{Feature, PlacedFeature, PlacedFeatureWrapper};
use crate::generation::structure::template::processor::parse_inline_processors;

impl Decoder<'_> {
    /// The `feature` of a placed feature: a configured feature id or an inline one.
    fn feature_ref(&mut self, value: &Value) -> Decoded<Feature> {
        let Some(id) = value.as_str() else {
            return Ok(Feature::Inlined(Box::new(self.configured(value)?)));
        };
        let key = normalize_id(id);
        let snapshot = self.snapshot;
        if let Some(json) = snapshot.configured_features.get(&key) {
            return self.nested(format!("feature {key}"), |d| {
                Ok(Feature::Inlined(Box::new(d.configured(json)?)))
            });
        }
        ConfiguredFeatureKey::from_name(id)
            .map(Feature::Named)
            .ok_or_else(|| format!("unknown configured feature {id}"))
    }

    pub(super) fn placed(
        &mut self,
        value: &Value,
        biome_feature: Option<&str>,
    ) -> Decoded<PlacedFeature> {
        self.node(|d| {
            Ok(PlacedFeature {
                feature: d.feature_ref(field(value, "feature")?)?,
                placement: modifiers(value, biome_feature)?,
            })
        })
    }

    /// A nested placed feature, by id (the pack's wins over the built-in one) or inline.
    fn wrapper(&mut self, value: &Value) -> Decoded<PlacedFeatureWrapper> {
        let Some(id) = value.as_str() else {
            return Ok(PlacedFeatureWrapper::Direct(self.placed(value, None)?));
        };
        let key = normalize_id(id);
        let snapshot = self.snapshot;
        if let Some(json) = snapshot.placed_features.get(&key) {
            return self.nested(format!("placed_feature {key}"), |d| {
                Ok(PlacedFeatureWrapper::Direct(d.placed(json, None)?))
            });
        }
        PlacedFeatureKey::from_name(id)
            .map(PlacedFeatureWrapper::Named)
            .ok_or_else(|| format!("unknown placed feature {id}"))
    }

    /// [`Self::wrapper`] for the structs that own a `PlacedFeature`. A built-in one cannot be
    /// copied, so it is called through a one-step sequence, which returns its result.
    fn owned_placed(&mut self, value: &Value) -> Decoded<PlacedFeature> {
        Ok(match self.wrapper(value)? {
            PlacedFeatureWrapper::Direct(feature) => feature,
            named @ PlacedFeatureWrapper::Named(_) => PlacedFeature {
                feature: Feature::Inlined(Box::new(ConfiguredFeature::Sequence(OverlayFeature {
                    features: vec![named],
                }))),
                placement: Vec::new(),
            },
        })
    }

    fn placed_field(&mut self, value: &Value, key: &str) -> Decoded<Box<PlacedFeature>> {
        Ok(Box::new(self.owned_placed(field(value, key)?)?))
    }

    fn provider_field(
        &mut self,
        value: &Value,
        key: &str,
    ) -> Decoded<crate::generation::block_state_provider::BlockStateProvider> {
        self.state_provider(field(value, key)?)
    }

    /// The entries of a `HolderSet<PlacedFeature>`: a list, or a single one.
    fn feature_set(value: &Value) -> Decoded<&[Value]> {
        let set = field(value, "features")?;
        let entries = set
            .as_array()
            .map_or_else(|| std::slice::from_ref(set), Vec::as_slice);
        if entries.is_empty() {
            return Err("'features' must not be empty".to_owned());
        }
        Ok(entries)
    }

    /// Decodes a configured feature. JE 26.4 writes its fields next to `type`; older packs nest
    /// them under `config`.
    pub(super) fn configured(&mut self, value: &Value) -> Decoded<ConfiguredFeature> {
        let config = value
            .get("config")
            .filter(|c| c.is_object())
            .unwrap_or(value);
        self.node(|d| d.typed_feature(kind(value), config))
    }

    #[expect(clippy::too_many_lines, reason = "one arm per feature type")]
    fn typed_feature(&mut self, name: &str, c: &Value) -> Decoded<ConfiguredFeature> {
        use ConfiguredFeature as F;
        Ok(match name {
            "no_op" => F::NoOp,
            "bamboo" => F::Bamboo(BambooFeature {
                probability: float(c, "probability")?,
            }),
            "basalt_columns" => F::BasaltColumns(BasaltColumnsFeature {
                height: int_provider_field(c, "height", 1..=256)?,
                reach: int_provider_field(c, "reach", 0..=16)?,
            }),
            "basalt_pillar" => F::BasaltPillar(BasaltPillarFeature),
            "block_blob" => F::BlockBlob(BlockBlobFeature {
                state: block_state(field(c, "state")?)?,
                can_place_on: predicate(field(c, "can_place_on")?)?,
            }),
            "forest_rock" => F::ForestRock(ForestRockFeature {
                state: block_state(field(c, "state")?)?,
            }),
            "block_column" => F::BlockColumn(BlockColumnFeature {
                layers: array(c, "layers")?
                    .iter()
                    .map(|layer| {
                        Ok(Layer {
                            height: int_provider_field(layer, "height", 0..=4096)?,
                            provider: self.provider_field(layer, "provider")?,
                        })
                    })
                    .collect::<Decoded<_>>()?,
                direction: direction(field(c, "direction")?)?,
                allowed_placement: predicate(field(c, "allowed_placement")?)?,
                prioritize_tip: bool_or(c, "prioritize_tip", false)?,
            }),
            "block_pile" => F::BlockPile(BlockPileFeature {
                state_provider: self.provider_field(c, "state_provider")?,
            }),
            "blue_ice" => F::BlueIce(BlueIceFeature),
            "bonus_chest" => F::BonusChest(BonusChestFeature),
            "chorus_plant" => F::ChorusPlant(ChorusPlantFeature),
            "coral_claw" if c.get("feature").is_some() => {
                F::CoralClawOf(self.placed_field(c, "feature")?)
            }
            "coral_claw" => F::CoralClaw(CoralClawFeature),
            "coral_tree" if c.get("feature").is_some() => {
                F::CoralTreeOf(self.placed_field(c, "feature")?)
            }
            "coral_tree" => F::CoralTree(CoralTreeFeature),
            "coral_mushroom" => F::CoralMushroom(CoralMushroomFeature),
            "crevasse" => {
                let block = |d: &mut Self, key: &str| d.provider_field(c, key);
                F::Crevasse(Box::new(CrevasseFeature {
                    max_width: int(c, "max_width", 2..=8)?,
                    max_length: int(c, "max_length", 4..=16)?,
                    min_footprint: int(c, "min_footprint", 1..=32)?,
                    cursor_surface_search_range: int(c, "cursor_surface_search_range", 1..=4064)?,
                    column_surface_search_range: int(c, "column_surface_search_range", 1..=4064)?,
                    twistiness: float(c, "twistiness")?,
                    tapering: float(c, "tapering")?,
                    turn_factor: float(c, "turn_factor")?,
                    carve_depth: int_provider_field(c, "carve_depth", 0..=256)?,
                    fill_depth: int_provider_field(c, "fill_depth", 0..=256)?,
                    surface_block: block(self, "surface_block")?,
                    fill_block: block(self, "fill_block")?,
                    carvable_blocks: block_set_predicate(field(c, "carvable_blocks")?)?,
                    acceptable_barrier: block_set_predicate(field(c, "acceptable_barrier")?)?,
                }))
            }
            "delta_feature" => F::DeltaFeature(DeltaFeatureFeature {
                contents: block_state(field(c, "contents")?)?,
                rim: block_state(field(c, "rim")?)?,
                size: int_provider_field(c, "size", 0..=16)?,
                rim_size: int_provider_field(c, "rim_size", 0..=16)?,
            }),
            "desert_well" => F::DesertWell(DesertWellFeature),
            "disk" => F::Disk(DiskFeature {
                state_provider: self.provider_field(c, "state_provider")?,
                target: predicate(field(c, "target")?)?,
                radius: int_provider_field(c, "radius", 0..=8)?,
                half_height: int(c, "half_height", 0..=4)?,
            }),
            "end_gateway" => F::EndGateway(EndGatewayFeature {
                exit: c
                    .get("exit")
                    .map(|v| Ok::<_, String>(BlockPos(vec3(v, 30_000_000)?)))
                    .transpose()?,
                exact: bool_or(c, "exact", false)?,
            }),
            "end_island" => F::EndIsland(EndIslandFeature),
            "end_platform" => F::EndPlatform(EndPlatformFeature),
            "end_podium" => F::EndPodium(EndPodiumFeature::new(bool_or(c, "active", false)?)),
            "end_spike" => F::EndSpike(EndSpikeFeature {
                crystal_invulnerable: bool_or(c, "crystal_invulnerable", false)?,
                crystal_beam_target: beam_target(c)?,
                spikes: list_or_empty(c, "spikes", |s| {
                    Ok(Spike {
                        center_x: int_or(s, "centerX", 0, -1024..=1024)?,
                        center_z: int_or(s, "centerZ", 0, -1024..=1024)?,
                        radius: int_or(s, "radius", 0, 0..=32)?,
                        height: int_or(s, "height", 0, 0..=384)?,
                        guarded: bool_or(s, "guarded", false)?,
                    })
                })?,
            }),
            "fallen_tree" => F::FallenTree(FallenTreeFeature {
                trunk_provider: self.provider_field(c, "trunk_provider")?,
                log_length: int_provider_field(c, "log_length", 0..=16)?,
                stump_decorators: self.decorators(c, "stump_decorators")?,
                log_decorators: self.decorators(c, "log_decorators")?,
            }),
            "fill_layer" => F::FillLayer(FillLayerFeature {
                height: int(c, "height", 0..=4064)?,
                state: block_state(field(c, "state")?)?,
            }),
            "fossil" => F::Fossil(fossil(c)?),
            "freeze_top_layer" => F::FreezeTopLayer(FreezeTopLayerFeature),
            "geode" => F::Geode(Box::new(self.geode(c)?)),
            "glowstone_blob" => F::GlowstoneBlob(GlowstoneBlobFeature {}),
            "huge_brown_mushroom" if c.get("cap_provider").is_none() => {
                F::HugeBrownMushroom(HugeBrownMushroomFeature {})
            }
            "huge_brown_mushroom" => F::HugeBrownMushroomOf(Box::new(self.huge_mushroom(c)?)),
            "huge_red_mushroom" if c.get("cap_provider").is_none() => {
                F::HugeRedMushroom(HugeRedMushroomFeature {})
            }
            "huge_red_mushroom" => F::HugeRedMushroomOf(Box::new(self.huge_mushroom(c)?)),
            "huge_fungus" => F::HugeFungus(HugeFungusFeature {
                valid_base_block: block_state(field(c, "valid_base_block")?)?,
                stem_state: block_state(field(c, "stem_state")?)?,
                hat_state: block_state(field(c, "hat_state")?)?,
                decor_state: block_state(field(c, "decor_state")?)?,
                replaceable_blocks: block_set_predicate(field(c, "replaceable_blocks")?)?,
                planted: bool_or(c, "planted", false)?,
            }),
            "ice_spike" => F::IceSpike(IceSpikeFeature {}),
            "spike" => F::Spike(SpikeFeature {
                state: block_state(field(c, "state")?)?,
                can_place_on: predicate(field(c, "can_place_on")?)?,
                can_replace: predicate(field(c, "can_replace")?)?,
            }),
            "iceberg" => F::Iceberg(IcebergFeature {
                main_block: state_codec(field(c, "state")?)?,
            }),
            "kelp" => F::Kelp(KelpFeature {}),
            "lake" => F::Lake(LakeFeature {
                fluid: self.provider_field(c, "fluid")?,
                barrier: self.provider_field(c, "barrier")?,
                can_place_feature: predicate(field(c, "can_place_feature")?)?,
                can_replace_with_air_or_fluid: predicate(field(
                    c,
                    "can_replace_with_air_or_fluid",
                )?)?,
                can_replace_with_barrier: predicate(field(c, "can_replace_with_barrier")?)?,
            }),
            "large_speleothem" | "large_dripstone" => {
                F::LargeSpeleothem(Box::new(LargeSpeleothemFeature {
                    base_block: block_state(field(c, "base_block")?)?.id.to_block(),
                    replaceable_blocks: static_block_ids(field(c, "replaceable_blocks")?)?,
                    floor_to_ceiling_search_range: int_or(
                        c,
                        "floor_to_ceiling_search_range",
                        30,
                        1..=512,
                    )?,
                    column_radius: int_provider_field(c, "column_radius", 1..=60)?,
                    height_scale: float_provider_field(c, "height_scale")?,
                    max_column_radius_to_cave_height_ratio: float(
                        c,
                        "max_column_radius_to_cave_height_ratio",
                    )?,
                    stalactite_bluntness: float_provider_field(c, "stalactite_bluntness")?,
                    stalagmite_bluntness: float_provider_field(c, "stalagmite_bluntness")?,
                    wind_speed: float_provider_field(c, "wind_speed")?,
                    min_radius_for_wind: int(c, "min_radius_for_wind", 0..=100)?,
                    min_bluntness_for_wind: float(c, "min_bluntness_for_wind")?,
                }))
            }
            "monster_room" => F::MonsterRoom(DungeonFeature {}),
            "multiface_growth" => F::MultifaceGrowth(multiface_growth(c)?),
            "nether_forest_vegetation" => {
                F::NetherForestVegetation(NetherForestVegetationFeature {
                    state_provider: self.provider_field(c, "state_provider")?,
                    spread_width: int_or(c, "spread_width", 8, 1..=64)?,
                    spread_height: int_or(c, "spread_height", 4, 1..=64)?,
                })
            }
            "netherrack_replace_blobs" => F::NetherrackReplaceBlobs(ReplaceBlobsFeature {
                target: block_state(field(c, "target")?)?,
                state: block_state(field(c, "state")?)?,
                radius: int_provider_field(c, "radius", 0..=12)?,
            }),
            "ore" => F::Ore(OreFeature {
                size: int(c, "size", 0..=64)?,
                discard_chance_on_air_exposure: float(c, "discard_chance_on_air_exposure")?,
                targets: ore_targets(c)?,
            }),
            "scattered_ore" => F::ScatteredOre(ScatteredOreFeature {
                size: int(c, "size", 0..=64)?,
                discard_chance_on_air_exposure: float(c, "discard_chance_on_air_exposure")?,
                targets: ore_targets(c)?,
            }),
            "replace_single_block" => F::ReplaceSingleBlock(ReplaceSingleBlockFeature {
                targets: ore_targets(c)?,
            }),
            "overlay" | "sequence" => {
                let features = OverlayFeature {
                    features: Self::feature_set(c)?
                        .iter()
                        .map(|v| self.wrapper(v))
                        .collect::<Decoded<_>>()?,
                };
                if name == "sequence" {
                    F::Sequence(features)
                } else {
                    F::Overlay(features)
                }
            }
            "projected_random_patchy_square" => {
                F::ProjectedRandomPatchySquare(ProjectedRandomPatchySquareFeature {
                    block: self.provider_field(c, "block")?,
                    project_through: predicate(field(c, "project_through")?)?,
                    size: int_provider_field(c, "size", 1..=16)?,
                    max_projection_height: int(c, "max_projection_height", 0..=4064)?,
                })
            }
            "random_boolean_selector" => F::RandomBooleanSelector(RandomBooleanFeature {
                feature_true: Box::new(self.wrapper(field(c, "feature_true")?)?),
                feature_false: Box::new(self.wrapper(field(c, "feature_false")?)?),
            }),
            "random_neighbor_spread" => F::RandomNeighborSpread(RandomNeighborSpreadFeature {
                block: self.provider_field(c, "block")?,
                accepted_neighbors: block_ids(field(c, "accepted_neighbors")?)?,
                can_replace: predicate(field(c, "can_replace")?)?,
                attempts: int_provider_field(c, "attempts", 1..=3000)?,
                xz_offset: int_provider_field(c, "xz_offset", -16..=16)?,
                y_offset: int_provider_field(c, "y_offset", -16..=16)?,
            }),
            "random_patch" | "flower" | "no_bonemeal_flower" => {
                let patch = RandomPatchFeature {
                    tries: int_or(c, "tries", 128, 0..=255)? as u8,
                    xz_spread: int_or(c, "xz_spread", 7, 0..=255)? as u8,
                    y_spread: int_or(c, "y_spread", 3, 0..=255)? as u8,
                    feature: self.placed_field(c, "feature")?,
                };
                match name {
                    "flower" => F::Flower(patch),
                    "no_bonemeal_flower" => F::NoBonemealFlower(patch),
                    _ => F::RandomPatch(patch),
                }
            }
            "random_selector" => F::RandomSelector(RandomFeature {
                features: array(c, "features")?
                    .iter()
                    .map(|entry| {
                        Ok(RandomFeatureEntry {
                            feature: self.wrapper(field(entry, "feature")?)?,
                            chance: float(entry, "chance")?,
                        })
                    })
                    .collect::<Decoded<_>>()?,
                default: Box::new(self.wrapper(field(c, "default")?)?),
            }),
            "weighted_random_selector" => {
                let mut total_weight = 0i32;
                let features = array(c, "features")?
                    .iter()
                    .map(|entry| {
                        let weight = int_or(entry, "weight", 1, 0..=i32::MAX)?;
                        total_weight = total_weight
                            .checked_add(weight)
                            .ok_or_else(|| "weights overflow".to_owned())?;
                        Ok(WeightedRandomFeatureEntry {
                            feature: self.wrapper(field(entry, "data")?)?,
                            weight,
                        })
                    })
                    .collect::<Decoded<_>>()?;
                F::WeightedRandomSelector(WeightedRandomFeature {
                    features,
                    total_weight,
                })
            }
            "simple_random_selector" => F::SimpleRandomSelector(SimpleRandomFeature {
                features: Self::feature_set(c)?
                    .iter()
                    .map(|v| self.owned_placed(v))
                    .collect::<Decoded<_>>()?,
            }),
            "root_system" => F::RootSystem(self.root_system(c)?),
            "sculk_patch" => F::SculkPatch(SculkPatchFeature {
                charge_count: int(c, "charge_count", 1..=32)?,
                amount_per_charge: int(c, "amount_per_charge", 1..=500)?,
                spread_attempts: int(c, "spread_attempts", 1..=64)?,
                growth_rounds: int(c, "growth_rounds", 0..=8)?,
                spread_rounds: int(c, "spread_rounds", 0..=8)?,
            }),
            "sea_pickle" => F::SeaPickle(SeaPickleFeature {
                count: int_provider_field(c, "count", 0..=256)?,
            }),
            "seagrass" => F::Seagrass(SeagrassFeature {
                probability: float(c, "probability")?,
            }),
            "simple_block" => F::SimpleBlock(SimpleBlockFeature {
                to_place: self.provider_field(c, "to_place")?,
                schedule_tick: c.get("schedule_tick").and_then(Value::as_bool),
            }),
            "single_block_pillar" => F::SingleBlockPillar(SingleBlockPillarFeature {
                block: self.provider_field(c, "block")?,
                can_replace: c.get("can_replace").map_or(
                    Ok(crate::generation::block_predicate::BlockPredicate::AlwaysTrue),
                    predicate,
                )?,
                direction: direction(field(c, "direction")?)?,
                chance_to_continue: float_or(c, "chance_to_continue", 1.0)?,
                cap_feature: match c.get("cap_feature") {
                    Some(cap) => Some(self.wrapper(cap)?),
                    None => None,
                },
            }),
            "speleothem" | "pointed_dripstone" => F::Speleothem(SpeleothemFeature {
                base_block: block_state(field(c, "base_block")?)?.id.to_block(),
                pointed_block: speleothem_block(field(c, "pointed_block")?)?,
                replaceable_blocks: static_block_ids(field(c, "replaceable_blocks")?)?,
                chance_of_taller_generation: float_or(c, "chance_of_taller_generation", 0.2)?,
                chance_of_directional_spread: float_or(c, "chance_of_directional_spread", 0.7)?,
                chance_of_spread_radius2: float_or(c, "chance_of_spread_radius2", 0.5)?,
                chance_of_spread_radius3: float_or(c, "chance_of_spread_radius3", 0.5)?,
            }),
            "speleothem_cluster" | "dripstone_cluster" => {
                F::SpeleothemCluster(Box::new(speleothem_cluster(c)?))
            }
            "spring_feature" => F::SpringFeature(SpringFeatureFeature {
                state: fluid_block(field(c, "state")?)?,
                requires_block_below: bool_or(c, "requires_block_below", true)?,
                rock_count: int_or(c, "rock_count", 4, i32::MIN..=i32::MAX)?,
                hole_count: int_or(c, "hole_count", 1, i32::MIN..=i32::MAX)?,
                valid_blocks: block_wrapper(field(c, "valid_blocks")?)?,
            }),
            "stepped_column_cluster" => F::SteppedColumnCluster(SteppedColumnClusterFeature {
                block: self.provider_field(c, "block")?,
                continue_through: predicate(field(c, "continue_through")?)?,
                can_replace: predicate(field(c, "can_replace")?)?,
                cannot_place_on: block_tag(
                    string(c, "cannot_place_on")?
                        .strip_prefix('#')
                        .ok_or_else(|| "'cannot_place_on' must be a #tag".to_owned())?,
                )?,
                cluster_reach: int_provider_field(c, "cluster_reach", 0..=13)?,
                column_count: int_provider_field(c, "column_count", 1..=150)?,
                column_reach: int_provider_field(c, "column_reach", 0..=3)?,
                height: int_provider_field(c, "height", 1..=10)?,
            }),
            "template" => F::Template(template(c)?),
            "tree" => F::Tree(Box::new(self.tree(c)?)),
            "twisting_vines" => F::TwistingVines(TwistingVinesFeature {
                spread_width: int(c, "spread_width", 1..=64)?,
                spread_height: int(c, "spread_height", 1..=64)?,
                max_height: int(c, "max_height", 1..=256)?,
            }),
            "underwater_magma" => F::UnderwaterMagma(UnderwaterMagmaFeature {
                floor_search_range: int(c, "floor_search_range", 0..=512)?,
                placement_radius: int(c, "placement_radius_around_floor", 0..=64)?,
                placement_probability: float(c, "placement_probability_per_valid_position")?,
            }),
            "vegetation_patch" => F::VegetationPatch(self.vegetation_patch(c)?),
            "waterlogged_vegetation_patch" => {
                F::WaterloggedVegetationPatch(WaterloggedVegetationPatchFeature {
                    base: self.vegetation_patch(c)?,
                })
            }
            "vines" => F::Vines(VinesFeature),
            "void_start_platform" => F::VoidStartPlatform(VoidStartPlatformFeature),
            "weeping_vines" => F::WeepingVines(WeepingVinesFeature),
            other => return Err(super::unknown_type(other)),
        })
    }

    fn huge_mushroom(&mut self, c: &Value) -> Decoded<HugeMushroomConfig> {
        Ok(HugeMushroomConfig {
            cap_provider: self.provider_field(c, "cap_provider")?,
            stem_provider: self.provider_field(c, "stem_provider")?,
            foliage_radius: int_or(c, "foliage_radius", 2, 0..=16)?,
            can_place_on: predicate(field(c, "can_place_on")?)?,
        })
    }

    fn geode(&mut self, c: &Value) -> Decoded<GeodeFeature> {
        let blocks = field(c, "blocks")?;
        let layers = field(c, "layers")?;
        let crack = field(c, "crack")?;
        let inner_placements = array(blocks, "inner_placements")?
            .iter()
            .map(state_codec)
            .collect::<Decoded<Vec<_>>>()?;
        if inner_placements.is_empty() {
            return Err("'inner_placements' must not be empty".to_owned());
        }
        let points = |key: &str, min: i32, max: i32, low: i32, high: i32| {
            c.get(key).map_or_else(
                || Ok(super::uniform(min, max)),
                |value| int_provider(value, low..=high).map_err(|e| format!("'{key}': {e}")),
            )
        };
        Ok(GeodeFeature {
            filling_provider: self.provider_field(blocks, "filling_provider")?,
            inner_layer_provider: self.provider_field(blocks, "inner_layer_provider")?,
            alternate_inner_layer_provider: self
                .provider_field(blocks, "alternate_inner_layer_provider")?,
            middle_layer_provider: self.provider_field(blocks, "middle_layer_provider")?,
            outer_layer_provider: self.provider_field(blocks, "outer_layer_provider")?,
            inner_placements,
            cannot_replace: block_wrapper(field(blocks, "cannot_replace")?)?,
            invalid_blocks: block_wrapper(field(blocks, "invalid_blocks")?)?,
            filling: double_or(layers, "filling", 1.7)?,
            inner_layer: double_or(layers, "inner_layer", 2.2)?,
            middle_layer: double_or(layers, "middle_layer", 3.2)?,
            outer_layer: double_or(layers, "outer_layer", 4.2)?,
            generate_crack_chance: double_or(crack, "generate_crack_chance", 1.0)?,
            base_crack_size: double_or(crack, "base_crack_size", 2.0)?,
            crack_point_offset: int_or(crack, "crack_point_offset", 2, 0..=10)?,
            use_potential_placements_chance: double_or(c, "use_potential_placements_chance", 0.35)?,
            use_alternate_layer0_chance: double_or(c, "use_alternate_layer0_chance", 0.0)?,
            placements_require_layer0_alternate: bool_or(
                c,
                "placements_require_layer0_alternate",
                true,
            )?,
            outer_wall_distance: points("outer_wall_distance", 4, 5, 1, 20)?,
            distribution_points: points("distribution_points", 3, 4, 1, 20)?,
            point_offset: points("point_offset", 1, 2, 0, 10)?,
            min_gen_offset: int_or(c, "min_gen_offset", -16, -32..=32)?,
            max_gen_offset: int_or(c, "max_gen_offset", 16, -32..=32)?,
            noise_multiplier: double_or(c, "noise_multiplier", 0.05)?,
            invalid_blocks_threshold: int(c, "invalid_blocks_threshold", i32::MIN..=i32::MAX)?,
        })
    }

    fn vegetation_patch(&mut self, c: &Value) -> Decoded<VegetationPatchFeature> {
        Ok(VegetationPatchFeature {
            replaceable: block_set_predicate(field(c, "replaceable")?)?,
            ground_state: self.provider_field(c, "ground_state")?,
            vegetation_feature: self.placed_field(c, "vegetation_feature")?,
            surface: match string(c, "surface")? {
                "floor" => VerticalSurfaceType::Floor,
                "ceiling" => VerticalSurfaceType::Ceiling,
                other => return Err(format!("unknown surface '{other}'")),
            },
            depth: int_provider_field(c, "depth", 1..=128)?,
            extra_bottom_block_chance: float(c, "extra_bottom_block_chance")?,
            vertical_range: int(c, "vertical_range", 1..=256)?,
            vegetation_chance: float(c, "vegetation_chance")?,
            xz_radius: int_provider_field(c, "xz_radius", 0..=64)?,
            extra_edge_column_chance: float(c, "extra_edge_column_chance")?,
        })
    }

    fn root_system(&mut self, c: &Value) -> Decoded<RootSystemFeature> {
        let span = if c.get("hanging_roots_vertical_span").is_some() {
            "hanging_roots_vertical_span"
        } else {
            "hanging_root_vertical_span"
        };
        Ok(RootSystemFeature {
            feature: self.placed_field(c, "feature")?,
            required_vertical_space_for_tree: int(c, "required_vertical_space_for_tree", 1..=64)?,
            level_test_distance: int_or(c, "level_test_distance", 0, 0..=16)?,
            max_level_deviation: int_or(c, "max_level_deviation", 0, 0..=64)?,
            root_radius: int(c, "root_radius", 1..=64)?,
            root_replaceable: block_set_predicate(field(c, "root_replaceable")?)?,
            root_state_provider: self.provider_field(c, "root_state_provider")?,
            root_placement_attempts: int(c, "root_placement_attempts", 1..=256)?,
            root_column_max_height: int(c, "root_column_max_height", 1..=4096)?,
            hanging_root_radius: int(c, "hanging_root_radius", 1..=64)?,
            hanging_roots_vertical_span: int(c, span, 1..=16)?,
            hanging_root_state_provider: self.provider_field(c, "hanging_root_state_provider")?,
            hanging_root_placement_attempts: int(c, "hanging_root_placement_attempts", 1..=256)?,
            allowed_vertical_water_for_tree: int(c, "allowed_vertical_water_for_tree", 1..=64)?,
            allowed_tree_position: predicate(field(c, "allowed_tree_position")?)?,
        })
    }
}

fn beam_target(c: &Value) -> Decoded<Option<BlockPos>> {
    let Some(value) = c.get("crystal_beam_target") else {
        return Ok(None);
    };
    let pos = vec3(value, 30_000_000)?;
    Ok(Some(BlockPos::new(pos.x, pos.y, pos.z)))
}

fn ore_targets(c: &Value) -> Decoded<Vec<OreTarget>> {
    array(c, "targets")?
        .iter()
        .map(|target| {
            Ok(OreTarget {
                target: rule_test(field(target, "target")?)?,
                state: block_state(field(target, "state")?)?,
            })
        })
        .collect()
}

fn block_wrapper(value: &Value) -> Decoded<BlockWrapper> {
    Ok(BlockWrapper::Multi(
        block_list(value)?
            .into_iter()
            .map(|b| b.name.to_owned())
            .collect(),
    ))
}

/// The block a fluid state turns into, like vanilla's `FluidState.createLegacyBlock`.
fn fluid_block(fluid: &Value) -> Decoded<&'static BlockState> {
    let property = |key: &str| {
        fluid
            .get("properties")
            .or_else(|| fluid.get("Properties"))
            .and_then(|p| p.get(key))
            .and_then(Value::as_str)
    };
    let id = fluid
        .as_str()
        .or_else(|| {
            fluid
                .get("id")
                .or_else(|| fluid.get("Name"))
                .and_then(Value::as_str)
        })
        .ok_or_else(|| "expected a fluid state".to_owned())?;
    let still = strip(id).replace("flowing_", "");
    let level = if property("source") == Some("false") || property("level").is_some() {
        let amount: i64 = property("level").and_then(|l| l.parse().ok()).unwrap_or(8);
        let falling = if property("falling") == Some("true") {
            8
        } else {
            0
        };
        8 - amount.clamp(0, 8) + falling
    } else {
        0
    };
    block_state(&serde_json::json!({
        "id": still,
        "properties": { "level": level.to_string() }
    }))
}

fn speleothem_block(value: &Value) -> Decoded<&'static Block> {
    let block = block_state(value)?.id.to_block();
    if block != &Block::ICICLE && !PointedDripstoneLikeProperties::handles_block_id(block.id) {
        return Err(format!("{} is not a speleothem", block.name));
    }
    Ok(block)
}

fn speleothem_cluster(c: &Value) -> Decoded<SpeleothemClusterFeature> {
    let placement_options = match c.get("placement_options") {
        None => PlacementOptions {
            placement_mode: PlacementMode::FloorAndCeiling,
            base_block_transformer: BaseBlockTransformer::None,
            allow_water_placement: true,
        },
        Some(options) => PlacementOptions {
            placement_mode: match string(options, "placement_mode")? {
                "floor_and_ceiling" => PlacementMode::FloorAndCeiling,
                "floor_only" => PlacementMode::FloorOnly,
                "ceiling_only" => PlacementMode::CeilingOnly,
                other => return Err(format!("unknown placement mode '{other}'")),
            },
            base_block_transformer: match string(options, "base_block_transformer")? {
                "none" => BaseBlockTransformer::None,
                "set_attached" => BaseBlockTransformer::SetAttached,
                other => return Err(format!("unknown base block transformer '{other}'")),
            },
            allow_water_placement: bool_or(options, "allow_water_placement", true)?,
        },
    };
    Ok(SpeleothemClusterFeature {
        base_block: block_state(field(c, "base_block")?)?.id.to_block(),
        pointed_block: speleothem_block(field(c, "pointed_block")?)?,
        replaceable_blocks: static_block_ids(field(c, "replaceable_blocks")?)?,
        floor_to_ceiling_search_range: int(c, "floor_to_ceiling_search_range", 1..=512)?,
        height: int_provider_field(c, "height", 1..=128)?,
        radius: int_provider_field(c, "radius", 1..=128)?,
        max_stalagmite_stalactite_height_diff: int(
            c,
            "max_stalagmite_stalactite_height_diff",
            0..=64,
        )?,
        height_deviation: int(c, "height_deviation", 1..=64)?,
        speleothem_block_layer_thickness: int_provider_field(
            c,
            "speleothem_block_layer_thickness",
            0..=128,
        )?,
        density: float_provider_field(c, "density")?,
        wetness: float_provider_field(c, "wetness")?,
        chance_of_speleothem_at_max_distance_from_center: float(
            c,
            "chance_of_speleothem_at_max_distance_from_center",
        )?,
        max_distance_from_edge_affecting_chance_of_speleothem: int(
            c,
            "max_distance_from_edge_affecting_chance_of_speleothem",
            1..=64,
        )?,
        max_distance_from_center_affecting_height_bias: int(
            c,
            "max_distance_from_center_affecting_height_bias",
            1..=64,
        )?,
        placement_options,
    })
}

fn multiface_growth(c: &Value) -> Decoded<MultifaceGrowthFeature> {
    let place_block = block(string(c, "block")?)?;
    if !GlowLichenLikeProperties::handles_block_id(place_block.id) {
        return Err(format!("{} is not a multiface block", place_block.name));
    }
    Ok(MultifaceGrowthFeature {
        place_block: place_block.id,
        search_range: int_or(c, "search_range", 10, 1..=64)?,
        can_place_on_floor: bool_or(c, "can_place_on_floor", false)?,
        can_place_on_ceiling: bool_or(c, "can_place_on_ceiling", false)?,
        can_place_on_wall: bool_or(c, "can_place_on_wall", false)?,
        chance_of_spreading: float_or(c, "chance_of_spreading", 0.5)?,
        can_be_placed_on: block_ids(field(c, "can_be_placed_on")?)?,
    })
}

fn fossil(c: &Value) -> Decoded<FossilFeature> {
    let names = |key: &str| {
        array(c, key)?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(intern_str)
                    .ok_or_else(|| format!("'{key}' must name templates"))
            })
            .collect::<Decoded<Vec<_>>>()
    };
    let processor = |key: &str| match strip(string(c, key)?) {
        "fossil_rot" => Ok(FossilProcessor::FossilRot),
        "fossil_coal" => Ok(FossilProcessor::Coal),
        "fossil_diamonds" => Ok(FossilProcessor::Diamonds),
        other => Err(format!("unsupported fossil processor '{other}'")),
    };
    let fossil_structures = names("fossil_structures")?;
    if fossil_structures.is_empty() {
        return Err("'fossil_structures' must not be empty".to_owned());
    }
    Ok(FossilFeature {
        fossil_structures,
        overlay_structures: names("overlay_structures")?,
        fossil_processor: processor("fossil_processors")?,
        overlay_processor: processor("overlay_processors")?,
        max_empty_corners_allowed: int(c, "max_empty_corners_allowed", 0..=7)? as u8,
    })
}

fn template(c: &Value) -> Decoded<TemplateFeature> {
    let mut total = 0i32;
    let templates = array(c, "templates")?
        .iter()
        .map(|entry| {
            let weight = int_or(entry, "weight", 1, 0..=i32::MAX)?;
            total = total
                .checked_add(weight)
                .ok_or_else(|| "weights overflow".to_owned())?;
            let data = entry.get("data").unwrap_or(entry);
            let rotations = if data.get("rotations").is_some() {
                array(data, "rotations")?
                    .iter()
                    .map(|r| match r.as_str() {
                        Some("none") => Ok(Rotation::None),
                        Some("clockwise_90") => Ok(Rotation::Clockwise90),
                        Some("180") => Ok(Rotation::Rotate180),
                        Some("counterclockwise_90") => Ok(Rotation::CounterClockwise90),
                        _ => Err(format!("unknown rotation {r}")),
                    })
                    .collect::<Decoded<Vec<_>>>()?
            } else {
                vec![
                    Rotation::None,
                    Rotation::Clockwise90,
                    Rotation::Rotate180,
                    Rotation::CounterClockwise90,
                ]
            };
            if rotations.is_empty() {
                return Err("'rotations' must not be empty".to_owned());
            }
            Ok(TemplateEntry {
                weight,
                template: string(data, "id")?.to_owned(),
                rotations,
            })
        })
        .collect::<Decoded<Vec<_>>>()?;
    if total == 0 {
        return Err("'templates' must not be empty".to_owned());
    }
    let processors = match c.get("processors") {
        None => TemplateProcessors::Inline([].into()),
        Some(Value::String(id)) => TemplateProcessors::Named(id.clone()),
        Some(list) => {
            let entries = list
                .as_array()
                .or_else(|| list.get("processors").and_then(Value::as_array))
                .ok_or_else(|| "invalid 'processors'".to_owned())?;
            TemplateProcessors::Inline(parse_inline_processors(entries))
        }
    };
    Ok(TemplateFeature {
        templates,
        processors,
    })
}
