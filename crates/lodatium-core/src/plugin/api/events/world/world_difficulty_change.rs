use crate::world::World;
use lodatium_macros::Event;
use lodatium_util::Difficulty;
use std::sync::Arc;

/// An event that occurs when the difficulty of a world changes.
#[derive(Event, Clone)]
pub struct WorldDifficultyChangeEvent {
    pub world: Arc<World>,
    pub difficulty: Difficulty,
}

impl WorldDifficultyChangeEvent {
    #[must_use]
    pub const fn new(world: Arc<World>, difficulty: Difficulty) -> Self {
        Self { world, difficulty }
    }
}
