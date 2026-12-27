//! Datapack carvers, following the codecs in Java `CaveWorldCarver` and `CanyonWorldCarver`.

use std::sync::Arc;

use lodatium_data::carver::{
    CANYON, CAVE, CAVE_EXTRA_UNDERGROUND, CanyonCarverConfig, CanyonShapeConfig,
    CarverAdditionalConfig, CarverConfig, CaveCarverConfig, HeightProvider, NETHER_CAVE,
    TrapezoidHeightProvider, UniformHeightProvider, VeryBiasedToBottomHeightProvider,
};
use lodatium_util::math::float_provider::FloatProvider;
use lodatium_util::random::{RandomGenerator, RandomImpl};
use lodatium_util::y_offset::{Absolute, YOffset};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Map, Value};
use tracing::warn;

use crate::generation::carver::cave::get_height;
use crate::generation::datapack_worldgen::{DatapackWorldgenSnapshot, normalize_id};
use crate::generation::surface::VANILLA_BIOMES;

use super::functions::{
    VerticalAnchors, boolean, field, integer_in, number, number_in, strip_minecraft, text,
};
use super::providers::{float_provider, int_provider, total_weight};
use super::{CompileError, Result};

const VANILLA_CARVERS: [(&str, &CarverConfig); 4] = [
    ("cave", &CAVE),
    ("cave_extra_underground", &CAVE_EXTRA_UNDERGROUND),
    ("canyon", &CANYON),
    ("nether_cave", &NETHER_CAVE),
];
/// Beyond any world's height, where a larger `inner` changes nothing.
const MAX_INNER: i32 = 1 << 16;

/// Java `HeightProvider`, for a world whose anchors are known.
#[derive(Clone, Debug)]
pub enum CarverStart {
    BuiltIn(HeightProvider),
    Constant(i32),
    BiasedToBottom {
        min: i32,
        max: i32,
        inner: i32,
    },
    WeightedList {
        entries: Vec<(i32, Self)>,
        total: i32,
    },
}

impl CarverStart {
    fn read(json: &Value, anchors: VerticalAnchors) -> Result<Self> {
        let Some(object) = json
            .as_object()
            .filter(|object| object.contains_key("type"))
        else {
            return Ok(Self::Constant(anchors.resolve(json)?));
        };
        let bound = |name: &str| anchors.resolve(field(object, &[name])?);
        let offset = |name: &str| {
            let y = bound(name)?;
            let absolute = i16::try_from(y)
                .map_err(|_| CompileError::new(format!("`{name}` is out of range: {y}")))?;
            Ok(YOffset::Absolute(Absolute { absolute }))
        };
        let inner = || {
            let inner = object
                .get("inner")
                .map_or(Ok(1), |inner| integer_in(inner, "inner", 1..=i32::MAX))?;
            Ok(inner.min(MAX_INNER))
        };
        Ok(match strip_minecraft(text(object, &["type"])?) {
            "constant" => Self::Constant(bound("value")?),
            "uniform" => Self::BuiltIn(HeightProvider::Uniform(UniformHeightProvider {
                min_inclusive: offset("min_inclusive")?,
                max_inclusive: offset("max_inclusive")?,
            })),
            "trapezoid" => Self::BuiltIn(HeightProvider::Trapezoid(TrapezoidHeightProvider {
                min_inclusive: offset("min_inclusive")?,
                max_inclusive: offset("max_inclusive")?,
                plateau: object
                    .get("plateau")
                    .map(|plateau| integer_in(plateau, "plateau", 0..=i32::MAX))
                    .transpose()?,
            })),
            "very_biased_to_bottom" => Self::BuiltIn(HeightProvider::VeryBiasedToBottom(
                VeryBiasedToBottomHeightProvider {
                    min_inclusive: offset("min_inclusive")?,
                    max_inclusive: offset("max_inclusive")?,
                    inner: std::num::NonZero::new(inner()?.unsigned_abs()),
                },
            )),
            "biased_to_bottom" => Self::BiasedToBottom {
                min: bound("min_inclusive")?,
                max: bound("max_inclusive")?,
                inner: inner()?,
            },
            "weighted_list" => {
                let distribution = field(object, &["distribution"])?;
                let total = total_weight(distribution)?;
                let entries = distribution
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_object)
                    .map(|entry| {
                        let weight = integer_in(field(entry, &["weight"])?, "weight", 0..=total)?;
                        Ok((weight, Self::read(field(entry, &["data"])?, anchors)?))
                    })
                    .collect::<Result<_>>()?;
                Self::WeightedList { entries, total }
            }
            other => {
                return Err(CompileError::new(format!(
                    "unknown height provider `{other}`"
                )));
            }
        })
    }

    pub fn sample(&self, random: &mut RandomGenerator, min_y: i8, height: u16) -> i32 {
        match self {
            Self::BuiltIn(provider) => get_height(provider, random, min_y, height),
            Self::Constant(y) => *y,
            Self::BiasedToBottom { min, max, inner } => {
                let range = max - min - inner + 1;
                if range <= 0 {
                    return *min;
                }
                let limit = random.next_bounded_i32(range);
                random.next_bounded_i32(limit + inner) + min
            }
            Self::WeightedList { entries, total } => {
                let mut selection = random.next_bounded_i32(*total);
                let chosen = entries.iter().find(|(weight, _)| {
                    selection -= weight;
                    selection < 0
                });
                chosen.map_or(0, |(_, start)| start.sample(random, min_y, height))
            }
        }
    }
}

