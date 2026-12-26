use crate::world::World;
use lodatium_macros::{Event, cancellable};
use lodatium_world::level::SyncChunk;
use std::sync::Arc;

/// An event that occurs after a chunk is loaded in a world.
///
/// The chunk is already loaded, so cancelling has no effect.
#[cancellable]
#[derive(Event, Clone)]
pub struct ChunkLoad {
    /// The world in which the chunk was loaded.
    pub world: Arc<World>,

    /// The loaded chunk.
    pub chunk: SyncChunk,
}
