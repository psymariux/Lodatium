use super::{Entity, EntityBase, living::LivingEntity, projectile::owner::EntityReference};
use crate::server::Server;
use crate::world::World;
use core::f32;
use crossbeam::atomic::AtomicCell;
use lodatium_data::entity::EntityType;
use lodatium_data::{Block, BlockStateId};
use lodatium_nbt::compound::NbtCompound;
use lodatium_protocol::codec::var_int::VarInt;
use lodatium_util::math::position::BlockPos;
use lodatium_util::math::vector3::Vector3;
use lodatium_util::resource_location::ToResourceLocation;
use lodatium_world::generation::structure::template::{BlockStateResolver, PaletteEntry};
use std::{
    f64::consts::TAU,
    sync::{
        Arc,
        atomic::{
            AtomicU32,
            Ordering::{self, Relaxed},
        },
    },
};

/// Vanilla `Entity.getAirDrag`, applied every tick.
const AIR_DRAG: f32 = 0.98;

// TODO: `usedPortal` damage calculator.
pub struct TNTEntity {
    entity: Entity,
    power: AtomicCell<f32>,
    fuse: AtomicU32,
    block_state: AtomicCell<BlockStateId>,
    /// Whoever lit it, credited for the explosion.
    pub owner: EntityReference,
}

impl TNTEntity {
    /// Vanilla `PrimedTnt.DEFAULT_FUSE_TIME`.
    pub const DEFAULT_FUSE: u32 = 80;
    /// Vanilla `PrimedTnt.DEFAULT_EXPLOSION_POWER`.
    pub const DEFAULT_POWER: f32 = 4.0;

    pub const fn new(mut entity: Entity, power: f32, fuse: u32) -> Self {
        entity.blocks_building = true;
        Self {
            entity,
            power: AtomicCell::new(power),
            fuse: AtomicU32::new(fuse),
            block_state: AtomicCell::new(Block::TNT.default_state.id),
            owner: EntityReference::none(),
        }
    }

    #[must_use]
    pub fn block_state(&self) -> BlockStateId {
        self.block_state.load()
    }

    pub fn set_block_state(&self, state_id: BlockStateId) {
        self.block_state.store(state_id);
        self.entity.set_synced_data(
            lodatium_data::tracked_data::tnt::BLOCK_STATE_ID,
            VarInt(i32::from(state_id.as_u16())),
        );
    }

    pub(crate) fn is_about_to_explode(&self) -> bool {
        self.fuse.load(Relaxed) <= 1
    }

    /// Vanilla primed-TNT constructor: block centre plus the random launch impulse.
    pub fn primed(
        world: &Arc<World>,
        position: &BlockPos,
        fuse: u32,
        owner: Option<&Entity>,
    ) -> Arc<Self> {
        let pos = Vector3::new(
            f64::from(position.0.x) + 0.5,
            f64::from(position.0.y),
            f64::from(position.0.z) + 0.5,
        );
        let entity = Entity::new(world.clone(), pos, &EntityType::TNT);
        // TODO: vanilla rolls from `level.random`; same odds, not seed-reproducible.
        let rot = rand::random::<f64>() * TAU;
        entity
            .velocity
            .store(Vector3::new(-rot.sin() * 0.02, 0.2, -rot.cos() * 0.02));
        let tnt = Self::new(entity, Self::DEFAULT_POWER, fuse);
        tnt.owner.set_uuid(owner.map(|owner| owner.entity_uuid));
        Arc::new(tnt)
    }

    /// Vanilla `PrimedTnt.getRandomShortFuse`.
    #[must_use]
    pub fn random_short_fuse(fuse: u32) -> u32 {
        rand::random_range(0..(fuse / 4).max(1)) + fuse / 8
    }
}

impl EntityBase for TNTEntity {
    fn can_hit(&self) -> bool {
        !self.get_entity().is_removed()
    }

    /// Vanilla `PrimedTnt.addAdditionalSaveData`. Without it a chunk reload resets a
    /// nearly-detonated fuse and the TNT explodes late.
    fn write_custom_nbt(&self, nbt: &mut NbtCompound) {
        nbt.put_short("fuse", self.fuse.load(Relaxed) as i16);
        let state_id = self.block_state.load();
        let block = Block::from_state_id(state_id);
        let properties = block
            .properties(state_id)
            .map(|props| props.to_props())
            .unwrap_or_default();
        nbt.put_compound(
            "block_state",
            PaletteEntry::with_properties(block.to_resource_location(), properties)
                .to_nbt_compound(),
        );
        let power = self.power.load();
        if (power - Self::DEFAULT_POWER).abs() > f32::EPSILON {
            nbt.put_float("explosion_power", power);
        }
        self.owner.write_nbt(nbt, "owner");
    }