#[derive(Debug)]
pub struct PackCarver {
    pub probability: f32,
    pub start: CarverStart,
    pub config: CarverAdditionalConfig,
}

impl PackCarver {
    fn read(json: &Value, anchors: VerticalAnchors) -> Result<Self> {
        let object = json
            .as_object()
            .ok_or_else(|| CompileError::new("not an object"))?;
        let config = match strip_minecraft(text(object, &["type"])?) {
            "cave" => CarverAdditionalConfig::Cave(cave(object)?),
            "canyon" => CarverAdditionalConfig::Canyon(canyon(object)?),
            other => return Err(CompileError::new(format!("unknown carver type `{other}`"))),
        };
        Ok(Self {
            probability: number_in(field(object, &["probability"])?, "probability", 0.0..=1.0)?,
            start: CarverStart::read(field(object, &["y"])?, anchors)?,
            config,
        })
    }
}

impl From<&CarverConfig> for PackCarver {
    fn from(config: &CarverConfig) -> Self {
        Self {
            probability: config.probability,
            start: CarverStart::BuiltIn(config.y.clone()),
            config: config.additional.clone(),
        }
    }
}

fn float(object: &Map<String, Value>, name: &str) -> Result<FloatProvider> {
    float_provider(field(object, &[name])?, name)
}

fn cave(object: &Map<String, Value>) -> Result<CaveCarverConfig> {
    let config = CaveCarverConfig {
        count: int_provider(field(object, &["count"])?, "count")?,
        horizontal_radius_multiplier: float(object, "horizontal_radius_multiplier")?,
        vertical_radius_multiplier: float(object, "vertical_radius_multiplier")?,
        floor_level: float(object, "floor_level")?,
        room_vertical_radius_multiplier: float(object, "room_vertical_radius_multiplier")?,
        start_vertical_radius_multiplier: object
            .get("start_vertical_radius_multiplier")
            .map_or(Ok(FloatProvider::Constant(1.0)), |json| {
                float_provider(json, "start_vertical_radius_multiplier")
            })?,
        thickness: float(object, "thickness")?,
        weird_thickness_bias: object.contains_key("weird_thickness_bias")
            && boolean(object, "weird_thickness_bias")?,
    };
    if config.count.get_min() < 0 || config.thickness.get_min() < 0.0 {
        return Err(CompileError::new("`count` or `thickness` is negative"));
    }
    if config.floor_level.get_min() < -1.0 || config.floor_level.get_max() > 1.0 {
        return Err(CompileError::new("`floor_level` is out of range"));
    }
    Ok(config)
}

fn canyon(object: &Map<String, Value>) -> Result<CanyonCarverConfig> {
    let shape = field(object, &["shape"])?
        .as_object()
        .ok_or_else(|| CompileError::new("`shape` is not an object"))?;
    let factor = |name: &str| Ok(number(field(shape, &[name])?, name)? as f32);
    Ok(CanyonCarverConfig {
        vertical_rotation: float(object, "vertical_rotation")?,
        shape: CanyonShapeConfig {
            distance_factor: float(shape, "distance_factor")?,
            thickness: float(shape, "thickness")?,
            width_smoothness: integer_in(
                field(shape, &["width_smoothness"])?,
                "width_smoothness",
                1..=i32::MAX,
            )?,
            horizontal_radius_factor: float(shape, "horizontal_radius_factor")?,
            vertical_radius_default_factor: factor("vertical_radius_default_factor")?,
            vertical_radius_center_factor: factor("vertical_radius_center_factor")?,
            y_scale: float(shape, "y_scale")?,
        },
    })
}

