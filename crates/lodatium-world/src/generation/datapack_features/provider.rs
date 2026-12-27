//! Block state providers, block predicates and rule tests.

use lodatium_data::block_properties::PropertyKey;
use lodatium_data::tag::RegistryKey;
use lodatium_util::DoublePerlinNoiseParametersCodec;
use lodatium_util::math::pool::Weighted;
use serde_json::Value;

use super::Decoder;
use super::value::{
    Decoded, array, block_list, block_state, block_states, block_tag, direction, double_or, field,
    float, float_or, heightmap, int, int_provider_field, kind, state_codec, string, strip, vec3,
    y_offset,
};
use crate::biome::datapack::resolve_biome_id;
use crate::generation::block_predicate::{
    AllOfBlockPredicate, AnyOfBlockPredicate, BelowHeightmapBlockPredicate, BlockPredicate,
    HasSturdyFacePredicate, HeightRangeBlockPredicate, InsideWorldBoundsBlockPredicate,
    MatchingBiomesBlockPredicate, MatchingBlockTagPredicate, MatchingBlocksBlockPredicate,
    MatchingBlocksWrapper, MatchingFluidsBlockPredicate, NotBlockPredicate,
    OffsetBlocksBlockPredicate, ReplaceableBlockPredicate, SolidBlockPredicate,
    UnobstructedBlockPredicate, VolumeMatchBlockPredicate, WouldSurviveBlockPredicate,
};
use crate::generation::block_state_provider::{
    BlockStateProvider, BlockStateRule, DualNoiseBlockStateProvider, NoiseBlockStateProvider,
    NoiseBlockStateProviderBase, NoiseThresholdBlockStateProvider, RandomizedIntBlockStateProvider,
    RotatedBlockStateProvider, RuleBasedBlockStateProvider, SimpleStateProvider,
    WeightedBlockStateProvider,
};
use crate::generation::datapack_worldgen::{normalize_id, parse_noise_params_json};
use crate::generation::rule::{
    RuleTest, block_match::BlockMatchRuleTest, block_state_match::BlockStateMatchRuleTest,
    random_block_match::RandomBlockMatchRuleTest,
    random_block_state_match::RandomBlockStateMatchRuleTest, tag_match::TagMatchRuleTest,
};

/// The providers of the built-in `worldgen/block_state_provider` registry, which codegen inlines
/// into the features that use them instead of keeping a table.
fn vanilla_provider(id: &str) -> Option<&'static str> {
    macro_rules! embedded {
        ($($name:literal),*) => {
            match strip(id) {
                $($name => Some(include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../assets/datapack/data/minecraft/worldgen/block_state_provider/",
                    $name,
                    ".json"
                ))),)*
                _ => None,
            }
        };
    }
    embedded!(
        "cave_vines_body",
        "cave_vines_head",
        "flower_flower_forest",
        "flower_meadow",
        "flower_plain",
        "mangrove_propagule",
        "podzol_beneath_tree",
        "soil_beneath_tree"
    )
}

