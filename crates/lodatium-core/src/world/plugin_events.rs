//! Plugin event helpers on `World`.

use std::sync::Arc;

use crate::entity::player::Player;
use crate::plugin::api::events::block::anvil_damaged::AnvilDamagedEvent;
use crate::plugin::api::events::world::{
    async_structure_generate::AsyncStructureGenerateEvent,
    async_structure_spawn::AsyncStructureSpawnEvent,
    chunk_load::ChunkLoad,
    chunk_populate::ChunkPopulateEvent,
    chunk_save::ChunkSave,
    chunk_unload::ChunkUnloadEvent,
    time_skip::TimeSkipEvent,
    weather_change::{ThunderChangeEvent, WeatherChangeEvent},
};
use crate::plugin::api::events::{Cancellable, Payload};
use crate::world::World;
use lodatium_util::math::position::BlockPos;
use lodatium_world::level::{LoadedChunkChange, SyncChunk};

impl World {
    /// Whether a plugin listens for `E`.
    pub(in crate::world) fn has_listeners<E: Payload + 'static>(&self) -> bool {
        self.server
            .upgrade()
            .is_some_and(|server| server.plugin_manager.has_handlers::<E>())
    }

    /// Fires the event built by `event`, or returns `None` without building it when no plugin listens.
    pub fn plugin_event<E: Payload + 'static>(&self, event: impl FnOnce() -> E) -> Option<E> {
        let server = self.server.upgrade()?;
        if !server.plugin_manager.has_handlers::<E>() {
            return None;
        }
        Some(server.plugin_manager.fire_blocking(&server, event()))
    }

    /// Whether a plugin cancelled the event, see [`Self::plugin_event`].
    pub fn cancelled_by_plugin<E: Payload + Cancellable + 'static>(
        &self,
        event: impl FnOnce() -> E,
    ) -> bool {
        self.plugin_event(event)
            .is_some_and(|event| event.cancelled())
    }

    /// Announces chunk changes. They already happened, so none can be cancelled.
    pub(in crate::world) fn fire_chunk_changes(
        self: &Arc<Self>,
        changes: Vec<(LoadedChunkChange, Option<SyncChunk>)>,
    ) {
        for (change, chunk) in changes {
            match change {
                LoadedChunkChange::Loaded(_) => {
                    if let Some(chunk) = chunk {
                        self.plugin_event(|| ChunkLoad {
                            world: self.clone(),
                            chunk,
                            cancelled: false,
                        });
                    }
                }
                LoadedChunkChange::Populated(pos) => {
                    self.plugin_event(|| ChunkPopulateEvent::new(pos));
                }
                LoadedChunkChange::Unloaded(pos) => {
                    self.plugin_event(|| ChunkUnloadEvent::new(pos));
                }
                LoadedChunkChange::Replaced(_) => {}
            }
        }
    }

    /// Announces what the chunk scheduler and the generation workers queued, since they must
    /// not wait for plugins. All of it already happened, so none can be cancelled.
    pub(in crate::world) fn fire_queued_events(self: &Arc<Self>) {
        // Counted up front, so threads that keep queueing can't hold up the tick.
        for _ in 0..self.pending_chunk_saves.len() {
            let Some(chunk) = self.pending_chunk_saves.pop() else {
                break;
            };
            self.plugin_event(|| ChunkSave {
                world: self.clone(),
                chunk,
                cancelled: false,
            });
        }
        for _ in 0..self.pending_structure_events.len() {
            let Some((structure, pos, placed)) = self.pending_structure_events.pop() else {
                break;
            };
            let world_name = || self.get_world_name().to_string();
            let structure_name = || format!("minecraft:{}", structure.to_name());
            if placed {
                self.plugin_event(|| {
                    AsyncStructureGenerateEvent::new(world_name(), structure_name(), pos)
                });
            } else {
                self.plugin_event(|| {
                    AsyncStructureSpawnEvent::new(world_name(), structure_name(), pos)
                });
            }
        }
    }

    /// Leaves the anvil's wear to [`Self::damage_queued_anvils`] when a plugin listens.
    pub(crate) fn queue_anvil_damage(&self, player: &Player, pos: BlockPos) -> bool {
        if !self.has_listeners::<AnvilDamagedEvent>() {
            return false;
        }
        let Some(player) = self.get_player_by_uuid(player.gameprofile.id) else {
            return false;
        };
        self.pending_anvil_damage.push((player, pos));
        true
    }

    pub(in crate::world) fn damage_queued_anvils(self: &Arc<Self>) {
        for _ in 0..self.pending_anvil_damage.len() {
            let Some((player, pos)) = self.pending_anvil_damage.pop() else {
                break;
            };
            player.damage_anvil(self, pos);
        }
    }

    /// Fires the weather events for a change to these states and returns the states plugins
    /// let happen. Must be called without the weather lock.
    pub(crate) fn allowed_weather(
        self: &Arc<Self>,
        raining: bool,
        thundering: bool,
    ) -> (bool, bool) {
        let (was_raining, was_thundering) = {
            let weather = self
                .weather
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (weather.raining, weather.thundering)
        };
        let rain_refused = raining != was_raining
            && self.cancelled_by_plugin(|| WeatherChangeEvent::new(self.clone(), raining));
        let thunder_refused = thundering != was_thundering
            && self.cancelled_by_plugin(|| ThunderChangeEvent::new(self.clone(), thundering));
        (
            if rain_refused { was_raining } else { raining },
            if thunder_refused {
                was_thundering
            } else {
                thundering
            },
        )
    }

    /// Fires `TimeSkipEvent` and returns the ticks to skip, or `None` when a plugin cancelled it.
    pub(crate) fn skip_time(&self, skip_amount: i64) -> Option<i64> {
        self.plugin_event(|| TimeSkipEvent::new(skip_amount))
            .map_or(Some(skip_amount), |event| {
                (!event.cancelled).then_some(event.skip_amount)
            })
    }
}