/// A biome's carvers. One that cannot be used keeps its place, which seeds the ones after it.
type CarverList = Arc<[Option<Arc<PackCarver>>]>;

/// The carvers of each biome of a generator, when a datapack has a say in them.
#[derive(Debug)]
pub struct PackCarvers {
    lists: FxHashMap<u8, CarverList>,
    /// The carvers every biome has, when they all have the same.
    uniform: Option<CarverList>,
}

impl PackCarvers {
    #[must_use]
    pub fn new(
        snapshot: &DatapackWorldgenSnapshot,
        possible_biomes: &FxHashSet<u16>,
        anchors: VerticalAnchors,
    ) -> Option<Self> {
        if snapshot.biomes.is_empty() && snapshot.carvers.is_empty() {
            return None;
        }
        let mut biomes: Vec<u8> = possible_biomes.iter().map(|&id| id as u8).collect();
        biomes.sort_unstable();

        let mut carvers = FxHashMap::default();
        let mut by_names: FxHashMap<Vec<String>, CarverList> = FxHashMap::default();
        let mut lists = FxHashMap::default();
        for id in biomes {
            let names = snapshot
                .biomes
                .get(&id)
                .map_or_else(|| vanilla_carvers(id), |biome| expand_tags(&biome.carvers));
            let list = by_names.entry(names).or_insert_with_key(|names| {
                names
                    .iter()
                    .map(|name| {
                        carvers
                            .entry(name.clone())
                            .or_insert_with(|| load(snapshot, name, anchors))
                            .clone()
                    })
                    .collect()
            });
            lists.insert(id, list.clone());
        }
        let uniform = (by_names.len() == 1)
            .then(|| by_names.into_values().next())
            .flatten();
        Some(Self { lists, uniform })
    }

    #[must_use]
    pub const fn is_uniform(&self) -> bool {
        self.uniform.is_some()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lists
            .values()
            .all(|list| list.iter().all(Option::is_none))
    }

    /// The carvers of `biome` with their place in its list. Uniform carvers need no biome.
    pub fn of_biome(&self, biome: Option<u8>) -> impl Iterator<Item = (usize, &PackCarver)> {
        self.uniform
            .as_ref()
            .or_else(|| self.lists.get(&biome?))
            .into_iter()
            .flat_map(|list| list.iter().enumerate())
            .filter_map(|(index, carver)| Some((index, carver.as_deref()?)))
    }
}

fn vanilla_carvers(biome: u8) -> Vec<String> {
    let same = |a: &CarverConfig, b: &CarverConfig| {
        std::ptr::eq(a, b) || format!("{a:?}") == format!("{b:?}")
    };
    VANILLA_BIOMES[usize::from(biome)]
        .carvers
        .iter()
        .filter_map(|config| {
            VANILLA_CARVERS
                .iter()
                .find(|(_, other)| same(config, other))
        })
        .map(|(name, _)| normalize_id(name))
        .collect()
}

fn expand_tags(names: &[String]) -> Vec<String> {
    let members = |name: &String| {
        let Some(tag) = name.strip_prefix('#') else {
            return vec![name.clone()];
        };
        lodatium_data::tag_runtime::current_snapshot()
            .and_then(|tags| tags.get_tag_values_by_category("worldgen/carver", tag))
            .unwrap_or_default()
            .iter()
            .map(|name| normalize_id(name))
            .collect()
    };
    names.iter().flat_map(members).collect()
}

fn load(
    snapshot: &DatapackWorldgenSnapshot,
    name: &str,
    anchors: VerticalAnchors,
) -> Option<Arc<PackCarver>> {
    let carver = match snapshot.carvers.get(name) {
        Some(json) => PackCarver::read(json, anchors),
        None if name.starts_with('{') => serde_json::from_str(name)
            .map_err(|error| CompileError::new(error.to_string()))
            .and_then(|json| PackCarver::read(&json, anchors)),
        None => VANILLA_CARVERS
            .iter()
            .find(|(vanilla, _)| *vanilla == strip_minecraft(name))
            .map(|(_, config)| PackCarver::from(*config))
            .ok_or_else(|| CompileError::new("not found")),
    };
    match carver {
        Ok(carver) => Some(Arc::new(carver)),
        Err(error) => {
            warn!("Skipping carver: {}", error.within("carver", name));
            None
        }
    }
}