impl Decoder<'_> {
    pub(super) fn state_provider(&mut self, value: &Value) -> Decoded<BlockStateProvider> {
        self.node(|d| d.untracked_state_provider(value))
    }

    fn untracked_state_provider(&mut self, value: &Value) -> Decoded<BlockStateProvider> {
        if let Some(id) = value.as_str() {
            return self.referenced_state_provider(id);
        }
        if value.get("type").is_none() {
            if value.get("rules").is_some() {
                return self.rule_based_provider(value);
            }
            return simple(value);
        }
        Ok(match kind(value) {
            "simple" | "simple_state_provider" => simple(value.get("state").unwrap_or(value))?,
            "weighted" | "weighted_state_provider" => weighted_provider(value)?,
            "copy_properties" | "copy_properties_provider" => BlockStateProvider::CopyProperties(
                Box::new(self.state_provider(field(value, "source")?)?),
            ),
            "rotated" | "rotated_block_provider" => {
                BlockStateProvider::Rotated(RotatedBlockStateProvider {
                    source: Box::new(self.state_provider(field(value, "state")?)?),
                    direction: value.get("direction").map(direction).transpose()?,
                })
            }
            "noise" | "noise_provider" => BlockStateProvider::NoiseProvider(noise_provider(value)?),
            "noise_threshold" | "noise_threshold_provider" => {
                BlockStateProvider::NoiseThreshold(NoiseThresholdBlockStateProvider {
                    base: noise_base(value)?,
                    threshold: float(value, "threshold")?,
                    high_chance: float(value, "high_chance")?,
                    default_state: block_state(field(value, "default_state")?)?,
                    low_states: block_states(value, "low_states")?,
                    high_states: block_states(value, "high_states")?,
                })
            }
            "dual_noise" | "dual_noise_provider" => dual_noise_provider(value)?,
            "randomized_int" | "randomized_int_state_provider" => {
                let name = string(value, "property")?;
                BlockStateProvider::RandomizedInt(RandomizedIntBlockStateProvider {
                    source: Box::new(self.state_provider(field(value, "source")?)?),
                    property: PropertyKey::from_str(name)
                        .ok_or_else(|| format!("unknown property {name}"))?,
                    values: int_provider_field(value, "values", 0..=255)?,
                })
            }
            "rule_based" | "rule_based_state_provider" => self.rule_based_provider(value)?,
            "random_block" => {
                // An empty set places nothing, which packs use to leave a block as it is.
                BlockStateProvider::RandomBlock(
                    block_list(field(value, "blocks")?)?
                        .into_iter()
                        .map(|block| block.default_state)
                        .collect(),
                )
            }
            other => return Err(format!("unknown block state provider '{other}'")),
        })
    }

    /// A string is a provider of the `block_state_provider` registry, or else a block id.
    fn referenced_state_provider(&mut self, id: &str) -> Decoded<BlockStateProvider> {
        let key = crate::generation::datapack_worldgen::normalize_id(id);
        let snapshot = self.snapshot;
        if let Some(json) = snapshot.block_state_providers.get(&key) {
            return self.nested(format!("block_state_provider {key}"), |d| {
                d.state_provider(json)
            });
        }
        if let Some(text) = vanilla_provider(id) {
            let json: Value = serde_json::from_str(text).map_err(|e| format!("{id}: {e}"))?;
            return self.state_provider(&json);
        }
        simple(&Value::String(id.to_owned()))
            .map_err(|_| format!("unknown block state provider or block {id}"))
    }

    fn rule_based_provider(&mut self, value: &Value) -> Decoded<BlockStateProvider> {
        let rules = array(value, "rules")?
            .iter()
            .map(|rule| {
                Ok(BlockStateRule {
                    if_true: predicate(field(rule, "if_true")?)?,
                    then: self.state_provider(field(rule, "then")?)?,
                })
            })
            .collect::<Decoded<_>>()?;
        let fallback = match value.get("fallback") {
            Some(fallback) => Some(Box::new(self.state_provider(fallback)?)),
            None => None,
        };
        Ok(BlockStateProvider::Rule(RuleBasedBlockStateProvider {
            fallback,
            rules,
        }))
    }
}

fn simple(state: &Value) -> Decoded<BlockStateProvider> {
    Ok(BlockStateProvider::Simple(SimpleStateProvider {
        state: block_state(state)?,
    }))
}

fn weighted_provider(value: &Value) -> Decoded<BlockStateProvider> {
    let mut total = 0i32;
    let entries = array(value, "entries")?
        .iter()
        .map(|entry| {
            let weight = int(entry, "weight", 0..=i32::MAX)?;
            total = total
                .checked_add(weight)
                .ok_or_else(|| "weights overflow".to_owned())?;
            Ok(Weighted {
                data: block_state(field(entry, "data")?)?,
                weight,
            })
        })
        .collect::<Decoded<_>>()?;
    if total == 0 {
        return Err("empty weighted state provider".to_owned());
    }
    Ok(BlockStateProvider::Weighted(WeightedBlockStateProvider {
        entries,
    }))
}

