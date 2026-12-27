//! The parts of `minecraft:tree` and `minecraft:fallen_tree`.

use lodatium_util::math::int_provider::UniformIntProvider;
use serde_json::Value;
use tracing::warn;

use super::Decoder;
use super::value::{
    Decoded, array, bool_or, direction, field, float, int, int_or, int_provider_field, kind,
    list_or_empty, static_block_ids,
};
use crate::generation::feature::features::tree::{
    TreeFeature,
    decorator::{
        TreeDecorator, alter_ground::AlterGroundTreeDecorator,
        attached_to_leaves::AttachedToLeavesTreeDecorator,
        attached_to_logs::AttachedToLogsTreeDecorator, beehive::BeehiveTreeDecorator,
        cocoa::CocoaTreeDecorator, creaking_heart::CreakingHeartTreeDecorator,
        leave_vine::LeavesVineTreeDecorator, pale_moss::PaleMossTreeDecorator,
        place_on_ground::PlaceOnGroundTreeDecorator, trunk_vine::TrunkVineTreeDecorator,
    },
    foliage::{
        FoliagePlacer, FoliageType, acacia::AcaciaFoliagePlacer, blob::BlobFoliagePlacer,
        bush::BushFoliagePlacer, cherry::CherryFoliagePlacer, dark_oak::DarkOakFoliagePlacer,
        fancy::LargeOakFoliagePlacer, jungle::JungleFoliagePlacer,
        mega_pine::MegaPineFoliagePlacer, pine::PineFoliagePlacer, poplar::PoplarFoliagePlacer,
        random_spread::RandomSpreadFoliagePlacer, spruce::SpruceFoliagePlacer,
    },
    root::{
        RootPlacer,
        mangrove::{AboveRootPlacement, MangroveRootPlacement, MangroveRootPlacer},
    },
    trunk::{
        TrunkPlacer, TrunkType, bending::BendingTrunkPlacer, cherry::CherryTrunkPlacer,
        dark_oak::DarkOakTrunkPlacer, fancy::FancyTrunkPlacer, forking::ForkingTrunkPlacer,
        giant::GiantTrunkPlacer, mega_jungle::MegaJungleTrunkPlacer, poplar::PoplarTrunkPlacer,
        straight::StraightTrunkPlacer, upwards_branching::UpwardsBranchingTrunkPlacer,
    },
};
use crate::generation::feature::size::{
    FeatureSize, FeatureSizeType, ThreeLayersFeatureSize, TwoLayersFeatureSize,
};

fn small(value: &Value, key: &str, max: i32) -> Decoded<u8> {
    Ok(int(value, key, 0..=max)? as u8)
}

fn small_or(value: &Value, key: &str, default: i32, max: i32) -> Decoded<u8> {
    Ok(int_or(value, key, default, 0..=max)? as u8)
}

