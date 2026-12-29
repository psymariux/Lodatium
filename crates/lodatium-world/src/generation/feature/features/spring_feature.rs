use lodatium_data::{BlockDirection, BlockState};
use lodatium_util::{math::position::BlockPos, random::RandomGenerator};

use crate::generation::proto_chunk::GenerationCache;
use crate::world::WorldPortalExt;

pub struct SpringFeatureFeature {
    pub state: &'static BlockState,
    pub requires_block_below: bool,
    pub rock_count: i32,
    pub hole_count: i32,
    pub valid_blocks: BlockWrapper,
}

pub enum BlockWrapper {
    Single(String),
    Multi(Vec<String>),
}

impl BlockWrapper {
    fn contains(&self, name: &str) -> bool {
        let name_stripped = name.strip_prefix("minecraft:").unwrap_or(name);
        match self {
            Self::Single(s) => s.strip_prefix("minecraft:").unwrap_or(s) == name_stripped,
            Self::Multi(h) => h
                .iter()
                .any(|s| s.strip_prefix("minecraft:").unwrap_or(s) == name_stripped),
        }
    }
}

impl SpringFeatureFeature {
    pub fn generate<T: GenerationCache>(
        &self,
        _block_registry: &dyn WorldPortalExt,
        chunk: &mut T,
        _random: &mut RandomGenerator,
        pos: BlockPos,
    ) -> bool {
        let valid_blocks = &self.valid_blocks;

        if !valid_blocks.contains(
            GenerationCache::get_block_state(chunk, &pos.up().0)
                .to_block()
                .name,
        ) {
            return false;
        }
        if self.requires_block_below
            && !valid_blocks.contains(
                GenerationCache::get_block_state(
                    chunk,
                    &pos.offset(BlockDirection::Down.to_offset()).0,
                )
                .to_block()
                .name,
            )
        {
            return false;
        }
        let state = GenerationCache::get_block_state(chunk, &pos.0);
        if !state.to_state().is_air() && !valid_blocks.contains(state.to_block().name) {
            return false;
        }

        let mut valid = 0;
        if valid_blocks.contains(
            GenerationCache::get_block_state(
                chunk,
                &pos.offset(BlockDirection::West.to_offset()).0,
            )
            .to_block()
            .name,
        ) {
            valid += 1;
        }
        if valid_blocks.contains(
            GenerationCache::get_block_state(
                chunk,
                &pos.offset(BlockDirection::East.to_offset()).0,
            )
            .to_block()
            .name,
        ) {
            valid += 1;
        }
        if valid_blocks.contains(
            GenerationCache::get_block_state(
                chunk,
                &pos.offset(BlockDirection::North.to_offset()).0,
            )
            .to_block()
            .name,
        ) {
            valid += 1;
        }
        if valid_blocks.contains(
            GenerationCache::get_block_state(
                chunk,
                &pos.offset(BlockDirection::South.to_offset()).0,
            )
            .to_block()
            .name,
        ) {
            valid += 1;
        }
        if valid_blocks.contains(
            GenerationCache::get_block_state(
                chunk,
                &pos.offset(BlockDirection::Down.to_offset()).0,
            )
            .to_block()
            .name,
        ) {
            valid += 1;
        }
        let mut air = 0;
        if chunk.is_air(&pos.offset(BlockDirection::West.to_offset()).0) {
            air += 1;
        }
        if chunk.is_air(&pos.offset(BlockDirection::East.to_offset()).0) {
            air += 1;
        }
        if chunk.is_air(&pos.offset(BlockDirection::North.to_offset()).0) {
            air += 1;
        }
        if chunk.is_air(&pos.offset(BlockDirection::South.to_offset()).0) {
            air += 1;
        }
        if chunk.is_air(&pos.offset(BlockDirection::Down.to_offset()).0) {
            air += 1;
        }
        if valid == self.rock_count && air == self.hole_count {
            chunk.set_block_state(&pos.0, self.state);
            let (fluid, fluid_state) = lodatium_data::fluid::Fluid::fluid_state_of(self.state.id);
            if !fluid_state.is_empty {
                chunk.schedule_fluid_tick(pos, fluid);
            }
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generation::get_world_gen;
    use crate::generation::proto_chunk::ProtoChunk;
    use lodatium_data::{Block, dimension::Dimension, fluid::Fluid};
    use lodatium_util::random::legacy_rand::LegacyRand;
    use lodatium_util::world_seed::Seed;

    struct DummyPortal;

    impl WorldPortalExt for DummyPortal {
        fn can_place_at(
            &self,
            _block: &Block,
            _state: &BlockState,
            _block_accessor: &dyn crate::world::BlockAccessor,
            _block_pos: &BlockPos,
        ) -> bool {
            true
        }

        fn mirror(
            &self,
            _block: &Block,
            state_id: lodatium_data::BlockStateId,
            mirror: lodatium_data::Mirror,
        ) -> &'static BlockState {
            BlockState::from_id(state_id).mirror(mirror)
        }

        fn rotate(
            &self,
            _block: &Block,
            state_id: lodatium_data::BlockStateId,
            rotation: lodatium_data::Rotation,
        ) -> &'static BlockState {
            BlockState::from_id(state_id).rotate(rotation)
        }

        fn spawn_mobs_for_chunk_generation(
            &self,
            _cache: &mut dyn crate::generation::proto_chunk::GenerationCache,
            _biome: &'static lodatium_data::biome::Biome,
            _chunk_x: i32,
            _chunk_z: i32,
        ) {
        }
    }

    #[test]
    fn spring_feature_schedules_fluid_ticks_for_water_and_lava() {
        let generator = get_world_gen(
            Seed(0),
            Dimension::OVERWORLD,
            false,
            Vec::new(),
            String::new(),
        );
        for (state, expected_fluid) in [
            (Block::WATER.default_state, &Fluid::WATER),
            (Block::LAVA.default_state, &Fluid::LAVA),
        ] {
            let mut chunk = ProtoChunk::new(0, 0, &generator);
            let pos = BlockPos::new(8, 64, 8);
            // Above and 3 sides stone, 1 side air -> rock_count = 4, hole_count = 1.
            for offset in [
                BlockDirection::Up,
                BlockDirection::West,
                BlockDirection::East,
                BlockDirection::North,
                BlockDirection::Down,
            ] {
                let p = pos.offset(offset.to_offset());
                chunk.set_block_state(p.0.x, p.0.y, p.0.z, Block::STONE.default_state);
            }
            let feature = SpringFeatureFeature {
                state,
                requires_block_below: false,
                rock_count: 4,
                hole_count: 1,
                valid_blocks: BlockWrapper::Single("minecraft:stone".to_string()),
            };
            let mut random = RandomGenerator::Legacy(LegacyRand::from_seed(1));
            assert!(feature.generate(&DummyPortal, &mut chunk, &mut random, pos));
            assert_eq!(chunk.get_block_state(&pos.0), state.id);
            assert!(
                chunk
                    .fluid_ticks
                    .iter()
                    .any(|t| t.position == pos && t.value.id == expected_fluid.id),
                "expected scheduled fluid tick for {}",
                expected_fluid.name
            );
        }
    }
}
