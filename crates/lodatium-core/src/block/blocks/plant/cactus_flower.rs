use crate::block::blocks::plant::PlantBlockBase;
use crate::block::{BlockBehaviour, CanPlaceAtArgs, GetStateForNeighborUpdateArgs};
use lodatium_data::BlockStateId;
use lodatium_data::tag::{self, Taggable};
use lodatium_data::{Block, BlockDirection, BlockState};
use lodatium_macros::lodatium_block;
use lodatium_util::math::position::BlockPos;
use lodatium_world::world::BlockAccessor;

#[lodatium_block("minecraft:cactus_flower")]
pub struct CactusFlowerBlock;

impl BlockBehaviour for CactusFlowerBlock {
    fn can_place_at(&self, args: CanPlaceAtArgs<'_>) -> bool {
        <Self as PlantBlockBase>::can_place_at(self, args.block_accessor, args.position)
    }
    fn get_state_for_neighbor_update(
        &self,
        args: GetStateForNeighborUpdateArgs<'_>,
    ) -> BlockStateId {
        <Self as PlantBlockBase>::get_state_for_neighbor_update(
            self,
            args.world,
            args.position,
            args.state_id,
        )
    }
}

impl PlantBlockBase for CactusFlowerBlock {
    fn can_place_at(
        &self,
        block_accessor: &dyn lodatium_world::world::BlockAccessor,
        pos: &lodatium_util::math::position::BlockPos,
    ) -> bool {
        let support_pos = pos.down();
        let (support_block, support_block_state) = block_accessor.get_block_and_state(&support_pos);
        supports_cactus_flower(support_block, support_block_state)
    }
    fn get_state_for_neighbor_update(
        &self,
        block_accessor: &dyn BlockAccessor,
        block_pos: &BlockPos,
        block_state: BlockStateId,
    ) -> BlockStateId {
        if !<Self as PlantBlockBase>::can_place_at(self, block_accessor, block_pos) {
            return Block::AIR.default_state.id;
        }
        block_state
    }
}
fn supports_cactus_flower(block: &Block, block_state: &BlockState) -> bool {
    block.has_tag(&tag::Block::MINECRAFT_SUPPORT_OVERRIDE_CACTUS_FLOWER)
        || block_state.is_center_solid(BlockDirection::Up)
}
