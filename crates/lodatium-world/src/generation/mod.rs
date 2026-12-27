#![allow(dead_code)]

pub(crate) mod biome;
pub mod blender;
pub mod block_predicate;
pub mod block_state_provider;
pub mod carver;
pub mod datapack_worldgen;
pub mod feature;
mod feature_order;
pub mod generator;
pub mod height_limit;
pub mod height_provider;
pub mod noise;
pub mod positions;
pub mod proto_chunk;
pub mod proto_chunk_test;
pub mod rule;
pub mod structure;
mod surface;

use generator::VanillaGenerator;
use lodatium_data::dimension::Dimension;
use lodatium_util::{
    random::xoroshiro128::{Xoroshiro, XoroshiroSplitter},
    world_seed::Seed,
};

#[must_use]
pub fn get_world_gen(
    seed: Seed,
    dimension: Dimension,
    is_flat: bool,
    flat_layers: Vec<generator::FlatLayer>,
    flat_biome: String,
) -> Box<generator::WorldGenerator> {
    get_world_gen_with_settings(seed, dimension, is_flat, flat_layers, flat_biome, None)
}

#[must_use]
pub fn get_world_gen_with_settings(
    seed: Seed,
    dimension: Dimension,
    is_flat: bool,
    flat_layers: Vec<generator::FlatLayer>,
    flat_biome: String,
    generator_settings: Option<&str>,
) -> Box<generator::WorldGenerator> {
    get_world_gen_with_all_settings(
        seed,
        dimension,
        is_flat,
        flat_layers,
        flat_biome,
        generator_settings,
        None,
        None,
    )
}

#[expect(clippy::too_many_arguments)]
#[must_use]
pub fn get_world_gen_with_all_settings(
    seed: Seed,
    dimension: Dimension,
    is_flat: bool,
    flat_layers: Vec<generator::FlatLayer>,
    flat_biome: String,
    generator_settings: Option<&str>,
    biome_source: Option<&crate::world_info::BiomeSource>,
    structure_overrides: Option<&[String]>,
) -> Box<generator::WorldGenerator> {
    let settings_enum =
        generator_settings.map(|s| crate::world_info::GeneratorSettings::Reference(s.to_owned()));
    get_world_gen_with_datapack_settings(
        seed,
        dimension,
        is_flat,
        flat_layers,
        flat_biome,
        settings_enum.as_ref(),
        biome_source,
        structure_overrides,
    )
}

