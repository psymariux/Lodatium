use std::collections::BTreeSet;

use lodatium_data::biome::Biome;
use lodatium_data::carver::{CANYON, CAVE, CAVE_EXTRA_UNDERGROUND, CarverConfig, NETHER_CAVE};
use lodatium_util::biome::{TemperatureModifier, Weather};
use tracing::warn;

use crate::generation::datapack_worldgen::DatapackWorldgenSnapshot;
use crate::generation::surface::{BiomeTable, VANILLA_BIOMES};

use super::functions::strip_minecraft;
use super::leak;

/// The biomes terrain is made with: vanilla's, with the ones datapacks add or replace.
#[must_use]
pub fn biome_table(snapshot: &DatapackWorldgenSnapshot) -> &'static BiomeTable {
    if snapshot.biomes.is_empty() {
        return &VANILLA_BIOMES;
    }
    let mut table = VANILLA_BIOMES;
    let mut unknown_carvers = BTreeSet::new();
    for (&id, biome) in &snapshot.biomes {
        let vanilla = VANILLA_BIOMES[usize::from(id)];
        let carvers: Vec<&'static CarverConfig> = biome
            .carvers
            .iter()
            .filter_map(|name| match strip_minecraft(name) {
                "cave" => Some(&CAVE),
                "cave_extra_underground" => Some(&CAVE_EXTRA_UNDERGROUND),
                "canyon" => Some(&CANYON),
                "nether_cave" => Some(&NETHER_CAVE),
                _ => {
                    unknown_carvers.insert(name.as_str());
                    None
                }
            })
            .collect();
        table[usize::from(id)] = leak(Biome {
            id,
            registry_id: strip_minecraft(&biome.registry_id).to_owned().leak(),
            be_network_id: vanilla.be_network_id,
            boolean_attributes: vanilla.boolean_attributes,
            weather: Weather::new(
                biome.has_precipitation,
                biome.temperature,
                if biome.frozen_temperature {
                    TemperatureModifier::Frozen
                } else {
                    TemperatureModifier::None
                },
                biome.downfall,
            ),
            carvers: carvers.leak(),
            features: &[],
            // Terrain never reads the spawn settings.
            ..Biome::THE_VOID
        });
    }
    if !unknown_carvers.is_empty() {
        let names: Vec<&str> = unknown_carvers.into_iter().collect();
        warn!("Skipping datapack carvers: {}", names.join(", "));
    }
    leak(table)
}
