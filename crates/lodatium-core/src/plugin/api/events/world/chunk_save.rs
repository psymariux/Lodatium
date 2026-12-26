use crate::world::World;
use lodatium_macros::{Event, cancellable};
use lodatium_world::level::SyncChunk;
use std::sync::Arc;

/// An event that occurs when a chunk with unsaved changes goes to disk.
///
/// It is announced on the tick after the write was queued, so cancelling has no effect.
#[cancellable]
#[derive(Event, Clone)]
pub struct ChunkSave {
    /// The world in which the chunk is being saved.
    pub world: Arc<World>,

    /// The saved chunk.
    pub chunk: SyncChunk,
}