/// Reads both `NormalNoise` layouts like a `worldgen/noise` entry, where an omitted `normalize`
/// means enabled.
fn noise_parameters(value: &Value) -> Decoded<DoublePerlinNoiseParametersCodec> {
    let noise = parse_noise_params_json(value)
        .filter(|noise| (-32..=32).contains(&noise.first_octave) && noise.amplitudes.len() <= 64)
        .ok_or_else(|| "invalid noise parameters".to_owned())?;
    Ok(DoublePerlinNoiseParametersCodec {
        first_octave: noise.first_octave,
        amplitudes: noise.amplitudes,
    })
}

fn noise_base(value: &Value) -> Decoded<NoiseBlockStateProviderBase> {
    Ok(NoiseBlockStateProviderBase {
        seed: value.get("seed").and_then(Value::as_i64).unwrap_or(0),
        noise: noise_parameters(field(value, "noise")?)?,
        scale: float_or(value, "scale", 1.0)?,
    })
}

fn noise_provider(value: &Value) -> Decoded<NoiseBlockStateProvider> {
    Ok(NoiseBlockStateProvider {
        base: noise_base(value)?,
        states: block_states(value, "states")?,
    })
}

fn dual_noise_provider(value: &Value) -> Decoded<BlockStateProvider> {
    let variety = field(value, "variety")?;
    let bound = |index: usize, key: &str| {
        // A bare number is a range of one.
        variety
            .as_u64()
            .map(|_| variety)
            .or_else(|| variety.get(index))
            .or_else(|| variety.get(key))
            .and_then(Value::as_u64)
            .filter(|n| (1..=64).contains(n))
            .map(|n| n as u32)
            .ok_or_else(|| "'variety' must be a range within 1..=64".to_owned())
    };
    Ok(BlockStateProvider::DualNoise(DualNoiseBlockStateProvider {
        base: noise_provider(value)?,
        variety: [bound(0, "min_inclusive")?, bound(1, "max_inclusive")?],
        slow_noise: noise_parameters(field(value, "slow_noise")?)?,
        slow_scale: double_or(value, "slow_scale", 1.0)?,
    }))
}

fn offset(value: &Value) -> Decoded<OffsetBlocksBlockPredicate> {
    Ok(OffsetBlocksBlockPredicate {
        offset: value.get("offset").map(|v| vec3(v, 16)).transpose()?,
    })
}

fn block_names(value: &Value) -> Decoded<MatchingBlocksWrapper> {
    Ok(MatchingBlocksWrapper::Multiple(
        block_list(value)?
            .into_iter()
            .map(|block| block.name.to_owned())
            .collect(),
    ))
}

fn matching_tag(tag: &str, value: &Value) -> Decoded<BlockPredicate> {
    Ok(BlockPredicate::MatchingBlockTag(
        MatchingBlockTagPredicate {
            offset: offset(value)?,
            tag: block_tag(tag)?,
        },
    ))
}

/// A field that holds a block set where Lodatium's struct wants a predicate.
pub(super) fn block_set_predicate(value: &Value) -> Decoded<BlockPredicate> {
    match value {
        Value::String(tag) if tag.starts_with('#') => matching_tag(tag, &Value::Null),
        Value::Object(_) => predicate(value),
        _ => Ok(BlockPredicate::MatchingBlocks(
            MatchingBlocksBlockPredicate {
                offset: OffsetBlocksBlockPredicate { offset: None },
                blocks: block_names(value)?,
            },
        )),
    }
}

/// How far predicates and rule tests may nest inside one definition.
const MAX_INLINE_DEPTH: u8 = 32;

pub(super) fn predicate(value: &Value) -> Decoded<BlockPredicate> {
    predicate_within(value, 0)
}