#[expect(clippy::too_many_arguments)]
#[must_use]
pub fn get_world_gen_with_datapack_settings(
    seed: Seed,
    dimension: Dimension,
    is_flat: bool,
    flat_layers: Vec<generator::FlatLayer>,
    flat_biome: String,
    generator_settings: Option<&crate::world_info::GeneratorSettings>,
    biome_source: Option<&crate::world_info::BiomeSource>,
    structure_overrides: Option<&[String]>,
) -> Box<generator::WorldGenerator> {
    if is_flat {
        return Box::new(generator::WorldGenerator::Flat(Box::new(
            generator::flat::FlatGenerator::new(seed, dimension, flat_layers, flat_biome),
        )));
    }

    let settings_name = match generator_settings {
        Some(crate::world_info::GeneratorSettings::Reference(s)) => Some(s.as_str()),
        _ => None,
    };

    // Resolve optional datapack noise_settings (inline compound OR overridden/custom registry ID).
    let custom_noise_settings = match generator_settings {
        Some(crate::world_info::GeneratorSettings::Compound(val)) => {
            datapack_worldgen::parse_noise_settings_json(
                format!("inline:{}", dimension.minecraft_name),
                val,
            )
            .map(|settings| (settings, true))
        }
        Some(crate::world_info::GeneratorSettings::Reference(id))
            if datapack_worldgen::has_datapack_worldgen() =>
        {
            let snap = datapack_worldgen::datapack_worldgen();
            let is_vanilla_preset =
                lodatium_data::noise_settings::NoiseSettings::from_name(id).is_some();
            snap.get_noise_settings(id)
                .cloned()
                .map(|settings| (settings, !is_vanilla_preset))
        }
        None if datapack_worldgen::has_datapack_worldgen() => {
            let snap = datapack_worldgen::datapack_worldgen();
            let key = if dimension == Dimension::THE_NETHER {
                "minecraft:nether"
            } else if dimension == Dimension::THE_END {
                "minecraft:end"
            } else {
                "minecraft:overworld"
            };
            snap.get_noise_settings(key)
                .cloned()
                .map(|settings| (settings, false))
        }
        _ => None,
    };

    let climate_router = custom_noise_settings.as_ref().and_then(|(dp_settings, _)| {
        let router = dp_settings.noise_router.as_ref()?;
        let snap = datapack_worldgen::datapack_worldgen();
        datapack_worldgen::CompiledClimateRouter::compile(
            router,
            &snap,
            seed.0,
            dp_settings.legacy_random_source,
        )
        .map(std::sync::Arc::new)
    });

    let vanilla = std::sync::Arc::new(VanillaGenerator::new_with_datapack_climate(
        seed,
        dimension.clone(),
        settings_name,
        biome_source,
        structure_overrides,
        climate_router,
    ));

    if let Some((dp_settings, use_custom_noise)) = custom_noise_settings {
        let snap = datapack_worldgen::datapack_worldgen();
        let has_custom_surface = dp_settings.surface_rule.is_some();
        let has_custom_density = use_custom_noise
            && dp_settings
                .noise_router
                .as_ref()
                .and_then(|r| r.get("final_density"))
                .is_some();
        if has_custom_density || has_custom_surface {
            let dp_gen = std::sync::Arc::new(datapack_worldgen::DatapackNoiseGenerator::new(
                seed,
                dimension,
                dp_settings,
                vanilla.biome_supplier.clone(),
                snap,
            ));
            let phases = generator::GeneratorPhases {
                biomes: generator::PhaseMode::Vanilla,
                noise: if has_custom_density {
                    generator::PhaseMode::Custom
                } else {
                    generator::PhaseMode::Vanilla
                },
                surface: if has_custom_surface {
                    generator::PhaseMode::Custom
                } else {
                    generator::PhaseMode::Vanilla
                },
                carvers: generator::PhaseMode::Vanilla,
                features: generator::PhaseMode::Vanilla,
                vanilla_structures: true,
            };
            return Box::new(generator::WorldGenerator::Hybrid(Box::new(
                generator::HybridChunkGenerator::new(Some(vanilla), Some(dp_gen), phases),
            )));
        }
    }

    Box::new(generator::WorldGenerator::Noise(vanilla))
}

pub struct GlobalRandomConfig {
    pub seed: u64,
    pub legacy_random_source: bool,
    pub base_random_deriver: XoroshiroSplitter,
    aquifer_random_deriver: XoroshiroSplitter,
    pub ore_random_deriver: XoroshiroSplitter,
}

impl GlobalRandomConfig {
    #[must_use]
    pub fn new(seed: u64, legacy_random_source: bool) -> Self {
        let random_deriver = Xoroshiro::from_seed(seed).next_splitter();

        let aquifer_deriver = random_deriver
            .split_string("minecraft:aquifer")
            .next_splitter();
        let ore_deriver = random_deriver.split_string("minecraft:ore").next_splitter();
        Self {
            seed,
            legacy_random_source,
            base_random_deriver: random_deriver,
            aquifer_random_deriver: aquifer_deriver,
            ore_random_deriver: ore_deriver,
        }
    }

    #[must_use]
    pub const fn seed(&self) -> u64 {
        self.seed
    }
}

pub mod section_coords {
    #[inline]
    #[must_use]
    pub const fn block_to_section(coord: i32) -> i32 {
        coord >> 4
    }

    #[must_use]
    pub const fn get_offset_pos(chunk_coord: i32, offset: i32) -> i32 {
        section_to_block(chunk_coord) + offset
    }

    #[inline]
    #[must_use]
    pub const fn section_to_block(coord: i32) -> i32 {
        coord << 4
    }
}

pub mod biome_coords {
    #[inline]
    #[must_use]
    pub const fn from_block(coord: i32) -> i32 {
        coord >> 2
    }

    #[inline]
    #[must_use]
    pub const fn to_block(coord: i32) -> i32 {
        coord << 2
    }

    #[inline]
    #[must_use]
    pub const fn from_chunk(coord: i32) -> i32 {
        coord << 2
    }

    #[inline]
    #[must_use]
    pub const fn to_chunk(coord: i32) -> i32 {
        coord >> 2
    }
}

#[derive(PartialEq, Eq)]
pub enum Direction {
    North,
    NorthEast,
    East,
    SouthEast,
    South,
    SouthWest,
    West,
    NorthWest,
}
