use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use super::BlockEntity;
use crate::plugin::api::events::block::sculk_bloom::SculkBloomEvent;
use crate::world::World;
use crate::world::game_event::{GameEventContext, GameEventListener, fire_block_receive_game};
use lodatium_data::{
    Block, BlockDirection, BlockState, BlockStateId,
    block_properties::SculkCatalystLikeProperties,
    fluid::Fluid,
    game_event::GameEvent,
    sound::{Sound, SoundCategory},
};
use lodatium_nbt::compound::NbtCompound;
use lodatium_util::math::{position::BlockPos, vector3::Vector3};
use lodatium_util::random::{RandomGenerator, xoroshiro128::Xoroshiro};
use lodatium_world::generation::feature::features::sculk::{SculkLevel, spreader::SculkSpreader};
use lodatium_world::tick::TickPriority;
use lodatium_world::world::BlockFlags;

const LISTENER_RADIUS: i32 = 8;
const BLOOM_DURATION_TICKS: u8 = 8;

struct WorldSculkLevel<'a>(&'a Arc<World>);

impl SculkLevel for WorldSculkLevel<'_> {
    fn sculk_get(&self, pos: BlockPos) -> Option<BlockStateId> {
        self.0
            .level
            .is_chunk_loaded(&pos.chunk_position())
            .then(|| self.0.get_block_state_id(&pos))
    }

    fn sculk_set(&mut self, pos: BlockPos, state: &'static BlockState) {
        self.0
            .set_block_state(&pos, state.id, BlockFlags::NOTIFY_ALL);
    }

    fn sculk_is_air(&self, pos: BlockPos) -> bool {
        self.0.get_block_state(&pos).is_air()
    }

    fn sculk_is_water_source(&self, pos: BlockPos) -> bool {
        let (fluid, state) = self.0.get_fluid_and_fluid_state(&pos);
        fluid.matches_type(&Fluid::WATER) && state.is_source
    }

    fn sculk_is_water(&self, pos: BlockPos) -> bool {
        self.0.get_fluid(&pos).matches_type(&Fluid::WATER)
    }

    fn sculk_is_face_sturdy(&self, pos: BlockPos, face: BlockDirection) -> bool {
        self.0.get_block_state(&pos).is_side_solid(face)
    }

    fn sculk_is_full_cube(&self, pos: BlockPos) -> bool {
        self.0.get_block_state(&pos).is_full_cube()
    }
}

pub struct SculkCatalystBlockEntity {
    pub position: BlockPos,
    pub decay_delay: Mutex<i32>,
    spreader: Mutex<SculkSpreader>,
    dirty: AtomicBool,
}