fn predicate_within(value: &Value, depth: u8) -> Decoded<BlockPredicate> {
    if !value.is_object() {
        return block_set_predicate(value);
    }
    if depth >= MAX_INLINE_DEPTH {
        return Err("block predicate nested too deeply".to_owned());
    }
    let nested = |value: &Value| predicate_within(value, depth + 1);
    let predicates = || {
        array(value, "predicates")?
            .iter()
            .map(nested)
            .collect::<Decoded<Vec<_>>>()
    };
    Ok(match kind(value) {
        "true" => BlockPredicate::AlwaysTrue,
        "matching_blocks" => BlockPredicate::MatchingBlocks(MatchingBlocksBlockPredicate {
            offset: offset(value)?,
            blocks: block_names(field(value, "blocks")?)?,
        }),
        "matching_block_tag" => matching_tag(string(value, "tag")?, value)?,
        "matching_fluids" => BlockPredicate::MatchingFluids(matching_fluids(value)?),
        "has_sturdy_face" => BlockPredicate::HasSturdyFace(HasSturdyFacePredicate {
            offset: offset(value)?,
            direction: direction(field(value, "direction")?)?,
        }),
        "solid" => BlockPredicate::Solid(SolidBlockPredicate {
            offset: offset(value)?,
        }),
        "replaceable" => BlockPredicate::Replaceable(ReplaceableBlockPredicate {
            offset: offset(value)?,
        }),
        "would_survive" => BlockPredicate::WouldSurvive(WouldSurviveBlockPredicate {
            offset: offset(value)?,
            state: state_codec(field(value, "state")?)?,
        }),
        "inside_world_bounds" => {
            BlockPredicate::InsideWorldBounds(InsideWorldBoundsBlockPredicate {
                offset: offset(value)?.offset.unwrap_or_default(),
            })
        }
        "matching_biomes" => BlockPredicate::MatchingBiomes(MatchingBiomesBlockPredicate {
            biomes: biome_ids(field(value, "biomes")?)?,
        }),
        "unobstructed" => BlockPredicate::Unobstructed(UnobstructedBlockPredicate {
            offset: offset(value)?.offset,
        }),
        "any_of" => BlockPredicate::AnyOf(AnyOfBlockPredicate {
            predicates: predicates()?,
        }),
        "all_of" => BlockPredicate::AllOf(AllOfBlockPredicate {
            predicates: predicates()?,
        }),
        "not" => BlockPredicate::Not(NotBlockPredicate {
            predicate: Box::new(nested(field(value, "predicate")?)?),
        }),
        "height_range" => BlockPredicate::HeightRange(HeightRangeBlockPredicate {
            min_inclusive: y_offset(field(value, "min_inclusive")?)?,
            max_inclusive: y_offset(field(value, "max_inclusive")?)?,
        }),
        "below_heightmap" => BlockPredicate::BelowHeightmap(BelowHeightmapBlockPredicate {
            heightmap: heightmap(field(value, "heightmap")?)?,
        }),
        "volume_match" => {
            let min = vec3(field(value, "min")?, 16)?;
            let max = vec3(field(value, "max")?, 16)?;
            if min.x > max.x || min.y > max.y || min.z > max.z {
                return Err("'min' cannot be larger than 'max'".to_owned());
            }
            BlockPredicate::VolumeMatch(VolumeMatchBlockPredicate {
                min,
                max,
                predicate: Box::new(nested(field(value, "match")?)?),
            })
        }
        other => return Err(format!("unknown block predicate '{other}'")),
    })
}

/// The biomes a `#tag`, an id or a list of ids names.
fn biome_ids(value: &Value) -> Decoded<Vec<u8>> {
    let names = value
        .as_array()
        .map_or_else(|| std::slice::from_ref(value), Vec::as_slice);
    let mut biomes = Vec::new();
    for name in names {
        let name = name
            .as_str()
            .ok_or_else(|| format!("expected a biome, got {name}"))?;
        if let Some(tag) = name.strip_prefix('#') {
            let ids = lodatium_data::tag_runtime::get_tag_ids_resolved(
                RegistryKey::WorldgenBiome,
                &normalize_id(tag),
            )
            .ok_or_else(|| format!("unknown biome tag '{name}'"))?;
            biomes.extend(ids.into_iter().filter_map(|id| u8::try_from(id).ok()));
        } else {
            let id = resolve_biome_id(name).ok_or_else(|| format!("unknown biome '{name}'"))?;
            biomes.push(id);
        }
    }
    Ok(biomes)
}

