use crate::entity::player::Player;
use crate::world::World;
use lodatium_macros::{Event, cancellable};
use lodatium_util::math::position::BlockPos;
use std::sync::Arc;

/// An event that occurs when a vault changes state.
#[cancellable]
#[derive(Event, Clone)]
pub struct VaultChangeStateEvent {
    pub block_pos: BlockPos,
    pub world: Arc<World>,
    pub current_state: String,
    pub new_state: String,
    pub player: Option<Arc<Player>>,
}

impl VaultChangeStateEvent {
    #[must_use]
    pub const fn new(
        block_pos: BlockPos,
        world: Arc<World>,
        current_state: String,
        new_state: String,
        player: Option<Arc<Player>>,
    ) -> Self {
        Self {
            block_pos,
            world,
            current_state,
            new_state,
            player,
            cancelled: false,
        }
    }
}