impl BlockEntity for SculkCatalystBlockEntity {
    fn resource_location(&self) -> &'static str {
        Self::ID
    }

    fn get_position(&self) -> BlockPos {
        self.position
    }

    fn is_dirty(&self) -> bool {
        self.dirty.load(Ordering::Relaxed)
    }

    fn clear_dirty(&self) {
        self.dirty.store(false, Ordering::Relaxed);
    }

    fn is_ticking(&self) -> bool {
        true
    }

    fn tick(&self, world: &Arc<World>) {
        let mut spreader = self
            .spreader
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if spreader.cursors().is_empty() {
            return;
        }
        let mut level = WorldSculkLevel(world);
        let mut rng = RandomGenerator::Xoroshiro(Xoroshiro::from_seed(rand::random::<u64>()));
        spreader.update_cursors(&mut level, self.position, &mut rng, true);
        self.dirty.store(true, Ordering::Relaxed);
    }

    fn game_event_listener(&self) -> Option<&dyn GameEventListener> {
        Some(self)
    }

    fn from_nbt(nbt: &NbtCompound, position: BlockPos) -> Self
    where
        Self: Sized,
    {
        let decay_delay = nbt.get_int("decay_delay").unwrap_or(0);
        Self {
            position,
            decay_delay: Mutex::new(decay_delay),
            spreader: Mutex::new(SculkSpreader::new_level_spreader()),
            dirty: AtomicBool::new(false),
        }
    }

    fn write_nbt(&self, nbt: &mut NbtCompound) {
        if let Ok(decay_delay) = self.decay_delay.lock() {
            nbt.put_int("decay_delay", *decay_delay);
        }
    }

    fn chunk_data_nbt(&self) -> Option<NbtCompound> {
        let mut nbt = NbtCompound::new();
        nbt.put_int("decay_delay", *self.decay_delay.try_lock().ok()?);
        Some(nbt)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl GameEventListener for SculkCatalystBlockEntity {
    fn listener_position(&self) -> Vector3<f64> {
        self.position.to_centered_f64()
    }

    fn listener_radius(&self) -> i32 {
        LISTENER_RADIUS
    }

    fn handle_game_event(
        &self,
        world: &World,
        event: GameEvent,
        context: &GameEventContext<'_>,
        source_position: Vector3<f64>,
    ) -> bool {
        if event != GameEvent::EntityDie {
            return false;
        }
        let Some(source) = context.source_entity else {
            return false;
        };
        let Some(living) = source.get_living_entity() else {
            return false;
        };
        if living.skip_drop_experience.load(Ordering::Relaxed) || !source.should_drop_experience() {
            return false;
        }
        let reward = source.get_experience_reward(None);
        if reward == 0 {
            return false;
        }
        if !fire_block_receive_game(world, self.position, event, context) {
            return false;
        }
        let world_arc = source.get_entity().world.load_full();
        let mut bloom_event = SculkBloomEvent::new(
            self.position,
            world_arc.clone(),
            i32::try_from(reward).unwrap_or(i32::MAX),
        );
        if let Some(server) = world_arc.server.upgrade() {
            bloom_event = server.plugin_manager.fire_blocking(&server, bloom_event);
        }
        if bloom_event.cancelled || bloom_event.charge <= 0 {
            return false;
        }
        if living.skip_drop_experience.swap(true, Ordering::AcqRel) {
            return false;
        }

        self.spreader
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .add_cursors(BlockPos::floored_v(source_position), bloom_event.charge);
        self.dirty.store(true, Ordering::Relaxed);

        let state_id = world_arc.get_block_state_id(&self.position);
        if Block::from_state_id(state_id) == &Block::SCULK_CATALYST {
            let mut props = SculkCatalystLikeProperties::from_state_id(state_id);
            props.bloom = true;
            world_arc.set_block_state(
                &self.position,
                props.to_state_id(&Block::SCULK_CATALYST),
                BlockFlags::NOTIFY_ALL,
            );
            world_arc.schedule_block_tick(
                &Block::SCULK_CATALYST,
                self.position,
                BLOOM_DURATION_TICKS,
                TickPriority::Normal,
            );
        }
        world_arc.play_sound(
            Sound::BlockSculkCatalystBloom,
            SoundCategory::Blocks,
            &self.position.to_centered_f64(),
        );
        true
    }
}

impl SculkCatalystBlockEntity {
    pub const ID: &'static str = "minecraft:sculk_catalyst";
    #[must_use]
    pub const fn new(position: BlockPos) -> Self {
        Self {
            position,
            decay_delay: Mutex::new(0),
            spreader: Mutex::new(SculkSpreader::new_level_spreader()),
            dirty: AtomicBool::new(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::ai::test_support;
    use crate::entity::mob::zombie::zombie::ZombieEntity;
    use crate::entity::{Entity, EntityBase};
    use crate::plugin::{BoxFuture, EventRwHandler, api::events::EventPriority};
    use crate::server::Server;
    use lodatium_data::{dimension::Dimension, entity::EntityType};
    use lodatium_util::math::vector2::Vector2;
    use lodatium_world::chunk::ChunkData;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    struct CancelBloom;

    impl EventRwHandler<SculkBloomEvent> for CancelBloom {
        fn handle<'a>(
            &'a self,
            _server: &'a Arc<Server>,
            event: &'a mut SculkBloomEvent,
        ) -> BoxFuture<'a, ()> {
            Box::pin(async move { event.cancelled = true })
        }
    }

    struct OverrideCharge(i32);

    impl EventRwHandler<SculkBloomEvent> for OverrideCharge {
        fn handle<'a>(
            &'a self,
            _server: &'a Arc<Server>,
            event: &'a mut SculkBloomEvent,
        ) -> BoxFuture<'a, ()> {
            let charge = self.0;
            Box::pin(async move { event.charge = charge })
        }
    }

    fn setup_stone_platform(world: &Arc<World>, catalyst_pos: BlockPos) {
        let chunk = ChunkData::empty_sync(0, 0);
        world.level.loaded_chunks.insert(Vector2::new(0, 0), chunk);
        for x in 2..=10 {
            for z in 2..=10 {
                world.set_block_state(
                    &BlockPos::new(x, 63, z),
                    Block::STONE.default_state.id,
                    BlockFlags::NOTIFY_ALL,
                );
            }
        }
        world.set_block_state(
            &catalyst_pos,
            Block::SCULK_CATALYST.default_state.id,
            BlockFlags::NOTIFY_ALL,
        );
        world.add_block_entity(Arc::new(SculkCatalystBlockEntity::new(catalyst_pos)));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn catalyst_blooms_and_spreads_sculk() -> TestResult {
        let catalyst_pos = BlockPos::new(6, 64, 6);

        // Normal death within 8 blocks claims XP, blooms, and spreads sculk on tick.
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        setup_stone_platform(&world, catalyst_pos);
        let zombie = ZombieEntity::new(Entity::new(
            world.clone(),
            Vector3::new(6.5, 64.0, 7.5),
            &EntityType::ZOMBIE,
        ));
        let catalyst = world
            .get_block_entity(&catalyst_pos)
            .ok_or("missing catalyst block entity")?;
        let ctx = GameEventContext::new(Some(zombie.as_ref()), None);
        assert!(
            catalyst
                .game_event_listener()
                .ok_or("missing listener")?
                .handle_game_event(
                    &world,
                    GameEvent::EntityDie,
                    &ctx,
                    Vector3::new(6.5, 64.0, 7.5)
                )
        );
        assert!(
            zombie
                .get_living_entity()
                .ok_or("missing living entity")?
                .skip_drop_experience
                .load(Ordering::Relaxed)
        );
        assert!(
            SculkCatalystLikeProperties::from_state_id(world.get_block_state_id(&catalyst_pos))
                .bloom
        );
        for _ in 0..40 {
            catalyst.tick(&world);
        }
        let mut converted = false;
        for x in 2..=10 {
            for z in 2..=10 {
                let block = world.get_block(&BlockPos::new(x, 63, z));
                let above = world.get_block(&BlockPos::new(x, 64, z));
                if block == &Block::SCULK || above == &Block::SCULK_VEIN {
                    converted = true;
                }
            }
        }
        assert!(converted, "expected catalyst to spread sculk or sculk vein");
        server.shutdown().await;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sculk_bloom_event_can_cancel_or_override_charge() -> TestResult {
        let catalyst_pos = BlockPos::new(6, 64, 6);

        // Cancelled SculkBloomEvent leaves bloom false and skip_drop_experience false.
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        setup_stone_platform(&world, catalyst_pos);
        server
            .plugin_manager
            .register_blocking(Arc::new(CancelBloom), EventPriority::Normal, None);
        let zombie = ZombieEntity::new(Entity::new(
            world.clone(),
            Vector3::new(6.5, 64.0, 7.5),
            &EntityType::ZOMBIE,
        ));
        let catalyst = world
            .get_block_entity(&catalyst_pos)
            .ok_or("missing catalyst block entity")?;
        let ctx = GameEventContext::new(Some(zombie.as_ref()), None);
        assert!(
            !catalyst
                .game_event_listener()
                .ok_or("missing listener")?
                .handle_game_event(
                    &world,
                    GameEvent::EntityDie,
                    &ctx,
                    Vector3::new(6.5, 64.0, 7.5)
                )
        );
        assert!(
            !zombie
                .get_living_entity()
                .ok_or("missing living entity")?
                .skip_drop_experience
                .load(Ordering::Relaxed)
        );
        assert!(
            !SculkCatalystLikeProperties::from_state_id(world.get_block_state_id(&catalyst_pos))
                .bloom
        );
        server.shutdown().await;

        // Modified charge from SculkBloomEvent is used by the spreader.
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        setup_stone_platform(&world, catalyst_pos);
        server.plugin_manager.register_blocking(
            Arc::new(OverrideCharge(12)),
            EventPriority::Normal,
            None,
        );
        let zombie = ZombieEntity::new(Entity::new(
            world.clone(),
            Vector3::new(6.5, 64.0, 7.5),
            &EntityType::ZOMBIE,
        ));
        let catalyst = world
            .get_block_entity(&catalyst_pos)
            .ok_or("missing catalyst block entity")?;
        let ctx = GameEventContext::new(Some(zombie.as_ref()), None);
        assert!(
            catalyst
                .game_event_listener()
                .ok_or("missing listener")?
                .handle_game_event(
                    &world,
                    GameEvent::EntityDie,
                    &ctx,
                    Vector3::new(6.5, 64.0, 7.5)
                )
        );
        let sculk = catalyst
            .as_any()
            .downcast_ref::<SculkCatalystBlockEntity>()
            .ok_or("wrong block entity type")?;
        let (cursor_len, cursor_charge) = sculk
            .spreader
            .lock()
            .map(|c| (c.cursors().len(), c.cursors()[0].charge))
            .unwrap();
        assert_eq!(cursor_len, 1);
        assert_eq!(cursor_charge, 12);
        server.shutdown().await;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn death_beyond_listener_radius_does_not_trigger_catalyst() -> TestResult {
        let catalyst_pos = BlockPos::new(6, 64, 6);
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        setup_stone_platform(&world, catalyst_pos);
        let zombie = ZombieEntity::new(Entity::new(
            world.clone(),
            Vector3::new(20.5, 64.0, 6.5),
            &EntityType::ZOMBIE,
        ));
        let ctx = GameEventContext::new(Some(zombie.as_ref()), None);
        world.emit_game_event_with_context(
            GameEvent::EntityDie.name(),
            Vector3::new(20.5, 64.0, 6.5),
            &ctx,
        );
        assert!(
            !zombie
                .get_living_entity()
                .ok_or("missing living entity")?
                .skip_drop_experience
                .load(Ordering::Relaxed)
        );
        assert!(
            !SculkCatalystLikeProperties::from_state_id(world.get_block_state_id(&catalyst_pos))
                .bloom
        );
        server.shutdown().await;
        Ok(())
    }
}
