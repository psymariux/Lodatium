use lodatium_data::chunk::Biome;
use lodatium_util::math::position::BlockPos;
use rustc_hash::FxHashSet;

use crate::generation::biome_coords;
use crate::generation::datapack_worldgen::biome_by_id;
use crate::generation::noise::router::multi_noise_sampler::MultiNoiseSampler;

use super::{VanillaGenerator, WorldGenerator};

/// Finds the closest position whose sampled biome id is contained in
/// `targets`, mirroring vanilla's `BiomeSource.findClosestBiome3d`.
///
/// The search spirals outwards from `origin` ring by ring in steps of
/// `horizontal_step` blocks up to `horizontal_radius`, probing each column at
/// y levels spreading out from the origin y in steps of `vertical_step`
/// (staying within the dimension's build height). The first match wins, which
/// approximates the nearest one just like vanilla.
///
/// Returns the block position of the sample point plus the concrete biome
/// found there.
/// Finds the closest position whose sampled raw biome ID (`u8`, vanilla or custom datapack
/// biome) is contained in `targets`.
#[must_use]
#[expect(clippy::implicit_hasher)]
pub fn find_closest_biome_id_3d(
    world_gen: &WorldGenerator,
    origin: BlockPos,
    targets: &FxHashSet<u8>,
    horizontal_radius: i32,
    horizontal_step: i32,
    vertical_step: i32,
) -> Option<(BlockPos, u8)> {
    match world_gen {
        WorldGenerator::Flat(flat) => {
            let id =
                crate::biome::datapack::resolve_biome_id(&flat.biome).unwrap_or(Biome::PLAINS.id);
            targets.contains(&id).then_some((origin, id))
        }
        WorldGenerator::Noise(generator) => find_id_in_noise_world(
            generator,
            origin,
            targets,
            horizontal_radius,
            horizontal_step,
            vertical_step,
        ),
        WorldGenerator::Hybrid(hybrid) if hybrid.uses_vanilla_biomes_only() => {
            hybrid.vanilla.as_deref().and_then(|generator| {
                find_id_in_noise_world(
                    generator,
                    origin,
                    targets,
                    horizontal_radius,
                    horizontal_step,
                    vertical_step,
                )
            })
        }
        WorldGenerator::Custom(_) | WorldGenerator::Hybrid(_) => None,
    }
}

#[must_use]
#[expect(clippy::implicit_hasher)]
pub fn find_closest_biome_3d(
    world_gen: &WorldGenerator,
    origin: BlockPos,
    targets: &FxHashSet<u8>,
    horizontal_radius: i32,
    horizontal_step: i32,
    vertical_step: i32,
) -> Option<(BlockPos, &'static Biome)> {
    let (pos, id) = find_closest_biome_id_3d(
        world_gen,
        origin,
        targets,
        horizontal_radius,
        horizontal_step,
        vertical_step,
    )?;
    Some((pos, biome_by_id(id).unwrap_or(&Biome::PLAINS)))
}

fn find_id_in_noise_world(
    generator: &VanillaGenerator,
    origin: BlockPos,
    targets: &FxHashSet<u8>,
    horizontal_radius: i32,
    horizontal_step: i32,
    vertical_step: i32,
) -> Option<(BlockPos, u8)> {
    if !targets
        .iter()
        .any(|id| generator.possible_biomes.contains(&u16::from(*id)))
    {
        return None;
    }

    let supplier = &generator.biome_supplier;

    let mut sampler = MultiNoiseSampler::generate(&generator.base_router.multi_noise);

    let min_y = i32::from(generator.settings.shape.min_y) + 1;
    let max_y =
        i32::from(generator.settings.shape.min_y) + i32::from(generator.settings.shape.height);
    let ys = out_from_origin(origin.0.y, min_y, max_y, vertical_step);

    let check_column = |x: i32, z: i32, sampler: &mut MultiNoiseSampler| {
        let biome_x = biome_coords::from_block(x);
        let biome_z = biome_coords::from_block(z);
        for &y in &ys {
            let biome_id =
                supplier.biome_id(biome_x, biome_coords::from_block(y), biome_z, sampler);
            if targets.contains(&biome_id) {
                return Some((BlockPos::new(x, y, z), biome_id));
            }
        }
        None
    };

    let rings = horizontal_radius / horizontal_step;
    for radius in 0..=rings {
        if radius == 0 {
            if let Some(found) = check_column(origin.0.x, origin.0.z, &mut sampler) {
                return Some(found);
            }
            continue;
        }

        for dx in -radius..=radius {
            for dz in [-radius, radius] {
                let x = origin.0.x + dx * horizontal_step;
                let z = origin.0.z + dz * horizontal_step;
                if let Some(found) = check_column(x, z, &mut sampler) {
                    return Some(found);
                }
            }
        }
        for dz in (1 - radius)..radius {
            for dx in [-radius, radius] {
                let x = origin.0.x + dx * horizontal_step;
                let z = origin.0.z + dz * horizontal_step;
                if let Some(found) = check_column(x, z, &mut sampler) {
                    return Some(found);
                }
            }
        }
    }

    None
}

