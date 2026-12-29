use super::flowing_trait::FlowingFluid;
use super::form_from_fluid;
use crate::{
    block::{FluidMetadata, fluid::FluidBehaviour},
    entity::EntityBase,
    world::World,
};
use lodatium_data::fluid::Fluid;
use lodatium_data::{Block, BlockDirection, BlockStateId};
use lodatium_util::math::position::BlockPos;
use lodatium_world::tick::TickPriority;
use std::sync::Arc;

pub struct FlowingWater;

impl FluidMetadata for FlowingWater {
    fn ids() -> Box<[u16]> {
        [Fluid::WATER.id].into()
    }
}

impl FlowingWater {
    fn receive_neighbor_fluids(world: &Arc<World>, block_pos: &BlockPos) -> bool {
        if world.get_block(block_pos) != &Block::WATER {
            return true;
        }
        for dir in BlockDirection::horizontal() {
            if world.get_block(&block_pos.offset(dir.to_offset())) != &Block::BLUE_ICE {
                continue;
            }
            return form_from_fluid(world, block_pos, &Block::WATER, &Block::BRITTLE_ICE)
                .unwrap_or(false);
        }
        true
    }
}

impl FluidBehaviour for FlowingWater {
    fn placed(
        &self,
        world: &Arc<World>,
        fluid: &'static Fluid,
        state_id: BlockStateId,
        block_pos: &BlockPos,
        old_state_id: BlockStateId,
        _notify: bool,
    ) {
        if old_state_id != state_id && Self::receive_neighbor_fluids(world, block_pos) {
            world.schedule_fluid_tick(
                fluid,
                *block_pos,
                self.get_flow_speed(world),
                TickPriority::Normal,
            );
        }
    }

    fn on_scheduled_tick(&self, world: &Arc<World>, _fluid: &'static Fluid, block_pos: &BlockPos) {
        self.on_scheduled_tick_internal(world, self.fluid(), block_pos);
    }

    fn on_neighbor_update(
        &self,
        world: &Arc<World>,
        fluid: &'static Fluid,
        block_pos: &BlockPos,
        _notify: bool,
    ) {
        // Avoid rescheduling a fluid tick if one is already queued.
        if Self::receive_neighbor_fluids(world, block_pos)
            && !world.is_fluid_tick_scheduled(block_pos, fluid)
        {
            world.schedule_fluid_tick(
                fluid,
                *block_pos,
                self.get_flow_speed(world),
                TickPriority::Normal,
            );
        }
    }

    fn on_entity_collision(&self, entity: &dyn EntityBase, _pos: BlockPos) {
        entity.get_entity().extinguish();
    }
}

impl FlowingFluid for FlowingWater {
    fn fluid(&self) -> &'static Fluid {
        &Fluid::WATER
    }

    /// Determines if water can convert to source blocks based on game rules.
    fn can_convert_to_source(&self, world: &Arc<World>) -> bool {
        world.level_info.load().game_rules.water_source_conversion
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lodatium_data::dimension::Dimension;
    use lodatium_world::{chunk::ChunkData, world::BlockFlags};

    use crate::test_support::TestServer;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn generated_spring_water_flows_and_stale_tick_is_ignored() {
        let server = TestServer::new();
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        world.level.loaded_chunks.insert(
            BlockPos::new(8, 64, 8).chunk_position(),
            ChunkData::empty_sync(0, 0),
        );

        let origin = BlockPos::new(8, 64, 8);
        let floor = origin.down();
        let hole = origin.offset(BlockDirection::East.to_offset());
        world.set_block_state(
            &floor,
            Block::STONE.default_state.id,
            BlockFlags::NOTIFY_ALL,
        );
        for dir in [
            BlockDirection::North,
            BlockDirection::South,
            BlockDirection::West,
        ] {
            world.set_block_state(
                &origin.offset(dir.to_offset()),
                Block::STONE.default_state.id,
                BlockFlags::NOTIFY_ALL,
            );
        }
        world.set_block_state(
            &hole.down(),
            Block::STONE.default_state.id,
            BlockFlags::NOTIFY_ALL,
        );
        world.set_block_state(
            &origin,
            Block::WATER.default_state.id,
            BlockFlags::NOTIFY_ALL,
        );

        let water = FlowingWater;
        water.on_scheduled_tick(&world, &Fluid::WATER, &origin);
        assert_eq!(world.get_block(&hole), &Block::WATER);

        // Replace origin with lava and ensure a stale water tick does not overwrite it.
        let replaced = BlockPos::new(10, 64, 10);
        world.set_block_state(
            &replaced,
            Block::LAVA.default_state.id,
            BlockFlags::NOTIFY_ALL,
        );
        water.on_scheduled_tick(&world, &Fluid::WATER, &replaced);
        assert_eq!(world.get_block(&replaced), &Block::LAVA);
    }
}