impl Decoder<'_> {
    pub(super) fn tree(&mut self, value: &Value) -> Decoded<TreeFeature> {
        // `dirt_provider` is what packs older than 26.x call the block below the trunk.
        let below_trunk = value
            .get("below_trunk_provider")
            .or_else(|| value.get("dirt_provider"))
            .ok_or_else(|| "missing field 'below_trunk_provider'".to_owned())?;
        Ok(TreeFeature {
            trunk_provider: self.state_provider(field(value, "trunk_provider")?)?,
            trunk_placer: trunk_placer(field(value, "trunk_placer")?)?,
            foliage_provider: self.state_provider(field(value, "foliage_provider")?)?,
            foliage_placer: foliage_placer(field(value, "foliage_placer")?)?,
            minimum_size: feature_size(field(value, "minimum_size")?)?,
            ignore_vines: bool_or(value, "ignore_vines", false)?,
            below_trunk_provider: self.state_provider(below_trunk)?,
            decorators: self.decorators(value, "decorators")?,
            root_placer: match value.get("root_placer") {
                Some(placer) if !placer.is_null() => Some(self.root_placer(placer)?),
                _ => None,
            },
        })
    }

    pub(super) fn decorators(&mut self, value: &Value, key: &str) -> Decoded<Vec<TreeDecorator>> {
        let mut decorators = Vec::new();
        if value.get(key).is_some() {
            for entry in array(value, key)? {
                if kind(entry) == "shelf_mushroom" {
                    // Not implemented here; codegen drops it from the built-in trees too.
                    if super::warn_once("tree decorator shelf_mushroom") {
                        warn!("Unsupported tree decorator type 'shelf_mushroom' skipped");
                    }
                    continue;
                }
                decorators.push(self.decorator(entry)?);
            }
        }
        Ok(decorators)
    }

    fn decorator(&mut self, value: &Value) -> Decoded<TreeDecorator> {
        let probability = || float(value, "probability");
        let directions = || list_or_empty(value, "directions", direction);
        Ok(match kind(value) {
            "trunk_vine" => TreeDecorator::TrunkVine(TrunkVineTreeDecorator),
            "leave_vine" => TreeDecorator::LeaveVine(LeavesVineTreeDecorator {
                probability: probability()?,
            }),
            "cocoa" => TreeDecorator::Cocoa(CocoaTreeDecorator {
                probability: probability()?,
            }),
            "beehive" => TreeDecorator::Beehive(BeehiveTreeDecorator {
                probability: probability()?,
            }),
            "creaking_heart" => TreeDecorator::CreakingHeart(CreakingHeartTreeDecorator {
                probability: probability()?,
            }),
            "alter_ground" => TreeDecorator::AlterGround(AlterGroundTreeDecorator {
                provider: self.state_provider(field(value, "provider")?)?,
            }),
            "attached_to_logs" => TreeDecorator::AttachedToLogs(AttachedToLogsTreeDecorator {
                probability: probability()?,
                block_provider: self.state_provider(field(value, "block_provider")?)?,
                directions: directions()?,
            }),
            "attached_to_leaves" => {
                TreeDecorator::AttachedToLeaves(AttachedToLeavesTreeDecorator {
                    probability: probability()?,
                    exclusion_radius_xz: int(value, "exclusion_radius_xz", 0..=16)?,
                    exclusion_radius_y: int(value, "exclusion_radius_y", 0..=16)?,
                    block_provider: self.state_provider(field(value, "block_provider")?)?,
                    required_empty_blocks: int(value, "required_empty_blocks", 1..=16)?,
                    directions: directions()?,
                })
            }
            "place_on_ground" => TreeDecorator::PlaceOnGround(PlaceOnGroundTreeDecorator {
                tries: int_or(value, "tries", 128, 1..=4096)?,
                radius: int_or(value, "radius", 2, 0..=64)?,
                height: int_or(value, "height", 1, 0..=64)?,
                block_state_provider: self.state_provider(field(value, "block_state_provider")?)?,
            }),
            "pale_moss" => TreeDecorator::PaleMoss(PaleMossTreeDecorator {
                leaves_probability: float(value, "leaves_probability")?,
                trunk_probability: float(value, "trunk_probability")?,
                ground_probability: float(value, "ground_probability")?,
            }),
            other => return Err(format!("unknown tree decorator '{other}'")),
        })
    }

    fn root_placer(&mut self, value: &Value) -> Decoded<RootPlacer> {
        if kind(value) != "mangrove_root_placer" {
            return Err(format!("unknown root placer '{}'", kind(value)));
        }
        let above = match value.get("above_root_placement") {
            Some(above) if !above.is_null() => Some(AboveRootPlacement {
                above_root_provider: self.state_provider(field(above, "above_root_provider")?)?,
                above_root_placement_chance: float(above, "above_root_placement_chance")?,
            }),
            _ => None,
        };
        let placement = field(value, "mangrove_root_placement")?;
        Ok(RootPlacer::Mangrove(MangroveRootPlacer {
            trunk_offset_y: int_provider_field(value, "trunk_offset_y", -64..=64)?,
            root_provider: self.state_provider(field(value, "root_provider")?)?,
            above_root_placement: above,
            mangrove_root_placement: MangroveRootPlacement {
                can_grow_through: static_block_ids(field(placement, "can_grow_through")?)?,
                muddy_roots_in: static_block_ids(field(placement, "muddy_roots_in")?)?,
                muddy_roots_provider: self
                    .state_provider(field(placement, "muddy_roots_provider")?)?,
                max_root_width: int(placement, "max_root_width", 1..=12)?,
                max_root_length: int(placement, "max_root_length", 1..=64)?,
                random_skew_chance: float(placement, "random_skew_chance")?,
            },
        }))
    }
}

fn trunk_placer(value: &Value) -> Decoded<TrunkPlacer> {
    let r#type = match kind(value) {
        "straight_trunk_placer" => TrunkType::Straight(StraightTrunkPlacer),
        "forking_trunk_placer" => TrunkType::Forking(ForkingTrunkPlacer),
        "giant_trunk_placer" => TrunkType::Giant(GiantTrunkPlacer),
        "mega_jungle_trunk_placer" => TrunkType::MegaJungle(MegaJungleTrunkPlacer),
        "dark_oak_trunk_placer" => TrunkType::DarkOak(DarkOakTrunkPlacer),
        "fancy_trunk_placer" => TrunkType::Fancy(FancyTrunkPlacer),
        "bending_trunk_placer" => TrunkType::Bending(BendingTrunkPlacer {
            min_height_for_leaves: int_or(value, "min_height_for_leaves", 1, 1..=i32::MAX)? as u32,
            bend_length: int_provider_field(value, "bend_length", 1..=64)?,
        }),
        "upwards_branching_trunk_placer" => {
            TrunkType::UpwardsBranching(UpwardsBranchingTrunkPlacer {
                extra_branch_steps: int_provider_field(value, "extra_branch_steps", 1..=64)?,
                place_branch_per_log_probability: float(value, "place_branch_per_log_probability")?,
                extra_branch_length: int_provider_field(value, "extra_branch_length", 0..=64)?,
                can_grow_through: static_block_ids(field(value, "can_grow_through")?)?,
            })
        }
        "cherry_trunk_placer" => {
            let start = field(value, "branch_start_offset_from_top")?;
            let min_inclusive = int(start, "min_inclusive", -16..=0)?;
            let max_inclusive = int(start, "max_inclusive", min_inclusive..=0)?;
            TrunkType::Cherry(CherryTrunkPlacer {
                count: int_provider_field(value, "branch_count", 1..=3)?,
                horizontal_length: int_provider_field(value, "branch_horizontal_length", 2..=16)?,
                start_offset_from_top: UniformIntProvider {
                    min_inclusive,
                    max_inclusive,
                },
                end_offset_from_top: int_provider_field(
                    value,
                    "branch_end_offset_from_top",
                    -16..=16,
                )?,
            })
        }
        "poplar_trunk_placer" => TrunkType::Poplar(PoplarTrunkPlacer {
            trunk_height_above_branches: int_provider_field(
                value,
                "trunk_height_above_branches",
                0..=8,
            )?,
            branch_amount: int_provider_field(value, "branch_amount", 1..=4)?,
        }),
        other => return Err(format!("unknown trunk placer '{other}'")),
    };
    Ok(TrunkPlacer {
        base_height: small(value, "base_height", 32)?,
        height_rand_a: small(value, "height_rand_a", 24)?,
        height_rand_b: small(value, "height_rand_b", 24)?,
        r#type,
    })
}

