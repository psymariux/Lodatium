//! What a datapack generator evaluates beyond the generated routers: its own surface level, ore
//! veins and spawn target.

use lodatium_data::BlockState;
use lodatium_data::biome::Parameter;
use lodatium_data::material_rule::OreVeinMaterialRule;
use lodatium_util::math::position::BlockPos;
use lodatium_util::math::vector3::Vector3;
use lodatium_util::random::{RandomDeriver, RandomDeriverImpl, RandomImpl};
use rustc_hash::FxHashMap;

use crate::biome::position_finder::{Climate, SpawnFinder};
use crate::generation::biome_coords;
use crate::generation::noise::router::chunk_noise_router::ChunkFunctionSet;
use crate::generation::noise::router::density_volume::{DensityBuffer, DensityVolume};
use crate::generation::noise::router::proto_noise_router::ProtoFunctionSet;

use super::material::vein_slot;

/// Climates a spawn point should match, by position in [`DatapackTerrain::spawn_outputs`].
pub struct SpawnPoint {
    pub parameters: Vec<(usize, Parameter)>,
    /// Fitness every position loses, from the depth and offset of pre-26.4 points.
    pub bias: i64,
}

pub struct DatapackTerrain {
    pub(super) functions: ProtoFunctionSet,
    /// Per output, whether it ignores Y.
    pub(super) flat: Box<[bool]>,
    pub(super) surface_level: usize,
    /// Outputs of the density, richness and filler gap of every ore vein slot.
    pub(super) veins: Box<[[usize; 3]]>,
    pub(super) spawn_outputs: Box<[usize]>,
    pub(super) spawn_target: Box<[SpawnPoint]>,
    pub(super) gradient_hashes: FxHashMap<u64, i32>,
    pub(super) ore_random: RandomDeriver,
}

impl DatapackTerrain {
    /// Java hash of the vertical gradient name whose md5 starts with `random_lo`.
    #[must_use]
    pub fn gradient_hash(&self, random_lo: u64) -> Option<i32> {
        self.gradient_hashes.get(&random_lo).copied()
    }

    #[must_use]
    pub fn find_spawn_position(&self) -> BlockPos {
        if self.spawn_target.is_empty() {
            return BlockPos::ZERO;
        }
        let mut functions = ChunkFunctionSet::generate(&self.functions);
        let mut climate = vec![0; self.spawn_outputs.len()];
        SpawnFinder::search(&mut |block_x, block_z| {
            let pos = Vector3::new(
                biome_coords::to_block(biome_coords::from_block(block_x)),
                0,
                biome_coords::to_block(biome_coords::from_block(block_z)),
            );
            for (value, &output) in climate.iter_mut().zip(&self.spawn_outputs) {
                *value = Climate::quantize_coord(functions.sample(output, &pos));
            }
            self.spawn_target
                .iter()
                .map(|point| {
                    let distances = point.parameters.iter().map(|&(index, parameter)| {
                        parameter_distance(parameter, climate[index]).wrapping_pow(2)
                    });
                    distances.fold(point.bias, i64::wrapping_add)
                })
                .min()
                .unwrap_or(i64::MAX)
        })
    }
}

/// [`Parameter::distance`] for values of datapack functions, which can be past what fits.
const fn parameter_distance(parameter: Parameter, target: i64) -> i64 {
    let above = target.wrapping_sub(parameter.max).wrapping_add(1);
    if above > 0 {
        return above;
    }
    let below = parameter.min.wrapping_sub(target);
    if below > 0 { below } else { 0 }
}

/// The functions of a [`DatapackTerrain`] for one chunk.
pub struct DatapackSurface<'a> {
    terrain: &'a DatapackTerrain,
    functions: ChunkFunctionSet<'a>,
    volume: DensityVolume,
    /// Fill whole sections on first use. Worth it when most of the chunk is visited.
    prefill: bool,
    /// Per output, one buffer for every section.
    buffers: Box<[Option<DensityBuffer>]>,
    sections: usize,
}

/// Height of the volumes that are filled at once, so sections above the ground cost nothing.
const SECTION_HEIGHT: usize = 16;

impl<'a> DatapackSurface<'a> {
    #[must_use]
    pub fn new(terrain: &'a DatapackTerrain, volume: DensityVolume, prefill: bool) -> Self {
        let sections = volume.size_y.div_ceil(SECTION_HEIGHT);
        let buffers = terrain.functions.outputs.len() * sections;
        Self {
            terrain,
            functions: ChunkFunctionSet::generate(&terrain.functions),
            volume,
            prefill,
            buffers: std::iter::repeat_with(|| None).take(buffers).collect(),
            sections,
        }
    }

    #[must_use]
    pub const fn terrain(&self) -> &'a DatapackTerrain {
        self.terrain
    }

    /// Java `MaterialRuleContext.getMinSurfaceLevel` before the surface depth is added.
    pub fn surface_level(&mut self, x: i32, z: i32) -> i32 {
        self.value(self.terrain.surface_level, x, 0, z, true)
            .floor() as i32
    }

    /// Java `OreVeinRule.compile`.
    pub fn ore_vein(
        &mut self,
        rule: &OreVeinMaterialRule,
        x: i32,
        y: i32,
        z: i32,
    ) -> Option<&'static BlockState> {
        let &[density, richness, filler_gap] = self.terrain.veins.get(vein_slot(rule))?;
        let density = self.value(density, x, y, z, true);
        if density <= 0.0 {
            return None;
        }
        let mut random = self.terrain.ore_random.split_pos(x, y, z);
        if random.next_f32() > density {
            return None;
        }
        Some(
            if random.next_f32() < self.value(richness, x, y, z, true)
                && self.value(filler_gap, x, y, z, false) < 0.0
            {
                if random.next_f32() < rule.raw_ore_chance {
                    rule.raw_ore_block
                } else {
                    rule.ore_block
                }
            } else {
                rule.filler_block
            },
        )
    }

    fn value(&mut self, output: usize, x: i32, y: i32, z: i32, prefill: bool) -> f32 {
        let flat = self.terrain.flat[output];
        let y = if flat { 0 } else { y };
        if flat || (prefill && self.prefill) {
            let section = if flat {
                0
            } else {
                (y - self.volume.min_block_y).max(0) as usize / SECTION_HEIGHT
            };
            let volume = DensityVolume::with_block_step(
                self.volume.size_x,
                if flat { 1 } else { SECTION_HEIGHT },
                self.volume.size_z,
                self.volume.min_block_x,
                if flat {
                    0
                } else {
                    self.volume.min_block_y + (section * SECTION_HEIGHT) as i32
                },
                self.volume.min_block_z,
            );
            if section < self.sections
                && let Some(index) = volume.index_of_block(x, y, z)
            {
                let functions = &mut self.functions;
                return self.buffers[output * self.sections + section].get_or_insert_with(|| {
                    let mut buffer = DensityBuffer::acquire(&volume);
                    functions.sample_volume(output, &mut buffer, &volume);
                    buffer
                })[index];
            }
        }
        self.functions.sample(output, &Vector3::new(x, y, z))
    }
}
