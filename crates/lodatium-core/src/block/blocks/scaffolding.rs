use lodatium_data::HorizontalFacingExt;
use lodatium_data::block_properties::{ScaffoldingLikeProperties, WaterLikeProperties};
use lodatium_data::fluid::Fluid;
use lodatium_data::{Block, BlockDirection, BlockStateId};
use lodatium_macros::lodatium_block;
use lodatium_util::math::position::BlockPos;
use lodatium_world::tick::TickPriority;
use lodatium_world::world::{BlockAccessor, BlockFlags};

use crate::block::placement::can_replace_with_other_block;
use crate::block::{
    BlockBehaviour, BlockIsReplacing, CanPlaceAtArgs, GetStateForNeighborUpdateArgs, OnPlaceArgs,
    OnScheduledTickArgs, PlacedArgs, PlacementContextUpdate, UpdatePlacementContextArgs,
    fire_block_fade,
};
use crate::entity::EntityBase;
use crate::entity::falling::FallingEntity;

#[lodatium_block("minecraft:scaffolding")]
pub struct ScaffoldingBlock;

impl ScaffoldingBlock {
    #[must_use]
    pub fn get_distance(world: &dyn BlockAccessor, pos: &BlockPos) -> u8 {
        let below_pos = pos.down();
        let (below_block, below_state) = world.get_block_and_state(&below_pos);
        if below_block == &Block::SCAFFOLDING {
            return ScaffoldingLikeProperties::from_state_id(below_state.id).distance;
        } else if below_state.is_side_solid(BlockDirection::Up) {
            return 0;
        }

        let mut min_dist = 7u8;
        for dir in BlockDirection::horizontal() {
            let neighbor_pos = pos.offset(dir.to_offset());
            let (neighbor_block, neighbor_state) = world.get_block_and_state(&neighbor_pos);
            if neighbor_block == &Block::SCAFFOLDING {
                let dist = ScaffoldingLikeProperties::from_state_id(neighbor_state.id).distance;
                min_dist = min_dist.min(dist.saturating_add(1));
                if min_dist == 1 {
                    break;
                }
            }
        }
        min_dist.min(7)
    }

    #[must_use]
    pub fn is_bottom(world: &dyn BlockAccessor, pos: &BlockPos, distance: u8) -> bool {
        distance > 0 && world.get_block(&pos.down()) != &Block::SCAFFOLDING
    }
}

impl BlockBehaviour for ScaffoldingBlock {
    fn can_place_at(&self, args: CanPlaceAtArgs<'_>) -> bool {
        Self::get_distance(args.block_accessor, args.position) < 7
    }

    fn must_survive_on_place(&self) -> bool {
        false
    }

    fn update_placement_context(
        &self,
        args: UpdatePlacementContextArgs<'_>,
    ) -> PlacementContextUpdate {
        let ctx = args.place_context;
        let world = args.world;
        let clicked_pos = ctx.clicked_pos;
        let (clicked_block, clicked_state) = world.get_block_and_state(&clicked_pos);
        if clicked_block != args.block {
            let target_pos = if can_replace_with_other_block(clicked_block, clicked_state) {
                clicked_pos
            } else {
                BlockPos(clicked_pos.0 + ctx.clicked_face.to_offset())
            };
            if target_pos.0.y < world.get_bottom_y() || target_pos.0.y > world.get_top_y() {
                return PlacementContextUpdate::Default;
            }
            return if Self::get_distance(world, &target_pos) == 7 {
                PlacementContextUpdate::Cancel
            } else {
                PlacementContextUpdate::Default
            };
        }

        let direction = if args.player.get_entity().is_sneaking() {
            if ctx.inside_block {
                ctx.clicked_face.opposite()
            } else {
                ctx.clicked_face
            }
        } else if ctx.clicked_face == BlockDirection::Up {
            args.player
                .get_entity()
                .get_horizontal_facing()
                .to_block_direction()
        } else {
            BlockDirection::Up
        };

        let mut horizontal_distance = 0u8;
        let mut placement_pos = BlockPos(clicked_pos.0 + direction.to_offset());
        while horizontal_distance < 7 {
            if placement_pos.0.y < world.get_bottom_y() {
                return PlacementContextUpdate::OutOfWorld { too_high: false };
            }
            if placement_pos.0.y > world.get_top_y() {
                return PlacementContextUpdate::OutOfWorld { too_high: true };
            }
            if !world.is_loaded(&placement_pos) {
                return PlacementContextUpdate::Cancel;
            }
            let (block, state) = world.get_block_and_state(&placement_pos);
            if block != args.block {
                if can_replace_with_other_block(block, state) {
                    let replacing = if block == &Block::WATER {
                        BlockIsReplacing::Water(WaterLikeProperties::from_state_id(state.id).level)
                    } else {
                        BlockIsReplacing::Other
                    };
                    return PlacementContextUpdate::PlaceAt {
                        pos: placement_pos,
                        face: direction.opposite(),
                        replacing,
                        expected: state.id,
                    };
                }
                break;
            }
            placement_pos = BlockPos(placement_pos.0 + direction.to_offset());
            if direction.is_horizontal() {
                horizontal_distance += 1;
            }
        }
        PlacementContextUpdate::Cancel
    }

    fn on_place(&self, args: OnPlaceArgs<'_>) -> BlockStateId {
        let distance = Self::get_distance(args.world, args.position);
        let mut props = ScaffoldingLikeProperties::default(args.block);
        props.distance = distance;
        props.bottom = Self::is_bottom(args.world, args.position, distance);
        props.waterlogged = args.replacing.water_source();
        props.to_state_id(args.block)
    }

    fn placed(&self, args: PlacedArgs<'_>) {
        args.world
            .schedule_block_tick(args.block, *args.position, 1, TickPriority::Normal);
    }

    fn get_state_for_neighbor_update(
        &self,
        args: GetStateForNeighborUpdateArgs<'_>,
    ) -> BlockStateId {
        let props = ScaffoldingLikeProperties::from_state_id(args.state_id);
        if props.waterlogged {
            args.world.schedule_fluid_tick(
                &Fluid::WATER,
                *args.position,
                lodatium_data::fluid::Fluid::WATER.flow.tick_delay,
                TickPriority::Normal,
            );
        }
        args.world
            .schedule_block_tick(args.block, *args.position, 1, TickPriority::Normal);
        args.state_id
    }

    fn on_scheduled_tick(&self, args: OnScheduledTickArgs<'_>) {
        let state = args.world.get_block_state(args.position);
        let props = ScaffoldingLikeProperties::from_state_id(state.id);
        let distance = Self::get_distance(args.world.as_ref(), args.position);
        let mut new_props = props;
        new_props.distance = distance;
        new_props.bottom = Self::is_bottom(args.world.as_ref(), args.position, distance);
        let new_state_id = new_props.to_state_id(args.block);

        if new_props.distance == 7 {
            if props.distance == 7 {
                FallingEntity::replace_spawn(args.world, *args.position, new_state_id);
            } else if fire_block_fade(args.world, args.position) {
                args.world
                    .break_block(args.position, None, BlockFlags::NOTIFY_ALL);
            }
        } else if state.id != new_state_id {
            args.world
                .set_block_state(args.position, new_state_id, BlockFlags::NOTIFY_ALL);
        }
    }
}