fn foliage_placer(value: &Value) -> Decoded<FoliagePlacer> {
    let height = || int(value, "height", 0..=16);
    let height_provider = |key: &str| int_provider_field(value, key, 0..=24);
    let r#type = match kind(value) {
        "blob_foliage_placer" => FoliageType::Blob(BlobFoliagePlacer { height: height()? }),
        "spruce_foliage_placer" => FoliageType::Spruce(SpruceFoliagePlacer {
            trunk_height: height_provider("trunk_height")?,
        }),
        "pine_foliage_placer" => FoliageType::Pine(PineFoliagePlacer {
            height: height_provider("height")?,
        }),
        "acacia_foliage_placer" => FoliageType::Acacia(AcaciaFoliagePlacer),
        "bush_foliage_placer" => FoliageType::Bush(BushFoliagePlacer { height: height()? }),
        "fancy_foliage_placer" => FoliageType::Fancy(LargeOakFoliagePlacer { height: height()? }),
        "jungle_foliage_placer" => FoliageType::Jungle(JungleFoliagePlacer { height: height()? }),
        "mega_pine_foliage_placer" => FoliageType::MegaPine(MegaPineFoliagePlacer {
            crown_height: height_provider("crown_height")?,
        }),
        "dark_oak_foliage_placer" => FoliageType::DarkOak(DarkOakFoliagePlacer),
        "random_spread_foliage_placer" => FoliageType::RandomSpread(RandomSpreadFoliagePlacer {
            foliage_height: int_provider_field(value, "foliage_height", 1..=512)?,
            leaf_placement_attempts: int(value, "leaf_placement_attempts", 0..=256)?,
        }),
        "cherry_foliage_placer" => FoliageType::Cherry(CherryFoliagePlacer {
            height: int_provider_field(value, "height", 4..=16)?,
            wide_bottom_layer_hole_chance: float(value, "wide_bottom_layer_hole_chance")?,
            corner_hole_chance: float(value, "corner_hole_chance")?,
            hanging_leaves_chance: float(value, "hanging_leaves_chance")?,
            hanging_leaves_extension_chance: float(value, "hanging_leaves_extension_chance")?,
        }),
        "poplar_foliage_placer" => FoliageType::Poplar(PoplarFoliagePlacer {
            height: int_provider_field(value, "height", 5..=16)?,
            side_hole_chance: float(value, "side_hole_chance")?,
        }),
        other => return Err(format!("unknown foliage placer '{other}'")),
    };
    Ok(FoliagePlacer {
        radius: int_provider_field(value, "radius", 0..=16)?,
        offset: int_provider_field(value, "offset", 0..=16)?,
        r#type,
    })
}

fn feature_size(value: &Value) -> Decoded<FeatureSize> {
    let r#type = match kind(value) {
        "two_layers_feature_size" => FeatureSizeType::TwoLayersFeatureSize(TwoLayersFeatureSize {
            limit: small_or(value, "limit", 1, 81)?,
            lower_size: small_or(value, "lower_size", 0, 16)?,
            upper_size: small_or(value, "upper_size", 1, 16)?,
        }),
        "three_layers_feature_size" => {
            FeatureSizeType::ThreeLayersFeatureSize(ThreeLayersFeatureSize {
                limit: small_or(value, "limit", 1, 80)?,
                upper_limit: small_or(value, "upper_limit", 1, 80)?,
                lower_size: small_or(value, "lower_size", 0, 16)?,
                middle_size: small_or(value, "middle_size", 1, 16)?,
                upper_size: small_or(value, "upper_size", 1, 16)?,
            })
        }
        other => return Err(format!("unknown feature size '{other}'")),
    };
    Ok(FeatureSize {
        min_clipped_height: value
            .get("min_clipped_height")
            .map(|_| small(value, "min_clipped_height", 80))
            .transpose()?,
        r#type,
    })
}
