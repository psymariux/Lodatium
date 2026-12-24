use std::sync::Arc;

use lodatium_data::Block;
use lodatium_nbt::compound::NbtCompound;
use lodatium_util::math::position::BlockPos;

use crate::block::blocks::redstone::daylight_detector::DaylightDetectorBlock;
use crate::world::World;

use super::BlockEntity;

pub struct DaylightDetectorBlockEntity {
    pub position: BlockPos,
}

impl BlockEntity for DaylightDetectorBlockEntity {
    fn resource_location(&self) -> &'static str {
        Self::ID
    }

    fn get_position(&self) -> BlockPos {
        self.position
    }

    fn from_nbt(_nbt: &NbtCompound, position: BlockPos) -> Self
    where
        Self: Sized,
    {
        Self { position }
    }

    fn write_nbt(&self, _nbt: &mut NbtCompound) {}

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn is_ticking(&self) -> bool {
        true
    }

    fn tick(&self, world: &Arc<World>) {
        // Vanilla `BoundTickingBlockEntity.tick` skips a block entity left on another block.
        if world.get_world_age() % 20 == 0
            && world.dimension.has_skylight
            && world.get_block(&self.position) == &Block::DAYLIGHT_DETECTOR
        {
            DaylightDetectorBlock::update_signal_strength(world, &self.position);
        }
    }
}

impl DaylightDetectorBlockEntity {
    pub const ID: &'static str = "minecraft:daylight_detector";

    #[must_use]
    pub const fn new(position: BlockPos) -> Self {
        Self { position }
    }

    pub fn update_power(world: &Arc<World>, block_pos: &BlockPos) {
        DaylightDetectorBlock::update_signal_strength(world, block_pos);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::ai::test_support;
    use lodatium_world::{chunk::ChunkData, world::BlockFlags};

    #[tokio::test]
    async fn ticking_on_another_block_leaves_it_alone() {
        let folder = tempfile::tempdir().unwrap();
        let world = test_support::world(&folder);
        let pos = BlockPos::new(0, 64, 0);
        world
            .level
            .loaded_chunks
            .insert(pos.chunk_position(), ChunkData::empty_sync(0, 0));
        let grass = Block::GRASS_BLOCK.default_state.id;
        world.set_block_state(&pos, grass, BlockFlags::empty());
        assert_eq!(world.get_world_age() % 20, 0);

        DaylightDetectorBlockEntity::new(pos).tick(&world);

        assert_eq!(world.get_block_state_id(&pos), grass);
        world.level.shutdown().await;
    }
}