fn matching_fluids(value: &Value) -> Decoded<MatchingFluidsBlockPredicate> {
    let fluids = field(value, "fluids")?;
    let mut names = Vec::new();
    let entries = fluids
        .as_array()
        .map_or_else(|| std::slice::from_ref(fluids), Vec::as_slice);
    for entry in entries {
        let name = entry
            .as_str()
            .ok_or_else(|| "'fluids' must name fluids".to_owned())?;
        if let Some(tag) = name.strip_prefix('#') {
            names.extend(
                lodatium_data::tag_runtime::get_tag_values_resolved(RegistryKey::Fluid, tag)
                    .ok_or_else(|| format!("unknown fluid tag {name}"))?,
            );
        } else {
            names.push(name.to_owned());
        }
    }
    let source = match value.get("state").and_then(Value::as_object) {
        Some(state) if state.keys().all(|key| key == "source") => {
            match state.get("source").and_then(Value::as_str) {
                Some(text) => Some(
                    text.parse()
                        .map_err(|_| format!("invalid fluid source '{text}'"))?,
                ),
                None => None,
            }
        }
        Some(_) => return Err("only the fluid property 'source' is supported".to_owned()),
        None => None,
    };
    Ok(MatchingFluidsBlockPredicate {
        offset: offset(value)?,
        fluids: MatchingBlocksWrapper::Multiple(names),
        source,
    })
}

pub(super) fn rule_test(value: &Value) -> Decoded<RuleTest> {
    rule_test_within(value, 0)
}

fn rule_test_within(value: &Value, depth: u8) -> Decoded<RuleTest> {
    if depth >= MAX_INLINE_DEPTH {
        return Err("rule test nested too deeply".to_owned());
    }
    let nested = |value: &Value| rule_test_within(value, depth + 1);
    let rules = || {
        array(value, "rules")?
            .iter()
            .map(nested)
            .collect::<Decoded<Vec<_>>>()
    };
    let block_id = || Ok::<_, String>(super::value::block(string(value, "block")?)?.id);
    let state_id = || Ok::<_, String>(block_state(field(value, "block_state")?)?.id);
    let test = value
        .get("predicate_type")
        .and_then(Value::as_str)
        .map_or("always_true", strip);
    Ok(match test {
        "always_true" => RuleTest::AlwaysTrue,
        "block_match" => RuleTest::BlockMatch(BlockMatchRuleTest { block: block_id()? }),
        "blockstate_match" => RuleTest::BlockStateMatch(BlockStateMatchRuleTest {
            block_state: state_id()?,
        }),
        "tag_match" => RuleTest::TagMatch(TagMatchRuleTest {
            tag: block_tag(string(value, "tag")?)?,
        }),
        "random_block_match" => RuleTest::RandomBlockMatch(RandomBlockMatchRuleTest {
            block: block_id()?,
            probability: float(value, "probability")?,
        }),
        "random_blockstate_match" => {
            RuleTest::RandomBlockStateMatch(RandomBlockStateMatchRuleTest {
                block_state: state_id()?,
                probability: float(value, "probability")?,
            })
        }
        "any_of" => RuleTest::AnyOf(rules()?),
        "all_of" => RuleTest::AllOf(rules()?),
        "not" => RuleTest::Not(Box::new(nested(field(value, "rule")?)?)),
        "height_match" => RuleTest::HeightMatch {
            min_inclusive: super::value::int_or(
                value,
                "min_inclusive",
                i32::MIN,
                i32::MIN..=i32::MAX,
            )?,
            max_inclusive: super::value::int_or(
                value,
                "max_inclusive",
                i32::MAX,
                i32::MIN..=i32::MAX,
            )?,
        },
        other => return Err(format!("unknown rule test '{other}'")),
    })
}