    /// Vanilla `PrimedTnt.readAdditionalSaveData`.
    fn read_custom_nbt(&self, nbt: &NbtCompound) {
        let fuse = nbt
            .get_numeric_short("fuse")
            .map_or(Self::DEFAULT_FUSE, |fuse| fuse.max(0) as u32);
        self.fuse.store(fuse, Relaxed);
        let state_id = nbt
            .get_compound("block_state")
            .and_then(|state| PaletteEntry::from_nbt_compound(state).ok())
            .and_then(|entry| BlockStateResolver::resolve_simple(&entry))
            .map_or(Block::TNT.default_state.id, |state| state.id);
        self.set_block_state(state_id);
        self.power.store(
            nbt.get_numeric_float("explosion_power")
                .unwrap_or(Self::DEFAULT_POWER)
                .clamp(0.0, 128.0),
        );
        self.owner.read_nbt(nbt, "owner");
    }

    fn tick(&self, caller: &dyn EntityBase, _server: &Server) {
        let entity = &self.entity;

        let mut velo = entity.velocity.load();
        velo.y -= self.get_gravity();
        entity.velocity.store(velo);

        entity.move_entity(caller, velo);
        entity.apply_effects_from_blocks(caller);

        // Read back what actually happened instead of reusing the pre-move value:
        // `move_entity` clamps on collision, and an explosion may have pushed us while we
        // were moving above. Air drag applies every tick, the ground factors on top of it.
        let drag = f64::from(AIR_DRAG);
        let velo = entity.velocity.load().multiply(drag, drag, drag);
        let velo = if entity.on_ground.load(Ordering::Relaxed) {
            velo.multiply(0.7, -0.5, 0.7)
        } else {
            velo
        };
        entity.velocity.store(velo);

        // Vanilla `setFuse` every tick; the tracker picks it up through `is_dirty`.
        let fuse = self.fuse.load(Relaxed).saturating_sub(1);
        self.fuse.store(fuse, Relaxed);
        entity.set_synced_data(
            lodatium_data::tracked_data::tnt::FUSE_ID,
            VarInt(fuse as i32),
        );

        if fuse == 0 {
            entity.remove();
            let world = entity.world.load_full();
            if world.level_info.load().game_rules.tnt_explodes {
                // Vanilla `PrimedTnt.explode`: `getY(0.0625)`.
                let pos = entity.pos.load();
                let y = f64::from(entity.entity_type.dimension[1]).mul_add(0.0625, pos.y);
                world.explode_from(
                    caller,
                    Vector3::new(pos.x, y, pos.z),
                    self.power.load(),
                    crate::world::ExplosionInteraction::Tnt,
                );
            }
        } else {
            entity.update_fluid_state(caller);
        }
    }

    fn init_data_tracker(&self) {
        self.entity.set_synced_data(
            lodatium_data::tracked_data::tnt::FUSE_ID,
            VarInt(self.fuse.load(Relaxed) as i32),
        );
        self.entity.set_synced_data(
            lodatium_data::tracked_data::tnt::BLOCK_STATE_ID,
            VarInt(i32::from(self.block_state.load().as_u16())),
        );
    }

    fn get_entity(&self) -> &Entity {
        &self.entity
    }

    fn get_living_entity(&self) -> Option<&LivingEntity> {
        None
    }

    fn get_gravity(&self) -> f64 {
        0.04
    }

    fn entity_bedrock_spawn_metadata(
        &self,
    ) -> Option<lodatium_protocol::bedrock::client::set_actor_data::SyncedActorDataList> {
        let mut meta =
            lodatium_protocol::bedrock::client::set_actor_data::SyncedActorDataList::new();
        let fuse = self.fuse.load(Ordering::Relaxed) as i32;
        meta.set(
            lodatium_protocol::bedrock::client::set_actor_data::entity_data_key::FUSE_TIME,
            lodatium_protocol::bedrock::client::set_actor_data::MetadataValue::Int(fuse),
        );
        Some(meta)
    }

    fn bedrock_y_offset(&self) -> f64 {
        0.49
    }

    fn cast_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::TNTEntity;
    use crate::entity::{Entity, EntityBase};
    use crate::world::Explosion;
    use lodatium_data::Block;
    use lodatium_data::entity::EntityType;
    use lodatium_nbt::compound::NbtCompound;
    use lodatium_util::math::vector3::Vector3;
    use std::sync::Arc;
    use std::sync::atomic::Ordering::Relaxed;

