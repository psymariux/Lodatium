use lodatium_data::biome::{Biome, SpawnCosts, SpawnGroups, Spawner};
use lodatium_data::entity::{EntityType, MobCategory};
use lodatium_data::environment_attribute::EnvironmentAttribute;
use lodatium_data::placed_feature::PlacedFeature;
use lodatium_util::biome::{TemperatureModifier, Weather};
use rustc_hash::FxHashMap;
use serde_json::{Map, Value};
use tracing::warn;

use crate::generation::datapack_worldgen::{DatapackBiomeDef, DatapackWorldgenSnapshot};
use crate::generation::surface::{BiomeTable, VANILLA_BIOMES};

use super::functions::{field, integer_in, number, number_in, strip_minecraft, text};
use super::providers::int_provider;
use super::{CompileError, Result, leak};

/// Java `EnvironmentAttributes.CREATURE_WORLD_GEN_SPAWN_PROBABILITY`.
const DEFAULT_CREATURE_SPAWN_PROBABILITY: f32 = 0.1;
/// Java `AttributeRange.UNIT_FLOAT_EPSILON`: at 1 the spawner would never stop.
const MAX_CREATURE_SPAWN_PROBABILITY: f32 = 0.999_999_9;
const PIG: &str = "pig";

/// Vanilla's biomes with the ones datapacks add or replace.
#[derive(Debug)]
pub struct PackBiomes {
    table: BiomeTable,
    /// By biome and entity type. The generated map of a [`Biome`] cannot be filled at runtime.
    spawn_costs: FxHashMap<(u8, &'static str), SpawnCosts>,
}

impl PackBiomes {
    fn new(snapshot: &DatapackWorldgenSnapshot) -> Self {
        let mut table = VANILLA_BIOMES;
        let mut spawn_costs = FxHashMap::default();
        for (&id, definition) in &snapshot.biomes {
            let empty = Map::new();
            let attributes = Attributes {
                biome: &definition.registry_id,
                values: snapshot
                    .biome_attributes
                    .get(&id)
                    .and_then(Value::as_object)
                    .unwrap_or(&empty),
            };
            table[usize::from(id)] = leak(biome(id, definition, &attributes));
            for (entity, costs) in attributes.spawn_costs() {
                spawn_costs.insert((id, entity), costs);
            }
        }
        Self { table, spawn_costs }
    }
}

fn pack_biomes(snapshot: &DatapackWorldgenSnapshot) -> &'static PackBiomes {
    snapshot
        .pack_biomes
        .get_or_init(|| leak(PackBiomes::new(snapshot)))
}

/// The biomes terrain is made with: vanilla's, with the ones datapacks add or replace.
#[must_use]
pub fn biome_table(snapshot: &DatapackWorldgenSnapshot) -> &'static BiomeTable {
    if snapshot.biomes.is_empty() {
        return &VANILLA_BIOMES;
    }
    &pack_biomes(snapshot).table
}

/// What spawning `entity` costs in a biome a datapack defines.
#[must_use]
pub fn pack_spawn_costs(
    snapshot: &DatapackWorldgenSnapshot,
    biome: u8,
    entity: &'static str,
) -> Option<&'static SpawnCosts> {
    pack_biomes(snapshot).spawn_costs.get(&(biome, entity))
}

fn biome(id: u8, definition: &DatapackBiomeDef, attributes: &Attributes<'_>) -> Biome {
    let features: Vec<&'static [PlacedFeature]> = definition
        .features
        .iter()
        .map(|step| {
            let built_in: Vec<PlacedFeature> = step
                .iter()
                .filter_map(|name| PlacedFeature::from_name(name))
                .collect();
            &*built_in.leak()
        })
        .collect();
    Biome {
        id,
        registry_id: strip_minecraft(&definition.registry_id).to_owned().leak(),
        be_network_id: VANILLA_BIOMES[usize::from(id)].be_network_id,
        boolean_attributes: attributes.booleans().leak(),
        weather: Weather::new(
            definition.has_precipitation,
            definition.temperature,
            if definition.frozen_temperature {
                TemperatureModifier::Frozen
            } else {
                TemperatureModifier::None
            },
            definition.downfall,
        ),
        features: features.leak(),
        creature_spawn_probability: attributes.creature_spawn_probability(),
        spawners: attributes.spawners(),
        // Generators keep the carvers of pack biomes, and `spawn_costs` is beside the table.
        ..Biome::THE_VOID
    }
}

/// The environment attributes of a datapack biome.
struct Attributes<'a> {
    biome: &'a str,
    values: &'a Map<String, Value>,
}

