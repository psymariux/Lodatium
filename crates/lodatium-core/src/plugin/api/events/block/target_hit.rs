use crate::world::World;
use lodatium_macros::{Event, cancellable};
use lodatium_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when a projectile hits a target block.
#[cancellable]
#[derive(Event, Clone)]
pub struct TargetHitEvent {
    pub block_pos: BlockPos,
    pub world: Arc<World>,
    pub projectile_id: i32,
    pub signal_strength: i32,
}

impl TargetHitEvent {
    #[must_use]
    pub const fn new(
        block_pos: BlockPos,
        world: Arc<World>,
        projectile_id: i32,
        signal_strength: i32,
    ) -> Self {
        Self {
            block_pos,
            world,
            projectile_id,
            signal_strength,
            cancelled: false,
        }
    }
}
