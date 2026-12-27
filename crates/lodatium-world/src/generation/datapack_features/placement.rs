//! Placement modifiers of a `placed_feature`.

use std::num::NonZero;

use lodatium_util::math::position::BlockPos;
use serde_json::Value;

use super::provider::predicate;
use super::value::{
    Decoded, array, bool_or, direction, double, double_or, field, float, heightmap, int, int_or,
    int_provider_field, kind, vec3, y_offset,
};
use crate::generation::feature::placed_features::{
    BiasedToBottomHeight, BlockFilterPlacementModifier, CountOnEveryLayerPlacementModifier,
    CountPlacementModifier, CuboidPlacementModifier, EnvironmentScanPlacementModifier,
    HeightRangePlacementModifier, HeightmapPlacementModifier, NoiseBasedCountPlacementModifier,
    NoiseThresholdCountPlacementModifier, OffsetPlacementModifier, PlacementModifier,
    RarityFilterPlacementModifier, SquarePlacementModifier,
    SurfaceThresholdFilterPlacementModifier, SurfaceWaterDepthFilterPlacementModifier,
};
use crate::generation::height_provider::{
    HeightProvider, TrapezoidHeightProvider, UniformHeightProvider,
    VeryBiasedToBottomHeightProvider,
};

/// `biome_feature` is the id the `biome` filter looks for, `None` for an inline placed feature
/// that no biome can list.
pub(super) fn modifiers(
    value: &Value,
    biome_feature: Option<&str>,
) -> Decoded<Vec<PlacementModifier>> {
    let mut decoded = Vec::new();
    if value.get("placement").is_some() {
        for entry in array(value, "placement")? {
            if kind(entry) == "biome" && biome_feature.is_none() {
                continue;
            }
            decoded.push(modifier(entry, biome_feature, 0)?);
        }
    }
    Ok(decoded)
}

