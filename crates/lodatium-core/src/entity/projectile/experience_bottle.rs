use crate::entity::projectile::{read_item_nbt, write_item_nbt};
use lodatium_nbt::compound::NbtCompound;
use std::sync::RwLock;
use std::sync::atomic::Ordering;

use crate::entity::experience_orb::ExperienceOrbEntity;
use crate::entity::projectile::owner::ProjectileOwner;
use crate::entity::projectile::{ProjectileHit, ThrownItemEntity};
use crate::entity::{Entity, EntityBase};
use crate::plugin::api::events::entity::exp_bottle::ExpBottleEvent;
use crate::server::Server;
use lodatium_data::item::Item;
use lodatium_data::item_stack::ItemStack;
use lodatium_data::world::WorldEvent;
use lodatium_protocol::codec::item_stack_seralizer::ItemStackSerializer;
use lodatium_util::math::position::BlockPos;
use rand::RngExt;

const GRAVITY: f64 = 0.07;
const WATER_COLOR: i32 = -13_083_194; // 0xFF385DC6

pub struct ExperienceBottleEntity {
    pub thrown: ThrownItemEntity,
    pub item_stack: RwLock<ItemStack>,
}

impl ExperienceBottleEntity {
    pub fn new(entity: Entity) -> Self {
        Self {
            thrown: ThrownItemEntity {
                entity,
                owner: ProjectileOwner::none(),
                gravity: GRAVITY,
            },
            item_stack: RwLock::new(ItemStack::new(1, &Item::EXPERIENCE_BOTTLE)),
        }
    }

    pub fn new_shot(entity: Entity, shooter: &Entity) -> Self {
        Self {
            thrown: ThrownItemEntity::new(entity, shooter, GRAVITY),
            item_stack: RwLock::new(ItemStack::new(1, &Item::EXPERIENCE_BOTTLE)),
        }
    }

    pub fn set_item_stack(&self, item_stack: ItemStack) {
        let mut write = self
            .item_stack
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *write = item_stack;
    }
}

impl EntityBase for ExperienceBottleEntity {
    fn clear_motion_on_chunk_load(&self) {}

    fn write_custom_nbt(&self, nbt: &mut NbtCompound) {
        let stack = self
            .item_stack
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        write_item_nbt(nbt, "Item", &stack);
    }

    fn read_custom_nbt(&self, nbt: &NbtCompound) {
        *self
            .item_stack
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            read_item_nbt(nbt, "Item", &Item::EXPERIENCE_BOTTLE).copy_with_count(1);
        self.init_data_tracker();
    }

    fn get_projectile_owner(&self) -> Option<&ProjectileOwner> {
        Some(&self.thrown.owner)
    }

    fn init_data_tracker(&self) {
        let entity = self.get_entity();
        let stack = self
            .item_stack
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        entity.set_synced_data(
            lodatium_data::tracked_data::experience_bottle::ITEM_STACK,
            ItemStackSerializer::from(stack.clone()),
        );
    }

    fn tick(&self, caller: &dyn EntityBase, server: &Server) {
        self.thrown.process_tick(caller, server);
    }

    fn get_entity(&self) -> &Entity {
        self.thrown.get_entity()
    }

    fn get_living_entity(&self) -> Option<&crate::entity::living::LivingEntity> {
        None
    }

    fn on_hit(&self, hit: ProjectileHit) {
        let entity = self.get_entity();
        let world = entity.world.load();
        let hit_pos = hit.hit_pos();
        let block_pos = BlockPos::floored(hit_pos.x, hit_pos.y, hit_pos.z);

        let mut rng = rand::rng();
        let xp_count = 3 + rng.random_range(0..5) + rng.random_range(0..5);
        let mut event = ExpBottleEvent::new(entity.entity_id, xp_count, block_pos, true);
        if let Some(server) = world.server.upgrade() {
            event = server.plugin_manager.fire_blocking(&server, event);
        }
        if event.cancelled {
            return;
        }

        if event.show_effect {
            world.sync_world_event(
                WorldEvent::ParticlesSpellPotionSplash,
                block_pos,
                WATER_COLOR,
            );
            if !entity.silent.load(Ordering::Relaxed) {
                world.sync_world_event(WorldEvent::SoundSpellPotionSplash, block_pos, 0);
            }
        }

        let experience = u32::try_from(event.experience).unwrap_or(0);
        ExperienceOrbEntity::spawn(&world, hit_pos, experience);
    }

    fn cast_any(&self) -> &dyn std::any::Any {
        self
    }
}