impl<'a> Attributes<'a> {
    /// An attribute that replaces the dimension's: `overlay` does too for spawns, which no
    /// dimension sets.
    fn get(&self, name: &str) -> Option<&'a Value> {
        let value = self
            .values
            .get(name)
            .or_else(|| self.values.get(strip_minecraft(name)))?;
        let Some(argument) = value.get("argument") else {
            return Some(value);
        };
        let modifier = value.get("modifier").and_then(Value::as_str);
        if !matches!(modifier, None | Some("override" | "overlay")) {
            self.warn(name, &format!("unsupported modifier {modifier:?}"));
            return None;
        }
        Some(argument)
    }

    fn warn(&self, name: &str, problem: &dyn std::fmt::Display) {
        warn!(
            "Ignoring part of {name} in biome `{}`: {problem}",
            self.biome
        );
    }

    fn booleans(&self) -> Vec<(EnvironmentAttribute, bool)> {
        self.values
            .keys()
            .filter_map(|name| {
                let attribute = EnvironmentAttribute::from_name(name)?;
                let value = self.values[name]
                    .get("argument")
                    .unwrap_or(&self.values[name]);
                Some((attribute, value.as_bool()?))
            })
            .collect()
    }

    fn creature_spawn_probability(&self) -> f32 {
        const NAME: &str = "minecraft:gameplay/creature_world_gen_spawn_probability";
        self.get(NAME)
            .map(|value| number_in(value, NAME, 0.0..=MAX_CREATURE_SPAWN_PROBABILITY))
            .transpose()
            .unwrap_or_else(|error| {
                self.warn(NAME, &error);
                None
            })
            .unwrap_or(DEFAULT_CREATURE_SPAWN_PROBABILITY)
    }

    const SPAWNS: &'static str = "minecraft:gameplay/natural_mob_spawns";

    fn spawns(&self, part: &str) -> Option<&'a Value> {
        self.get(Self::SPAWNS)?.get(part)
    }

    /// Entries that cannot be read are left out, like Java's `promotePartial`.
    fn spawners(&self) -> SpawnGroups {
        let categories = self.spawns("spawns_by_category");
        let of = |category: &str| -> &'static [Spawner] {
            let entries = categories
                .and_then(|categories| categories.get(category))
                .and_then(Value::as_array);
            let spawners: Vec<Spawner> = entries
                .into_iter()
                .flatten()
                .filter_map(|entry| {
                    spawner(entry)
                        .inspect_err(|error| self.warn(Self::SPAWNS, error))
                        .ok()
                })
                .collect();
            spawners.leak()
        };
        SpawnGroups {
            monster: of("monster"),
            ambient: of("ambient"),
            axolotls: of("axolotls"),
            creature: of("creature"),
            misc: of("misc"),
            underground_water_creature: of("underground_water_creature"),
            water_ambient: of("water_ambient"),
            water_creature: of("water_creature"),
        }
    }

    fn spawn_costs(&self) -> Vec<(&'static str, SpawnCosts)> {
        self.spawns("spawn_costs")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(name, costs)| {
                spawn_cost(name, costs)
                    .inspect_err(|error| self.warn(Self::SPAWNS, error))
                    .ok()
            })
            .collect()
    }
}

fn entity_type(name: &str) -> Result<&'static EntityType> {
    EntityType::from_name(strip_minecraft(name))
        .ok_or_else(|| CompileError::new(format!("unknown entity type `{name}`")))
}

/// Java `MobSpawnSettings.SpawnerData`.
fn spawner(json: &Value) -> Result<Spawner> {
    let object = json
        .as_object()
        .ok_or_else(|| CompileError::new(format!("invalid spawner {json}")))?;
    let entity = entity_type(text(object, &["type"])?)?;
    let count = int_provider(field(object, &["count"])?, "count")?;
    Ok(Spawner {
        r#type: if entity.category == &MobCategory::MISC {
            PIG
        } else {
            entity.resource_name
        },
        min_count: count.get_min(),
        max_count: count.get_max(),
        weight: integer_in(field(object, &["weight"])?, "weight", 0..=i32::MAX)?,
    })
}

fn spawn_cost(name: &str, json: &Value) -> Result<(&'static str, SpawnCosts)> {
    let object = json
        .as_object()
        .ok_or_else(|| CompileError::new(format!("invalid spawn cost {json}")))?;
    let cost = |name: &str| number(field(object, &[name])?, name);
    Ok((
        entity_type(name)?.resource_name,
        SpawnCosts {
            energy_budget: cost("energy_budget")?,
            charge: cost("charge")?,
        },
    ))
}
