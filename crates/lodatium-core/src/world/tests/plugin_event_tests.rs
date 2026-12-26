use std::sync::{
    Arc, PoisonError,
    atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
};

use lodatium_data::{dimension::Dimension, entity::EntityType};
use lodatium_util::{Difficulty, math::position::BlockPos};
use lodatium_world::chunk::ChunkData;
use uuid::Uuid;

use crate::{
    entity::r#type::from_type,
    plugin::{
        BoxFuture, EventPriority, EventRwHandler,
        api::events::entity::{
            entity_add_to_world::EntityAddToWorldEvent, entity_portal_enter::EntityPortalEnterEvent,
        },
    },
    server::Server,
    test_support::TestServer,
    world::{portal::PortalType, raid::Raid},
};

#[derive(Default)]
struct RefusePortal(AtomicUsize);

impl EventRwHandler<EntityPortalEnterEvent> for RefusePortal {
    fn handle<'a>(
        &'a self,
        _: &'a Arc<Server>,
        event: &'a mut EntityPortalEnterEvent,
    ) -> BoxFuture<'a, ()> {
        self.0.fetch_add(1, Relaxed);
        event.cancelled = true;
        Box::pin(std::future::ready(()))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_portal_is_asked_once_per_visit() {
    let server = TestServer::new();
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let pos = BlockPos::new(2, 64, 2);
    let cow = from_type(&EntityType::COW, pos.to_f64(), &world, Uuid::new_v4());
    let handler = Arc::new(RefusePortal::default());
    server
        .plugin_manager
        .register_blocking(handler.clone(), EventPriority::Normal, None);

    for _ in 0..3 {
        cow.get_entity()
            .try_use_portal(cow.as_ref(), world.clone(), pos, PortalType::Nether);
    }

    assert_eq!(handler.0.load(Relaxed), 1);
}

#[derive(Default)]
struct RaidLockProbe {
    spawned: AtomicUsize,
    locked: AtomicBool,
}

impl EventRwHandler<EntityAddToWorldEvent> for RaidLockProbe {
    fn handle<'a>(
        &'a self,
        _: &'a Arc<Server>,
        event: &'a mut EntityAddToWorldEvent,
    ) -> BoxFuture<'a, ()> {
        self.spawned.fetch_add(1, Relaxed);
        if event.world.raids_tick_lock.try_lock().is_err() {
            self.locked.store(true, Relaxed);
        }
        Box::pin(std::future::ready(()))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn raiders_are_announced_without_the_raid_lock() {
    let server = TestServer::new();
    let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
    let pos = BlockPos::new(2, 64, 2);
    world
        .level
        .loaded_chunks
        .insert(pos.chunk_position(), ChunkData::empty_sync(0, 0));
    let probe = Arc::new(RaidLockProbe::default());
    server
        .plugin_manager
        .register_blocking(probe.clone(), EventPriority::Normal, None);

    let mut notices = Vec::new();
    let raids_tick = world
        .raids_tick_lock
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    Raid::new(0, pos, Difficulty::Normal).spawn_group(&world, pos, &mut notices);
    drop(raids_tick);
    world.fire_raid_notices(notices);

    assert!(probe.spawned.load(Relaxed) > 0);
    assert!(!probe.locked.load(Relaxed));
}
