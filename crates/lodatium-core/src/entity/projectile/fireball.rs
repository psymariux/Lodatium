use crate::entity::projectile::owner::ProjectileOwner;
use std::sync::RwLock;
use std::sync::atomic::Ordering;

use lodatium_data::damage::DamageType;
use lodatium_data::item::Item;
use lodatium_data::item_stack::ItemStack;
use lodatium_nbt::compound::NbtCompound;
use lodatium_protocol::codec::item_stack_seralizer::ItemStackSerializer;
use lodatium_util::math::atomic_f32::AtomicF32;
use lodatium_util::math::vector3::Vector3;

use crate::{
    entity::{
        Entity, EntityBase,
        projectile::{
            HurtingProjectile, ProjectileHit, ThrownItemEntity, read_item_nbt, write_item_nbt,
        },
    },
    server::Server,
};

pub const DEFAULT_EXPLOSION_POWER: f32 = 1.0;

pub struct FireballEntity {
    pub thrown: HurtingProjectile,
    pub item_stack: RwLock<ItemStack>,
    pub explosion_power: AtomicF32,
}

impl FireballEntity {
    fn explode(&self) {
        let world = self.get_entity().world.load_full();
        let explosion = crate::world::Explosion::new(
            self.get_explosion_power(),
            self.get_entity().pos.load(),
            world.get_block_interaction(crate::world::ExplosionInteraction::Mob),
        )
        .with_source(self)
        .with_fire(world.level_info.load().game_rules.mob_griefing);
        world.run_explosion(&explosion);
    }

    #[must_use]
    pub fn new(entity: Entity) -> Self {
        let thrown = ThrownItemEntity {
            entity,
            owner: ProjectileOwner::none(),
            gravity: 0.0,
        };
        Self::from_projectile(thrown)
    }

    /// Keeps the position of `entity`, the shooter places its fireballs itself.
    #[must_use]
    pub fn new_shot(entity: Entity, shooter: &Entity, direction: Vector3<f64>) -> Self {
        let fireball = Self::from_projectile(ThrownItemEntity::owned(entity, shooter, 0.0));
        fireball.thrown.assign_directional_movement(direction);
        fireball
    }

    fn from_projectile(thrown: ThrownItemEntity) -> Self {
        Self {
            thrown: HurtingProjectile::new(thrown, HurtingProjectile::DEFAULT_ACCELERATION_POWER),
            item_stack: RwLock::new(Self::get_default_item()),
            explosion_power: AtomicF32::new(DEFAULT_EXPLOSION_POWER),
        }
    }

    #[must_use]
    pub fn get_default_item() -> ItemStack {
        ItemStack::new(1, &Item::FIRE_CHARGE)
    }

    pub fn get_item(&self) -> ItemStack {
        self.item_stack
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn set_item(&self, source: ItemStack) {
        let new_item = if source.item_count == 0 {
            Self::get_default_item()
        } else {
            let mut item = source;
            item.item_count = 1;
            item
        };
        *self
            .item_stack
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = new_item.clone();

        self.get_entity().set_synced_data(
            lodatium_data::tracked_data::fireball::ITEM_STACK,
            ItemStackSerializer::from(new_item),
        );
    }

    pub fn get_explosion_power(&self) -> f32 {
        self.explosion_power.load(Ordering::Relaxed)
    }

    pub fn set_explosion_power(&self, power: f32) {
        self.explosion_power.store(power, Ordering::Relaxed);
    }
}

impl EntityBase for FireballEntity {
    fn clear_motion_on_chunk_load(&self) {}

    fn can_hit(&self) -> bool {
        super::is_redirectable(self.get_entity())
    }

    fn get_projectile_owner(&self) -> Option<&ProjectileOwner> {
        Some(&self.thrown.owner)
    }

    fn on_deflection(&self, by_attack: bool) {
        self.thrown.on_deflection(by_attack);
    }

    fn projectile_acceleration_power(&self) -> Option<f64> {
        Some(self.thrown.acceleration_power())
    }

    fn write_custom_nbt(&self, nbt: &mut NbtCompound) {
        self.thrown.write_nbt(nbt);
        write_item_nbt(nbt, "Item", &self.get_item());
        nbt.put_byte("ExplosionPower", self.get_explosion_power() as i8);
    }

    fn read_custom_nbt(&self, nbt: &NbtCompound) {
        self.thrown.read_nbt(nbt);
        self.set_item(read_item_nbt(nbt, "Item", &Item::FIRE_CHARGE));
        self.set_explosion_power(f32::from(
            nbt.get_numeric_byte("ExplosionPower").unwrap_or(1),
        ));
    }

    fn init_data_tracker(&self) {
        let entity = self.get_entity();
        let stack = self
            .item_stack
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        entity.set_synced_data(
            lodatium_data::tracked_data::fireball::ITEM_STACK,
            ItemStackSerializer::from(stack.clone()),
        );
    }

    fn tick(&self, caller: &dyn EntityBase, server: &Server) {
        self.thrown.process_tick(
            caller,
            server,
            HurtingProjectile::INERTIA,
            HurtingProjectile::LIQUID_INERTIA,
            true,
            |_| true,
            || self.explode(),
        );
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
        if let ProjectileHit::Entity {
            ref entity,
            hit_pos,
            ..
        } = hit
        {
            let owner = self.thrown.owner.get(&world);
            let damage_type = if owner.is_some() {
                DamageType::FIREBALL
            } else {
                DamageType::UNATTRIBUTED_FIREBALL
            };
            entity.damage_with_context(
                entity.as_ref(),
                6.0,
                damage_type,
                Some(hit_pos),
                Some(self),
                owner.as_deref(),
            );
            crate::enchantment::EnchantmentHelper::do_post_attack_effects(
                entity.as_ref(),
                owner.as_deref(),
                Some(self),
                damage_type,
            );
        }

        self.explode();
    }
}
