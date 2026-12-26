use crate::entity::player::Player;
use crate::world::World;
use lodatium_macros::{Event, cancellable};
use lodatium_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when an anvil is damaged by use.
#[cancellable]
#[derive(Event, Clone)]
pub struct AnvilDamagedEvent {
    pub block_pos: BlockPos,
    pub world: Arc<World>,
    pub player: Arc<Player>,
    pub damage_state: String,
}

impl AnvilDamagedEvent {
    #[must_use]
    pub const fn new(
        block_pos: BlockPos,
        world: Arc<World>,
        player: Arc<Player>,
        damage_state: String,
    ) -> Self {
        Self {
            block_pos,
            world,
            player,
            damage_state,
            cancelled: false,
        }
    }
}
