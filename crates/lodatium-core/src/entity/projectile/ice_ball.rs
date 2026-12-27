use crate::entity::projectile::{read_item_nbt, write_item_nbt};
use lodatium_nbt::compound::NbtCompound;
use std::sync::RwLock;

use lodatium_data::damage::DamageType;
use lodatium_data::entity::EntityStatus;
use lodatium_data::item::Item;
use lodatium_data::item_stack::ItemStack;
use lodatium_data::sound::{Sound, SoundCategory};
use lodatium_protocol::bedrock::server::actor_event::ActorEventID;
use lodatium_protocol::codec::item_stack_seralizer::ItemStackSerializer;
use rand::RngExt;

use crate::entity::projectile::owner::ProjectileOwner;
use crate::entity::projectile::{ProjectileHit, ThrownItemEntity};
use crate::entity::{Entity, EntityBase};
use crate::server::Server;

const GRAVITY: f64 = 0.03;
const BASE_DAMAGE: f32 = 1.3;

pub struct IceBallEntity {
    pub thrown: ThrownItemEntity,
    pub item_stack: RwLock<ItemStack>,
}

impl IceBallEntity {
    pub fn new(entity: Entity) -> Self {
        let thrown = ThrownItemEntity {
            entity,
            owner: ProjectileOwner::none(),
            gravity: GRAVITY,
        };
        Self {
            thrown,
            item_stack: RwLock::new(ItemStack::new(1, &Item::ICE_BALL)),
        }
    }

    pub fn new_shot(entity: Entity, shooter: &Entity) -> Self {
        let thrown = ThrownItemEntity::new(entity, shooter, GRAVITY);
        Self {
            thrown,
            item_stack: RwLock::new(ItemStack::new(1, &Item::ICE_BALL)),
        }
    }

    pub fn set_item_stack(&self, item_stack: ItemStack) {
        *self
            .item_stack
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = item_stack;
    }

    #[must_use]
    pub fn item(&self) -> ItemStack {
        self.item_stack
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn get_damage(&self) -> f32 {
        let pow = self.thrown.entity.velocity.load().length() as f32;
        (pow * BASE_DAMAGE).clamp(0.0, 2.147_483_6E9).ceil()
    }
}

impl EntityBase for IceBallEntity {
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
            read_item_nbt(nbt, "Item", &Item::ICE_BALL).copy_with_count(1);
        self.init_data_tracker();
    }

    fn get_projectile_owner(&self) -> Option<&ProjectileOwner> {
        Some(&self.thrown.owner)
    }

    fn init_data_tracker(&self) {
        self.get_entity().set_synced_data(
            lodatium_data::tracked_data::ice_ball::ITEM_STACK,
            ItemStackSerializer::from(self.item()),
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

    fn cast_any(&self) -> &dyn std::any::Any {
        self
    }

    fn on_hit(&self, hit: ProjectileHit) {
        let world = self.get_entity().world.load();

        if let ProjectileHit::Entity { ref entity, .. } = hit {
            let owner = self.thrown.owner.get(&world);
            let damage = self.get_damage();
            let was_hurt = entity.damage_with_context(
                entity.as_ref(),
                damage,
                DamageType::THROWN,
                None,
                Some(self),
                owner.as_deref(),
            );
            if was_hurt && damage > 0.0 && entity.get_living_entity().is_some() {
                crate::enchantment::EnchantmentHelper::on_post_attack_with_item_source(
                    entity.as_ref(),
                    Some(&self.item()),
                    owner.as_deref(),
                    Some(self),
                    DamageType::THROWN,
                );
            }
        }

        world.send_entity_status(self.get_entity(), EntityStatus::Death, ActorEventID::Death);
        if !self.get_entity().is_silent() {
            world.play_sound_fine(
                Sound::EntityIceBallBreak,
                SoundCategory::Neutral,
                &hit.hit_pos(),
                0.5,
                0.4 / (rand::rng().random::<f32>() * 0.4 + 0.8),
            );
        }
    }
}