/// Y levels to probe, ordered outwards from `origin` (upwards first) and
/// clamped to `[min, max]`, mirroring vanilla's `Mth.outFromOrigin`.
fn out_from_origin(origin: i32, min: i32, max: i32, step: i32) -> Vec<i32> {
    let start = origin.clamp(min, max);
    let mut ys = vec![start];
    let mut distance = step;
    loop {
        let up = start + distance;
        let down = start - distance;
        if up > max && down < min {
            break;
        }
        if up <= max {
            ys.push(up);
        }
        if down >= min {
            ys.push(down);
        }
        distance += step;
    }
    ys
}

#[cfg(test)]
mod test {
    use lodatium_data::chunk::Biome;
    use lodatium_data::dimension::Dimension;
    use lodatium_util::math::position::BlockPos;
    use lodatium_util::world_seed::Seed;
    use rustc_hash::FxHashSet;

    use super::super::flat::FlatGenerator;
    use super::super::{GeneratorInit, VanillaGenerator, WorldGenerator};
    use super::{find_closest_biome_3d, out_from_origin};

    fn targets(biomes: &[&Biome]) -> FxHashSet<u8> {
        biomes.iter().map(|biome| biome.id).collect()
    }

    #[test]
    fn y_levels_spread_outwards() {
        assert_eq!(
            out_from_origin(64, -63, 320, 64),
            vec![64, 128, 0, 192, 256, 320]
        );
        // Origin outside the bounds gets clamped first.
        assert_eq!(out_from_origin(-500, -63, 320, 200), vec![-63, 137]);
    }

    #[test]
    fn finds_known_biome() {
        // Seed 13579 has a desert around block (-96, 4, 32); see
        // `biome::test::biome_desert`.
        let world_gen = WorldGenerator::Noise(std::sync::Arc::new(VanillaGenerator::new(
            Seed(13579),
            Dimension::OVERWORLD,
        )));

        let (pos, biome) = find_closest_biome_3d(
            &world_gen,
            BlockPos::new(-96, 4, 32),
            &targets(&[&Biome::DESERT]),
            6400,
            32,
            64,
        )
        .expect("a desert should be within range");
        assert_eq!(biome.id, Biome::DESERT.id);
        assert_eq!(pos, BlockPos::new(-96, 4, 32));
    }

    #[test]
    fn searches_the_configured_biome_source() {
        let source = crate::world_info::BiomeSource::Fixed {
            biome: "minecraft:the_void".to_string(),
            biome_type: "minecraft:fixed".to_string(),
        };
        let world_gen = WorldGenerator::Noise(std::sync::Arc::new(
            VanillaGenerator::new_with_all_settings(
                Seed(13579),
                Dimension::OVERWORLD,
                None,
                Some(&source),
                None,
            ),
        ));
        let search = |biome: &Biome| {
            find_closest_biome_3d(
                &world_gen,
                BlockPos::new(-96, 4, 32),
                &targets(&[biome]),
                64,
                32,
                64,
            )
        };

        assert!(search(&Biome::DESERT).is_none());
        assert_eq!(
            search(&Biome::THE_VOID).map(|(_, biome)| biome.id),
            Some(Biome::THE_VOID.id)
        );
    }

    #[test]
    fn short_circuits_impossible_dimension_biomes() {
        let world_gen = WorldGenerator::Noise(std::sync::Arc::new(VanillaGenerator::new(
            Seed(13579),
            Dimension::OVERWORLD,
        )));

        // A nether biome can never generate in the overworld; this must
        // return without scanning the whole search radius.
        assert!(
            find_closest_biome_3d(
                &world_gen,
                BlockPos::new(0, 64, 0),
                &targets(&[&Biome::CRIMSON_FOREST]),
                6400,
                32,
                64,
            )
            .is_none()
        );
    }

    #[test]
    fn flat_world_has_a_single_fixed_biome() {
        let world_gen = WorldGenerator::Flat(Box::new(FlatGenerator::new(
            Seed(0),
            Dimension::OVERWORLD,
            Vec::new(),
            "minecraft:plains".to_string(),
        )));

        let origin = BlockPos::new(17, 64, -3);
        let (pos, biome) = find_closest_biome_3d(
            &world_gen,
            origin,
            &targets(&[&Biome::PLAINS]),
            6400,
            32,
            64,
        )
        .expect("the flat biome is everywhere");
        assert_eq!(biome.id, Biome::PLAINS.id);
        assert_eq!(pos, origin);

        assert!(
            find_closest_biome_3d(
                &world_gen,
                origin,
                &targets(&[&Biome::DESERT]),
                6400,
                32,
                64
            )
            .is_none()
        );
    }
}