#[expect(clippy::too_many_lines, reason = "one arm per modifier type")]
fn modifier(value: &Value, biome_feature: Option<&str>, depth: u8) -> Decoded<PlacementModifier> {
    Ok(match kind(value) {
        "biome" => PlacementModifier::DatapackBiome(biome_feature.unwrap_or_default().into()),
        "in_square" => PlacementModifier::InSquare(SquarePlacementModifier),
        "count" => PlacementModifier::Count(CountPlacementModifier {
            count: int_provider_field(value, "count", 0..=4096)?,
        }),
        "count_on_every_layer" => {
            PlacementModifier::CountOnEveryLayer(CountOnEveryLayerPlacementModifier {
                count: int_provider_field(value, "count", 0..=256)?,
            })
        }
        "rarity_filter" => PlacementModifier::RarityFilter(RarityFilterPlacementModifier {
            chance: int(value, "chance", 1..=i32::MAX)? as u32,
        }),
        "random_chance" => PlacementModifier::RandomChance(float(value, "chance")?),
        "heightmap" => PlacementModifier::Heightmap(HeightmapPlacementModifier {
            heightmap: heightmap(field(value, "heightmap")?)?,
        }),
        "height_range" => height_range(field(value, "height")?)?,
        "block_predicate_filter" => {
            PlacementModifier::BlockPredicateFilter(BlockFilterPlacementModifier {
                predicate: predicate(field(value, "predicate")?)?,
            })
        }
        "surface_relative_threshold_filter" => {
            let bound = |key: &str| {
                value
                    .get(key)
                    .map(|_| int(value, key, i32::MIN..=i32::MAX))
                    .transpose()
            };
            PlacementModifier::SurfaceRelativeThresholdFilter(
                SurfaceThresholdFilterPlacementModifier {
                    heightmap: heightmap(field(value, "heightmap")?)?,
                    min_inclusive: bound("min_inclusive")?,
                    max_inclusive: bound("max_inclusive")?,
                },
            )
        }
        "surface_water_depth_filter" => {
            PlacementModifier::SurfaceWaterDepthFilter(SurfaceWaterDepthFilterPlacementModifier {
                max_water_depth: int(value, "max_water_depth", i32::MIN..=i32::MAX)?,
            })
        }
        "noise_based_count" => {
            PlacementModifier::NoiseBasedCount(NoiseBasedCountPlacementModifier {
                to_count_ratio: int(value, "noise_to_count_ratio", i32::MIN..=i32::MAX)?,
                factor: double(value, "noise_factor")?,
                offset: double_or(value, "noise_offset", 0.0)?,
            })
        }
        "noise_threshold_count" => {
            PlacementModifier::NoiseThresholdCount(NoiseThresholdCountPlacementModifier {
                noise_level: double(value, "noise_level")?,
                below_noise: int(value, "below_noise", i32::MIN..=i32::MAX)?,
                above_noise: int(value, "above_noise", i32::MIN..=i32::MAX)?,
            })
        }
        "environment_scan" => {
            PlacementModifier::EnvironmentScan(EnvironmentScanPlacementModifier {
                direction_of_search: direction(field(value, "direction_of_search")?)?,
                target_condition: predicate(field(value, "target_condition")?)?,
                allowed_search_condition: value
                    .get("allowed_search_condition")
                    .map(predicate)
                    .transpose()?,
                max_steps: int(value, "max_steps", 1..=32)?,
            })
        }
        "offset" => PlacementModifier::Offset(OffsetPlacementModifier {
            x: int_provider_field(value, "x", -16..=16)?,
            y: int_provider_field(value, "y", -16..=16)?,
            z: int_provider_field(value, "z", -16..=16)?,
        }),
        // The older spelling of `offset`, with one spread for both horizontal axes.
        "random_offset" => PlacementModifier::Offset(OffsetPlacementModifier {
            x: int_provider_field(value, "xz_spread", -16..=16)?,
            y: int_provider_field(value, "y_spread", -16..=16)?,
            z: int_provider_field(value, "xz_spread", -16..=16)?,
        }),
        "fixed_placement" => PlacementModifier::FixedPlacement(
            array(value, "positions")?
                .iter()
                .map(|p| Ok(BlockPos(vec3(p, 30_000_000)?)))
                .collect::<Decoded<_>>()?,
        ),
        "cuboid" => PlacementModifier::Cuboid(CuboidPlacementModifier {
            xz_size: int_provider_field(value, "xz_size", 1..=16)?,
            y_size: int_provider_field(value, "y_size", 1..=16)?,
            include_edges: bool_or(value, "include_edges", true)?,
            include_interior: bool_or(value, "include_interior", true)?,
        }),
        "randomly_selected" => {
            if depth > 4 {
                return Err("randomly_selected nested too deeply".to_owned());
            }
            let choices = array(value, "placements")?
                .iter()
                .map(|p| modifier(p, biome_feature, depth + 1))
                .collect::<Decoded<Vec<_>>>()?;
            if choices.is_empty() {
                return Err("'placements' must not be empty".to_owned());
            }
            PlacementModifier::RandomlySelected(choices)
        }
        other => return Err(format!("unknown placement modifier '{other}'")),
    })
}

fn height_range(value: &Value) -> Decoded<PlacementModifier> {
    let min = || y_offset(field(value, "min_inclusive")?);
    let max = || y_offset(field(value, "max_inclusive")?);
    let height = match kind(value) {
        // A bare anchor is a constant height, which draws no random number.
        "" => return Ok(PlacementModifier::ConstantHeight(y_offset(value)?)),
        "constant" => {
            return Ok(PlacementModifier::ConstantHeight(y_offset(field(
                value, "value",
            )?)?));
        }
        "biased_to_bottom" => {
            return Ok(PlacementModifier::BiasedToBottomHeight(
                BiasedToBottomHeight {
                    min_inclusive: min()?,
                    max_inclusive: max()?,
                    inner: int_or(value, "inner", 1, 1..=4096)?,
                },
            ));
        }
        "uniform" => HeightProvider::Uniform(UniformHeightProvider {
            min_inclusive: min()?,
            max_inclusive: max()?,
        }),
        "trapezoid" => HeightProvider::Trapezoid(TrapezoidHeightProvider {
            min_inclusive: min()?,
            max_inclusive: max()?,
            plateau: value
                .get("plateau")
                .map(|_| int(value, "plateau", 0..=4096))
                .transpose()?,
        }),
        "very_biased_to_bottom" => {
            HeightProvider::VeryBiasedToBottom(VeryBiasedToBottomHeightProvider {
                min_inclusive: min()?,
                max_inclusive: max()?,
                inner: NonZero::new(int_or(value, "inner", 1, 1..=4096)? as u32),
            })
        }
        other => return Err(format!("unknown height provider '{other}'")),
    };
    Ok(PlacementModifier::HeightRange(
        HeightRangePlacementModifier { height },
    ))
}
