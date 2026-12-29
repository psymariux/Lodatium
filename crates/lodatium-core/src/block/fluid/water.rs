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
    use crate::block::fluid::physics;
    use crate::entity::ai::test_support;
    use crate::test_support::TestServer;
    use lodatium_data::dimension::Dimension;
    use lodatium_data::fluid::{Falling, FlowingFluidProperties, Level};
    use lodatium_util::math::vector2::Vector2;
    use lodatium_world::chunk::ChunkData;
    use lodatium_world::world::BlockFlags;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn aquatic_blocks_count_as_water_sources_and_are_not_replaceable() {
        let wet_stairs = Block::OAK_STAIRS
            .set_waterlogged(Block::OAK_STAIRS.default_state.id, true)
            .expect("stairs should be waterloggable");
        for state_id in [
            Block::KELP.default_state.id,
            Block::KELP_PLANT.default_state.id,
            Block::SEAGRASS.default_state.id,
            Block::TALL_SEAGRASS.default_state.id,
            Block::BUBBLE_COLUMN.default_state.id,
            wet_stairs,
        ] {
            let props = FlowingWater
                .get_effective_props(&Fluid::WATER, state_id)
                .expect("aquatic or waterlogged block should provide water source");
            assert_eq!(props.level, Level::L8);
            assert_eq!(props.falling, Falling::False);
        }

        for state_id in [
            Block::AIR.default_state.id,
            Block::STONE.default_state.id,
            Block::LAVA.default_state.id,
        ] {
            assert!(
                FlowingWater
                    .get_effective_props(&Fluid::WATER, state_id)
                    .is_none()
            );
        }
        assert!(!physics::can_be_replaced(&Block::BUBBLE_COLUMN));
    }

    #[tokio::test]
    async fn aquatic_blocks_spread_and_form_infinite_water_sources() -> TestResult {
        let folder = tempfile::tempdir()?;
        let world = test_support::world(&folder);
        let chunk = ChunkData::empty_sync(0, 0);
        world.level.loaded_chunks.insert(Vector2::new(0, 0), chunk);

        let floor = BlockPos::new(4, 63, 4);
        for dx in -2..=2 {
            for dz in -2..=2 {
                world.set_block_state(
                    &BlockPos::new(floor.0.x + dx, floor.0.y, floor.0.z + dz),
                    Block::STONE.default_state.id,
                    BlockFlags::NOTIFY_ALL,
                );
            }
        }

        let kelp_pos = BlockPos::new(4, 64, 4);
        world.set_block_state(
            &kelp_pos,
            Block::KELP.default_state.id,
            BlockFlags::NOTIFY_ALL,
        );
        FlowingWater.on_scheduled_tick(&world, &Fluid::WATER, &kelp_pos);
        assert_eq!(world.get_block(&kelp_pos), &Block::KELP);
        let beside_kelp = world.get_block_state_id(&BlockPos::new(5, 64, 4));
        let spread = FlowingFluidProperties::from_state_id(beside_kelp, &Fluid::WATER)
            .ok_or("kelp should spread flowing water into adjacent air")?;
        assert_eq!(spread.level, Level::L7);
        assert_eq!(spread.falling, Falling::False);

        let bubble_pos = BlockPos::new(6, 64, 4);
        world.set_block_state(
            &BlockPos::new(6, 63, 4),
            Block::STONE.default_state.id,
            BlockFlags::NOTIFY_ALL,
        );
        world.set_block_state(
            &bubble_pos,
            Block::BUBBLE_COLUMN.default_state.id,
            BlockFlags::NOTIFY_ALL,
        );
        world.set_block_state(
            &BlockPos::new(5, 64, 4),
            Block::AIR.default_state.id,
            BlockFlags::NOTIFY_ALL,
        );
        FlowingWater.on_scheduled_tick(&world, &Fluid::WATER, &bubble_pos);
        assert_eq!(world.get_block(&bubble_pos), &Block::BUBBLE_COLUMN);

        let mid = BlockPos::new(5, 64, 4);
        let mid_props = FlowingWater
            .get_new_liquid(&world, &Fluid::WATER, &mid)
            .ok_or("space between kelp and bubble column should become a water source")?;
        assert_eq!(mid_props.level, Level::L8);
        assert_eq!(mid_props.falling, Falling::False);

        world.level.shutdown().await;
        Ok(())
    }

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