    #[tokio::test]
    async fn tnt_saves_and_restores_block_state_and_owner_credit()
    -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let world = crate::entity::ai::test_support::world(&folder);
        let owner = crate::entity::r#type::from_type(
            &EntityType::COW,
            Vector3::new(0.0, 64.0, 0.0),
            &world,
            uuid::Uuid::new_v4(),
        );
        world.spawn_entity(owner.clone());

        let tnt = Arc::new(TNTEntity::new(
            Entity::new(
                world.clone(),
                Vector3::new(0.5, 64.0, 0.5),
                &EntityType::TNT,
            ),
            6.5,
            25,
        ));
        tnt.set_block_state(Block::STONE.default_state.id);
        tnt.owner.set_uuid(Some(owner.get_entity().entity_uuid));

        let mut nbt = NbtCompound::new();
        tnt.write_custom_nbt(&mut nbt);

        let reloaded = Arc::new(TNTEntity::new(
            Entity::new(
                world.clone(),
                Vector3::new(0.5, 64.0, 0.5),
                &EntityType::TNT,
            ),
            TNTEntity::DEFAULT_POWER,
            TNTEntity::DEFAULT_FUSE,
        ));
        reloaded.read_custom_nbt(&nbt);

        assert_eq!(reloaded.fuse.load(Relaxed), 25);
        assert!((reloaded.power.load() - 6.5).abs() < 1.0e-5);
        assert_eq!(reloaded.block_state(), Block::STONE.default_state.id);
        assert_eq!(
            Explosion::source_owner(reloaded.as_ref()).map(|e| e.get_entity().entity_uuid),
            Some(owner.get_entity().entity_uuid)
        );
        world.level.shutdown().await;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn survival_flint_and_steel_tnt_drops_diamond_ore_xp()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::block::{
            BlockBehaviour, BlockHitResult, UseWithItemArgs, blocks::tnt::TNTBlock,
        };
        use crate::entity::ai::test_support::{java_sound_recipient, server as test_server};
        use crate::entity::experience_orb::ExperienceOrbEntity;
        use lodatium_data::BlockDirection;
        use lodatium_data::data_component_impl::EquipmentSlot;
        use lodatium_data::dimension::Dimension;
        use lodatium_data::item::Item;
        use lodatium_data::item_stack::ItemStack;
        use lodatium_util::GameMode;
        use lodatium_util::math::position::BlockPos;
        use lodatium_world::chunk::ChunkData;
        use lodatium_world::world::BlockFlags;

        let folder = tempfile::tempdir()?;
        let server = test_server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = java_sound_recipient(&server, &world, "TntXpPlayer")?;
        player.gamemode.store(GameMode::Survival);

        let tnt_pos = BlockPos::new(0, 64, 0);
        let ore_pos = BlockPos::new(1, 64, 0);
        world.level.loaded_chunks.insert(
            tnt_pos.chunk_position(),
            ChunkData::empty_sync(tnt_pos.chunk_position().x, tnt_pos.chunk_position().y),
        );
        world.set_block_state(
            &tnt_pos,
            Block::TNT.default_state.id,
            BlockFlags::NOTIFY_ALL,
        );
        world.set_block_state(
            &ore_pos,
            Block::DIAMOND_ORE.default_state.id,
            BlockFlags::NOTIFY_ALL,
        );

        let mut flint = ItemStack::new(1, &Item::FLINT_AND_STEEL);
        let cursor = Vector3::new(0.5, 1.0, 0.5);
        let res = TNTBlock.use_with_item(UseWithItemArgs {
            server: &server,
            world: &world,
            block: &Block::TNT,
            position: &tnt_pos,
            player: &player,
            hit: &BlockHitResult {
                face: &BlockDirection::Up,
                cursor_pos: &cursor,
            },
            item_stack: &mut flint,
            equipment_slot: &EquipmentSlot::MAIN_HAND,
        });
        assert!(res.consumes_action());

        let tnt = world
            .entities
            .load()
            .iter()
            .find(|e| e.cast_any().is::<TNTEntity>())
            .cloned()
            .ok_or("primed TNT entity was not spawned")?;
        let tnt_entity = tnt
            .cast_any()
            .downcast_ref::<TNTEntity>()
            .ok_or("entity downcast failed")?;
        tnt_entity.fuse.store(1, Relaxed);
        tnt.tick(tnt.as_ref(), &server);

        assert_eq!(world.get_block(&ore_pos), &Block::AIR);
        let xp_orbs = world
            .entities
            .load()
            .iter()
            .filter(|e| e.cast_any().is::<ExperienceOrbEntity>())
            .count();
        assert!(
            xp_orbs > 0,
            "expected XP orbs from TNT breaking diamond ore"
        );

        server.shutdown().await;
        Ok(())
    }
}
