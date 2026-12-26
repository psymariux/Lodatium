use crate::world::World;
use lodatium_macros::Event;
use std::sync::Arc;

/// An event that occurs when an entity is removed from a world.
#[derive(Event, Clone)]
pub struct EntityRemoveFromWorldEvent {
    pub entity_id: i32,
    pub world: Arc<World>,
}

impl EntityRemoveFromWorldEvent {
    #[must_use]
    pub const fn new(entity_id: i32, world: Arc<World>) -> Self {
        Self { entity_id, world }
    }
}
