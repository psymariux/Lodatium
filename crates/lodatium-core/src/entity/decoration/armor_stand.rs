use lodatium_data::block_state::PistonBehavior;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, AtomicI64, AtomicU8, Ordering};

use crate::entity::player::Player;
use crate::entity::{Entity, EntityBase, interact_with_shears, living::LivingEntity};
use crate::plugin::api::events::player::player_armor_stand_manipulate::PlayerArmorStandManipulateEvent;
use crate::world::game_event::GameEventContext;
use crossbeam::atomic::AtomicCell;
use lodatium_data::item_stack::ItemStack;
use lodatium_data::{
    Block,
    attributes::Attributes,
    damage::DamageType,
    data_component_impl::{CustomNameImpl, EquipmentSlot, EquipmentType, EquippableImpl},
    entity::{EntityStatus, EntityType},
    game_event::GameEvent,
    item::Item,
    sound::{Sound, SoundCategory},
    tag::{self, Taggable},
    tracked_data::{TrackedData, armor_stand as data},
};
use lodatium_nbt::{compound::NbtCompound, tag::NbtTag};
use lodatium_protocol::bedrock::server::actor_event::ActorEventID;
use lodatium_util::Hand;
use lodatium_util::math::{
    boundingbox::EntityDimensions, euler_angle::EulerAngle, position::BlockPos, vector3::Vector3,
};

const FEET_OFFSET: f64 = 0.1;
const CHEST_OFFSET: f64 = 0.9;
const LEGS_OFFSET: f64 = 0.4;
const HEAD_OFFSET: f64 = 1.6;
const DISABLE_TAKING_OFFSET: i32 = 8;
const DISABLE_PUTTING_OFFSET: i32 = 16;

/// Vanilla `EquipmentSlot.VALUES`.
const SLOTS: [EquipmentSlot; 8] = [
    EquipmentSlot::MAIN_HAND,
    EquipmentSlot::OFF_HAND,
    EquipmentSlot::FEET,
    EquipmentSlot::LEGS,
    EquipmentSlot::CHEST,
    EquipmentSlot::HEAD,
    EquipmentSlot::BODY,
    EquipmentSlot::SADDLE,
];

#[derive(Debug, Clone, Copy)]
pub struct PackedRotation {
    pub head: EulerAngle,
    pub body: EulerAngle,
    pub left_arm: EulerAngle,
    pub right_arm: EulerAngle,
    pub left_leg: EulerAngle,
    pub right_leg: EulerAngle,
}

impl Default for PackedRotation {
    fn default() -> Self {
        Self {
            head: EulerAngle::new(0.0, 0.0, 0.0),
            body: EulerAngle::new(0.0, 0.0, 0.0),
            left_arm: EulerAngle::new(-10.0, 0.0, -10.0),
            right_arm: EulerAngle::new(-15.0, 0.0, 10.0),
            left_leg: EulerAngle::new(-1.0, 0.0, -1.0),
            right_leg: EulerAngle::new(1.0, 0.0, 1.0),
        }
    }
}

impl PackedRotation {
    const fn parts(&self) -> [(&'static str, TrackedData, EulerAngle); 6] {
        [
            ("Head", data::DATA_HEAD_POSE, self.head),
            ("Body", data::DATA_BODY_POSE, self.body),
            ("LeftArm", data::DATA_LEFT_ARM_POSE, self.left_arm),
            ("RightArm", data::DATA_RIGHT_ARM_POSE, self.right_arm),
            ("LeftLeg", data::DATA_LEFT_LEG_POSE, self.left_leg),
            ("RightLeg", data::DATA_RIGHT_LEG_POSE, self.right_leg),
        ]
    }
}

impl From<PackedRotation> for NbtTag {
    fn from(val: PackedRotation) -> Self {
        let mut compound = NbtCompound::new();
        // Vanilla's codec leaves out a part that has its default pose.
        for ((key, _, angle), (_, _, default)) in val
            .parts()
            .into_iter()
            .zip(PackedRotation::default().parts())
        {
            if angle != default {
                compound.put(key, angle);
            }
        }
        Self::Compound(compound)
    }
}

impl From<&NbtCompound> for PackedRotation {
    fn from(compound: &NbtCompound) -> Self {
        let read = |key, default| {
            let Some([x, y, z]) = compound.get_list(key) else {
                return default;
            };
            let (Some(x), Some(y), Some(z)) = (
                x.as_numeric_float(),
                y.as_numeric_float(),
                z.as_numeric_float(),
            ) else {
                return default;
            };
            let finite = |angle: f32| if angle.is_finite() { angle } else { 0.0 };
            EulerAngle::new(finite(x), finite(y), finite(z))
        };
        let default = Self::default();

        Self {
            head: read("Head", default.head),
            body: read("Body", default.body),
            left_arm: read("LeftArm", default.left_arm),
            right_arm: read("RightArm", default.right_arm),
            left_leg: read("LeftLeg", default.left_leg),
            right_leg: read("RightLeg", default.right_leg),
        }
    }
}

pub struct ArmorStandEntity {
    pub(crate) last_damage: std::sync::OnceLock<super::LastDamage>,
    living_entity: LivingEntity,

    armor_stand_flags: AtomicU8,
    last_hit_time: AtomicI64,
    disabled_slots: AtomicI32,

    rotation: AtomicCell<PackedRotation>,
}

impl ArmorStandEntity {
    pub fn new(entity: Entity) -> Self {
        let living_entity = LivingEntity::new(entity);
        let packed_rotation = PackedRotation::default();

        let synched_data = &living_entity.entity.synched_data;
        synched_data.define(data::DATA_CLIENT_FLAGS, 0i8);
        for (_, tracked, angle) in packed_rotation.parts() {
            synched_data.define(tracked, angle);
        }

        Self {
            last_damage: std::sync::OnceLock::new(),
            living_entity,
            armor_stand_flags: AtomicU8::new(0),
            last_hit_time: AtomicI64::new(0),
            disabled_slots: AtomicI32::new(0),
            rotation: AtomicCell::new(packed_rotation),
        }
    }

    pub fn set_small(&self, small: bool) {
        self.set_bit_field(ArmorStandFlags::Small, small);
    }

    pub fn is_small(&self) -> bool {
        (self.armor_stand_flags.load(Ordering::Relaxed) & ArmorStandFlags::Small as u8) != 0
    }

    pub fn set_show_arms(&self, show_arms: bool) {
        self.set_bit_field(ArmorStandFlags::ShowArms, show_arms);
    }

    pub fn should_show_arms(&self) -> bool {
        (self.armor_stand_flags.load(Ordering::Relaxed) & ArmorStandFlags::ShowArms as u8) != 0
    }

    pub fn set_hide_base_plate(&self, hide_base_plate: bool) {
        self.set_bit_field(ArmorStandFlags::HideBasePlate, hide_base_plate);
    }

    pub fn should_show_base_plate(&self) -> bool {
        (self.armor_stand_flags.load(Ordering::Relaxed) & ArmorStandFlags::HideBasePlate as u8) == 0
    }

    pub fn set_marker(&self, marker: bool) {
        self.set_bit_field(ArmorStandFlags::Marker, marker);
    }

    pub fn is_marker(&self) -> bool {
        (self.armor_stand_flags.load(Ordering::Relaxed) & ArmorStandFlags::Marker as u8) != 0
    }

    fn set_bit_field(&self, bit_field: ArmorStandFlags, set: bool) {
        let bit = bit_field as u8;
        let flags = if set {
            self.armor_stand_flags.fetch_or(bit, Ordering::Relaxed) | bit
        } else {
            self.armor_stand_flags.fetch_and(!bit, Ordering::Relaxed) & !bit
        };
        let entity = self.get_entity();
        entity.set_synced_data(data::DATA_CLIENT_FLAGS, flags as i8);
        entity.no_physics.store(self.is_marker(), Ordering::Relaxed);
        self.update_dimensions();
    }

    /// Vanilla `ArmorStand.getDefaultDimensions`: a marker has no size, a small stand half.
    fn update_dimensions(&self) {
        let dimensions = if self.is_marker() {
            EntityDimensions::new(0.0, 0.0, 0.0)
        } else if self.is_small() {
            let size = Entity::type_dimensions(&EntityType::ARMOR_STAND).scale(0.5);
            EntityDimensions::new(size.width, size.height, 0.9875)
        } else {
            Entity::type_dimensions(&EntityType::ARMOR_STAND)
        };
        // Vanilla `ArmorStand.refreshDimensions` keeps the position, even when it grows.
        let entity = self.get_entity();
        entity.default_dimensions.store(Some(dimensions));
        entity.refresh_dimensions_without_relocation();
    }

    pub fn can_use_slot(&self, slot: &EquipmentSlot) -> bool {
        !matches!(slot, EquipmentSlot::Body(_) | EquipmentSlot::Saddle(_))
            && !self.is_slot_disabled(slot)
    }

    pub fn is_slot_disabled(&self, slot: &EquipmentSlot) -> bool {
        self.has_disabled_bit(slot, 0)
            || (slot.slot_type() == EquipmentType::Hand && !self.should_show_arms())
    }

    /// The bit of `DisabledSlots` for `slot`, in the group starting at `offset`.
    fn has_disabled_bit(&self, slot: &EquipmentSlot, offset: i32) -> bool {
        self.disabled_slots.load(Ordering::Relaxed) & (1 << (slot.get_slot_index() + offset)) != 0
    }

    pub fn set_slot_disabled(&self, slot: &EquipmentSlot, disabled: bool) {
        let slot_bit = 1 << slot.get_slot_index();
        if disabled {
            self.disabled_slots.fetch_or(slot_bit, Ordering::Relaxed);
        } else {
            self.disabled_slots.fetch_and(!slot_bit, Ordering::Relaxed);
        }
    }

    pub fn is_invisible(&self) -> bool {
        self.get_entity().invisible.load(Ordering::Relaxed)
    }

    pub fn pack_rotation(&self) -> PackedRotation {
        self.rotation.load()
    }

    pub fn unpack_rotation(&self, packed: &PackedRotation) {
        self.rotation.store(packed.to_owned());
        for (_, tracked, angle) in packed.parts() {
            self.get_entity().set_synced_data(tracked, angle);
        }
    }

    fn item_in(&self, slot: &EquipmentSlot) -> ItemStack {
        self.living_entity
            .entity_equipment
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(slot)
    }

    /// Vanilla `ArmorStand.getClickedSlot`, from the height of the click above the feet.
    fn clicked_slot(&self, height: f64) -> EquipmentSlot {
        let small = self.is_small();
        let age_scale = if small { 0.5 } else { 1.0 };
        let y = height / (self.living_entity.get_attribute_value(&Attributes::SCALE) * age_scale);
        let has = |slot: &EquipmentSlot| !self.item_in(slot).is_empty();
        let pick = |small_value: f64, value: f64| if small { small_value } else { value };

        if y >= FEET_OFFSET && y < FEET_OFFSET + pick(0.8, 0.45) && has(&EquipmentSlot::FEET) {
            EquipmentSlot::FEET
        } else if y >= CHEST_OFFSET + pick(0.3, 0.0)
            && y < CHEST_OFFSET + pick(1.0, 0.7)
            && has(&EquipmentSlot::CHEST)
        {
            EquipmentSlot::CHEST
        } else if y >= LEGS_OFFSET && y < LEGS_OFFSET + pick(1.0, 0.8) && has(&EquipmentSlot::LEGS)
        {
            EquipmentSlot::LEGS
        } else if y >= HEAD_OFFSET && has(&EquipmentSlot::HEAD) {
            EquipmentSlot::HEAD
        } else if !has(&EquipmentSlot::MAIN_HAND) && has(&EquipmentSlot::OFF_HAND) {
            EquipmentSlot::OFF_HAND
        } else {
            EquipmentSlot::MAIN_HAND
        }
    }

    /// Vanilla `ArmorStand.swapItem`: trades `held` for what the stand has in `slot`.
    fn swap_item(&self, player: &Arc<Player>, slot: &EquipmentSlot, held: &mut ItemStack) -> bool {
        let refused = |current: &ItemStack| {
            let offset = if current.is_empty() {
                DISABLE_PUTTING_OFFSET
            } else {
                DISABLE_TAKING_OFFSET
            };
            self.has_disabled_bit(slot, offset)
        };
        if refused(&self.item_in(slot)) {
            return false;
        }

        let entity = self.get_entity();
        if let Some(server) = entity.world.load().server.upgrade() {
            let event = PlayerArmorStandManipulateEvent {
                player: player.clone(),
                armor_stand_id: entity.entity_id,
                slot: slot.discriminant() as u8,
                cancelled: false,
            };
            if server
                .plugin_manager
                .fire_blocking(&server, event)
                .cancelled
            {
                return true;
            }
        }

        // One lock for the check and the trade, so two players cannot take the same item.
        let (previous, equipped) = {
            let mut equipment = self
                .living_entity
                .entity_equipment
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let current = equipment.get(slot);
            if entity.is_removed() || refused(&current) || (current.is_empty() && held.is_empty()) {
                return false;
            }
            let equipped = if player.is_creative() && current.is_empty() {
                held.copy_with_count(1)
            } else if held.is_empty() || held.item_count <= 1 {
                std::mem::replace(held, current.clone())
            } else if current.is_empty() {
                held.split(1)
            } else {
                return false;
            };
            equipment.put(slot, equipped.clone());
            (current, equipped)
        };
        self.on_equip_item(slot, &previous, &equipped);
        true
    }

    /// Vanilla `LivingEntity.onEquipItem`, then the equipment packets.
    fn on_equip_item(&self, slot: &EquipmentSlot, previous: &ItemStack, stack: &ItemStack) {
        let entity = self.get_entity();
        if !previous.are_items_and_components_equal(stack)
            && !entity.first_tick.load(Ordering::Relaxed)
        {
            let world = entity.world.load();
            let pos = entity.pos.load();
            let equippable = stack.get_data_component::<EquippableImpl>();
            if !entity.is_silent()
                && let Some(equippable) = equippable
                && equippable.slot == slot
                && let Some(sound) = &equippable.equip_sound
            {
                world.play_sound_event(sound, SoundCategory::Neutral, &pos);
            }
            let event = if equippable.is_some() {
                GameEvent::Equip
            } else {
                GameEvent::Unequip
            };
            world.emit_game_event_with_context(
                event.name(),
                pos,
                &GameEventContext::new(Some(self), None),
            );
        }
        self.living_entity
            .send_equipment_changes(&[(slot.clone(), stack.clone())]);
    }

    /// Vanilla `Block.popResource`.
    fn pop_resource(&self, pos: BlockPos, stack: ItemStack) {
        let world = self.get_entity().world.load_full();
        if world.level_info.load().game_rules.block_drops {
            world.drop_stack(&pos, stack);
        }
    }

    /// Vanilla `brokenByAnything`: the sound and everything the stand wears.
    fn broken_by_anything(&self) {
        self.play_broken_sound();

        let mut worn = std::mem::take(
            &mut self
                .living_entity
                .entity_equipment
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .equipment,
        );
        let above = self.get_entity().block_pos.load().up();
        for stack in SLOTS.iter().filter_map(|slot| worn.remove(slot)) {
            if !stack.is_empty() && !crate::entity::living::prevents_equipment_drop(&stack) {
                self.pop_resource(above, stack);
            }
        }
    }

    /// Vanilla `brokenByPlayer`.
    fn broken_by_player(&self) {
        let entity = self.get_entity();
        let mut item = ItemStack::new(1, &Item::ARMOR_STAND);
        if let Some(name) = entity.custom_name.load().as_ref() {
            item.set_data_component(CustomNameImpl { name: name.clone() });
        }
        self.pop_resource(entity.block_pos.load(), item);
        self.broken_by_anything();
    }

    fn play_broken_sound(&self) {
        let entity = self.get_entity();
        entity.world.load().play_sound(
            Sound::EntityArmorStandBreak,
            SoundCategory::Neutral,
            &entity.pos.load(),
        );
    }

    /// Removes the stand as killed. `false` when something else already did, so it drops once.
    fn remove_as_killed(&self, cause: Option<&dyn EntityBase>) -> bool {
        super::kill_with_damage(self, &self.last_damage, cause)
    }

    fn emit_damage_event(&self, cause: Option<&dyn EntityBase>) {
        let entity = self.get_entity();
        entity.world.load().emit_game_event_with_context(
            GameEvent::EntityDamage.name(),
            entity.pos.load(),
            &GameEventContext::new(cause, None),
        );
    }

    /// Vanilla `causeDamage`: fire wears the stand down until it breaks.
    fn cause_damage(&self, amount: f32, cause: Option<&dyn EntityBase>) {
        let health = self.living_entity.health.load() - amount;
        if health <= 0.5 {
            if self.remove_as_killed(cause) {
                self.broken_by_anything();
            }
        } else {
            self.living_entity.set_health(health);
            self.emit_damage_event(cause);
        }
    }

    /// Spawns break particles at the armor stand's position.
    fn spawn_break_particles(entity: &Entity) {
        let world = entity.world.load();
        let pos = entity.pos.load();
        let width = entity.width();
        let height = entity.height();

        // ArmorStand.showBreakingParticles
        world.spawn_block_particle(
            Vector3::new(pos.x, pos.y + f64::from(height) / 1.5, pos.z),
            Vector3::new(width / 4.0, height / 4.0, width / 4.0),
            0.05,
            10,
            Block::OAK_PLANKS.default_state.id.as_u16(),
        );
    }
}

impl EntityBase for ArmorStandEntity {
    fn ignore_explosion(
        &self,
        explosion: &crate::world::Explosion<'_>,
        world: &crate::world::World,
    ) -> bool {
        self.is_invisible() || !explosion.should_affect_blocklike_entities(world)
    }

    fn piston_push_reaction(&self) -> PistonBehavior {
        if self.is_marker() {
            PistonBehavior::Ignore
        } else {
            PistonBehavior::Normal
        }
    }

    fn can_hit(&self) -> bool {
        !self.get_entity().is_removed() && !self.is_marker()
    }

    fn can_be_seen_by_anyone(&self) -> bool {
        !self.is_invisible() && !self.is_marker()
    }

    fn is_effective_ai(&self) -> bool {
        !self.is_marker() && !self.get_entity().has_no_gravity()
    }

    fn is_ignoring_block_triggers(&self) -> bool {
        self.is_marker()
    }

    /// Vanilla `ArmorStand.pushEntities`: only a rideable minecart, and only up close.
    fn pushes_entity(&self, other: &dyn EntityBase) -> bool {
        let other = other.get_entity();
        other.entity_type == &EntityType::MINECART
            && self
                .get_entity()
                .pos
                .load()
                .squared_distance_to_vec(&other.pos.load())
                <= 0.2
    }

    fn on_lightning_strike(
        &self,
        _caller: &dyn EntityBase,
        _lightning: &crate::entity::lightning::LightningBoltEntity,
    ) {
    }

    fn get_pick_result(&self) -> Option<ItemStack> {
        Some(ItemStack::new(1, &Item::ARMOR_STAND))
    }

    fn uses_interact_at(&self) -> bool {
        true
    }

    fn interact_with_hand(
        &self,
        player: &Arc<Player>,
        item_stack: &mut ItemStack,
        hand: Hand,
    ) -> Option<bool> {
        // A caller without a click position counts as a click at the feet.
        self.interact_at(player, item_stack, hand, Vector3::default())
    }

    fn interact_at(
        &self,
        player: &Arc<Player>,
        item_stack: &mut ItemStack,
        hand: Hand,
        location: Vector3<f64>,
    ) -> Option<bool> {
        if self.is_marker() || item_stack.item == &Item::NAME_TAG {
            return interact_with_shears(self, player, item_stack, hand);
        }
        if player.is_spectator() {
            return Some(true);
        }

        // Vanilla `getEquipmentSlotForItem`
        let item_slot = item_stack
            .get_data_component::<EquippableImpl>()
            .map(|equippable| equippable.slot)
            .filter(|slot| self.can_use_slot(slot))
            .cloned()
            .unwrap_or(EquipmentSlot::MAIN_HAND);
        let swapped = if item_stack.is_empty() {
            let clicked = self.clicked_slot(location.y);
            let target = if self.is_slot_disabled(&clicked) {
                item_slot
            } else {
                clicked
            };
            !self.item_in(&target).is_empty() && self.swap_item(player, &target, item_stack)
        } else if self.is_slot_disabled(&item_slot) {
            return Some(false);
        } else {
            self.swap_item(player, &item_slot, item_stack)
        };

        if swapped {
            Some(true)
        } else {
            interact_with_shears(self, player, item_stack, hand)
        }
    }

    fn write_custom_nbt(&self, nbt: &mut NbtCompound) {
        nbt.put_bool("Invisible", self.is_invisible());
        nbt.put_bool("Small", self.is_small());
        nbt.put_bool("ShowArms", self.should_show_arms());
        nbt.put_int("DisabledSlots", self.disabled_slots.load(Ordering::Relaxed));
        nbt.put_bool("NoBasePlate", !self.should_show_base_plate());
        if self.is_marker() {
            nbt.put_bool("Marker", true);
        }

        nbt.put("Pose", self.pack_rotation());
    }

    fn read_custom_nbt(&self, nbt: &NbtCompound) {
        let flag = |key| nbt.get_numeric_byte(key).is_some_and(|value| value != 0);
        self.get_entity().set_invisible(flag("Invisible"));
        self.set_small(flag("Small"));
        self.set_show_arms(flag("ShowArms"));
        self.disabled_slots.store(
            nbt.get_numeric_int("DisabledSlots").unwrap_or(0),
            Ordering::Relaxed,
        );
        self.set_hide_base_plate(flag("NoBasePlate"));
        self.set_marker(flag("Marker"));

        if let Some(pose) = nbt.get_compound("Pose") {
            self.unpack_rotation(&pose.into());
        }

        // `/data` on a stand that is already in the world: viewers need the new equipment.
        if !self.get_entity().first_tick.load(Ordering::Relaxed) {
            let worn = SLOTS.map(|slot| {
                let stack = self.item_in(&slot);
                (slot, stack)
            });
            self.living_entity.send_equipment_changes(&worn);
        }
    }

    fn get_entity(&self) -> &Entity {
        &self.living_entity.entity
    }

    fn get_living_entity(&self) -> Option<&LivingEntity> {
        Some(&self.living_entity)
    }

    fn kill(&self, _caller: &dyn EntityBase) {
        let entity = self.get_entity();
        let world = entity.world.load_full();
        let context = crate::world::game_event::GameEventContext::new(Some(self), None);
        if world.discard_entity(self) {
            world.emit_game_event_with_context(
                lodatium_data::game_event::GameEvent::EntityDie.name(),
                entity.pos.load(),
                &context,
            );
        }
    }

    fn damage_with_context(
        &self,
        _caller: &dyn EntityBase,
        _amount: f32,
        damage_type: DamageType,
        _position: Option<Vector3<f64>>,
        source: Option<&dyn EntityBase>,
        cause: Option<&dyn EntityBase>,
    ) -> bool {
        let entity = self.get_entity();
        if entity.is_removed() {
            return false;
        }

        let world = entity.world.load();

        let mob_griefing_gamerule = {
            let game_rules = &world.level_info.load().game_rules;
            game_rules.mob_griefing
        };

        // Vanilla: only mob attackers are stopped by `mobGriefing`.
        if !mob_griefing_gamerule && cause.is_some_and(|cause| cause.get_mob().is_some()) {
            return false;
        }

        if damage_type.has_tag(&tag::DamageType::MINECRAFT_BYPASSES_INVULNERABILITY) {
            self.remove_as_killed(cause);
            return false;
        }

        if entity.is_invulnerable_to(&damage_type, cause) || self.is_invisible() || self.is_marker()
        {
            return false;
        }

        if damage_type.has_tag(&tag::DamageType::MINECRAFT_IS_EXPLOSION) {
            if self.remove_as_killed(cause) {
                self.broken_by_anything();
            }
            return false;
        }

        if damage_type.has_tag(&tag::DamageType::MINECRAFT_IGNITES_ARMOR_STANDS) {
            if entity.is_on_fire() {
                self.cause_damage(0.15, cause);
            } else {
                self.set_on_fire_for(5.0);
            }
            return false;
        }
        if damage_type.has_tag(&tag::DamageType::MINECRAFT_BURNS_ARMOR_STANDS)
            && self.living_entity.health.load() > 0.5
        {
            self.cause_damage(4.0, cause);
            return false;
        }

        let can_break = damage_type.has_tag(&tag::DamageType::MINECRAFT_CAN_BREAK_ARMOR_STAND);
        let always_kills =
            damage_type.has_tag(&tag::DamageType::MINECRAFT_ALWAYS_KILLS_ARMOR_STANDS);

        if !can_break && !always_kills {
            return false;
        }

        let attacker = cause.or(source);
        if let Some(attacker) = attacker
            && let Some(player) = attacker.get_player()
        {
            if !player
                .abilities
                .try_lock()
                .is_ok_and(|a| a.allow_modify_world)
            {
                return false;
            } else if player.is_creative() {
                self.play_broken_sound();
                Self::spawn_break_particles(entity);
                self.remove_as_killed(cause);
                return true;
            }
        }

        let time = world
            .level_time
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .query_gametime();

        if time - self.last_hit_time.load(Ordering::Relaxed) > 5 && !always_kills {
            // The client plays the hit sound itself on this status.
            world.send_entity_status(entity, EntityStatus::ArmorstandWobble, ActorEventID::None);
            self.emit_damage_event(cause);
            self.last_hit_time.store(time, Ordering::Relaxed);
        } else if self.remove_as_killed(cause) {
            self.broken_by_player();
            Self::spawn_break_particles(entity);
        }

        true
    }

    fn get_gravity(&self) -> f64 {
        0.08
    }

    fn cast_any(&self) -> &dyn std::any::Any {
        self
    }
}

pub enum ArmorStandFlags {
    /// Small armor stand Flag
    Small = 1,
    /// Show arms Flag
    ShowArms = 4,
    /// Hide base plate fLag
    HideBasePlate = 8,
    /// Marker Flag
    Marker = 16,
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use lodatium_data::damage::DamageType;
    use lodatium_data::data_component_impl::EquipmentSlot;
    use lodatium_data::dimension::Dimension;
    use lodatium_data::entity::EntityType;
    use lodatium_data::item::Item;
    use lodatium_data::item_stack::ItemStack;
    use lodatium_nbt::{compound::NbtCompound, tag::NbtTag};
    use lodatium_protocol::ServerPacket as _;
    use lodatium_protocol::java::client::play::{CKeepAlive, CSetEntityMetadata, CSetEquipment};
    use lodatium_protocol::java::packet_decoder::TCPNetworkDecoder;
    use lodatium_protocol::packet::MultiVersionJavaPacket as _;
    use lodatium_util::Hand;
    use lodatium_util::math::vector3::Vector3;
    use tokio::io::BufReader;

    use super::ArmorStandEntity;
    use crate::entity::ai::test_support::{java_sound_recipient, server};
    use crate::entity::item::ItemEntity;
    use crate::entity::{Entity, EntityBase};
    use crate::world::World;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const GEAR: [(&str, &str); 5] = [
        ("mainhand", "minecraft:stick"),
        ("feet", "minecraft:iron_boots"),
        ("legs", "minecraft:iron_leggings"),
        ("chest", "minecraft:diamond_chestplate"),
        ("head", "minecraft:diamond_helmet"),
    ];

    fn item(id: &str) -> NbtTag {
        let mut item = NbtCompound::new();
        item.put_string("id", id.to_string());
        item.put_int("count", 1);
        NbtTag::Compound(item)
    }

    fn rotation(values: [f32; 3]) -> NbtTag {
        NbtTag::List(values.map(NbtTag::Float).to_vec())
    }

    /// The keys vanilla saves for a stand, as `/data get` shows them.
    fn saved_stand(small: bool, equipment: &[(&str, &str)]) -> NbtCompound {
        let mut nbt = NbtCompound::new();
        nbt.put_bool("Invisible", false);
        nbt.put_bool("Small", small);
        nbt.put_bool("ShowArms", true);
        nbt.put_int("DisabledSlots", 0);
        nbt.put_bool("NoBasePlate", true);
        let mut pose = NbtCompound::new();
        pose.put("Head", rotation([10.0, 20.0, 30.0]));
        pose.put("LeftArm", rotation([0.0, 0.0, 0.0]));
        nbt.put("Pose", NbtTag::Compound(pose));
        let mut worn = NbtCompound::new();
        for (slot, id) in equipment {
            worn.put(slot, item(id));
        }
        nbt.put("equipment", NbtTag::Compound(worn));
        nbt
    }

    fn stand_at(world: &Arc<World>, pos: Vector3<f64>) -> Arc<ArmorStandEntity> {
        Arc::new(ArmorStandEntity::new(Entity::new(
            world.clone(),
            pos,
            &EntityType::ARMOR_STAND,
        )))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn vanilla_nbt_survives_a_load_and_save() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);

        let mut plain = NbtCompound::new();
        for key in ["Invisible", "Small", "ShowArms", "NoBasePlate"] {
            plain.put_bool(key, false);
        }
        plain.put_int("DisabledSlots", 0);
        plain.put("Pose", NbtTag::Compound(NbtCompound::new()));

        for vanilla in [saved_stand(true, &GEAR), plain] {
            let stand = stand_at(&world, Vector3::new(0.5, 64.0, 0.5));
            stand.read_nbt_non_mut(&vanilla);
            let mut saved = NbtCompound::new();
            stand.write_nbt(&mut saved);
            for key in [
                "Invisible",
                "Small",
                "ShowArms",
                "DisabledSlots",
                "NoBasePlate",
                "Pose",
            ] {
                assert_eq!(saved.get(key), vanilla.get(key), "{key}");
            }
            for (slot, id) in GEAR {
                let expected = vanilla
                    .get_compound("equipment")
                    .and_then(|worn| worn.get_compound(slot));
                let actual = saved
                    .get_compound("equipment")
                    .and_then(|worn| worn.get_compound(slot));
                assert_eq!(
                    actual.and_then(|c| c.get("id")),
                    expected.and_then(|c| c.get("id")),
                    "{slot} {id} id"
                );
                assert_eq!(
                    actual.and_then(|c| c.get("count")),
                    expected.and_then(|c| c.get("count")),
                    "{slot} {id} count"
                );
                assert!(
                    actual
                        .and_then(|c| c.get_compound("components"))
                        .is_none_or(|c| c.child_tags.is_empty()),
                    "{slot} {id} unexpected components"
                );
            }
        }

        server.shutdown().await;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn late_viewer_gets_flags_pose_and_equipment_and_then_changes() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (viewer, peer) = java_sound_recipient(&server, &world, "LateViewer")?;
        let client = viewer.client.java().ok_or("Expected a Java client")?;

        let stand = stand_at(&world, viewer.get_entity().pos.load());
        stand.read_nbt_non_mut(&saved_stand(true, &GEAR));
        assert!(world.add_entity_silent(stand.clone()));
        world
            .entity_tracker
            .get_tracked_entity(stand.get_entity().entity_id)
            .ok_or("Expected a tracker for the stand")?
            .add_pairing(&viewer);

        let mut held = ItemStack::new(1, &Item::IRON_CHESTPLATE);
        stand.interact_at(&viewer, &mut held, Hand::Right, Vector3::default());
        assert!(client.try_send_packet(&CKeepAlive::new(73)));

        let version = lodatium_data::packet::CURRENT_MC_VERSION;
        let mut decoder = TCPNetworkDecoder::new(BufReader::new(peer));
        let (metadata, equipment) = tokio::time::timeout(Duration::from_secs(5), async {
            let mut metadata = Vec::new();
            let mut equipment = Vec::new();
            loop {
                let packet = decoder.get_raw_packet().await?;
                let mut payload = packet.payload.as_ref();
                if packet.id == CKeepAlive::to_id(version) {
                    return Ok::<_, Box<dyn std::error::Error>>((metadata, equipment));
                } else if packet.id == CSetEntityMetadata::to_id(version) {
                    let update = CSetEntityMetadata::read(&mut payload, &version)?;
                    metadata.extend_from_slice(&update.metadata);
                } else if packet.id == CSetEquipment::to_id(version) {
                    let update = CSetEquipment::read(&mut payload, &version)?;
                    let mut slots: Vec<_> = update
                        .equipment
                        .iter()
                        .map(|(slot, stack)| (*slot, stack.0.item.id))
                        .collect();
                    slots.sort_unstable();
                    equipment.push(slots);
                }
            }
        })
        .await??;

        let contains = |bytes: &[u8]| metadata.windows(bytes.len()).any(|window| window == bytes);
        // Index 15, serializer 0 (byte): small, arms, no base plate.
        assert!(contains(&[15, 0, 0b1101]), "flags in {metadata:?}");
        // Index 16, serializer 9 (rotations): the head pose.
        let mut head = vec![16, 9];
        for angle in [10.0f32, 20.0, 30.0] {
            head.extend_from_slice(&angle.to_be_bytes());
        }
        assert!(contains(&head), "head pose in {metadata:?}");

        assert_eq!(
            equipment,
            [
                vec![
                    (0, Item::STICK.id),
                    (2, Item::IRON_BOOTS.id),
                    (3, Item::IRON_LEGGINGS.id),
                    (4, Item::DIAMOND_CHESTPLATE.id),
                    (5, Item::DIAMOND_HELMET.id),
                ],
                vec![(4, Item::IRON_CHESTPLATE.id)],
            ]
        );
        assert_eq!(held.item.id, Item::DIAMOND_CHESTPLATE.id);

        server.shutdown().await;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn click_height_picks_the_slot_and_stacks_give_one() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = java_sound_recipient(&server, &world, "Dresser")?;
        let stand = stand_at(&world, player.get_entity().pos.load());
        let click = |height: f64, held: &mut ItemStack| {
            stand.interact_at(&player, held, Hand::Right, Vector3::new(0.0, height, 0.0));
        };

        for (small, height, expected) in [
            (false, 0.05, &Item::STICK),
            (false, 0.1, &Item::IRON_BOOTS),
            (false, 0.54, &Item::IRON_BOOTS),
            (false, 0.55, &Item::IRON_LEGGINGS),
            (false, 0.89, &Item::IRON_LEGGINGS),
            (false, 0.9, &Item::DIAMOND_CHESTPLATE),
            (false, 1.59, &Item::DIAMOND_CHESTPLATE),
            (false, 1.6, &Item::DIAMOND_HELMET),
            // A small stand doubles the height before comparing, with wider bands.
            (true, 0.44, &Item::IRON_BOOTS),
            (true, 0.46, &Item::IRON_LEGGINGS),
            (true, 0.61, &Item::DIAMOND_CHESTPLATE),
            (true, 0.94, &Item::DIAMOND_CHESTPLATE),
            (true, 0.96, &Item::DIAMOND_HELMET),
        ] {
            stand.read_nbt_non_mut(&saved_stand(small, &GEAR));
            let mut held = ItemStack::EMPTY.clone();
            click(height, &mut held);
            assert_eq!(held.item.id, expected.id, "small={small} height={height}");
        }

        // Head disabled for taking: nothing moves. Head disabled entirely: the hand is used.
        for (disabled, expected) in [(1 << 12, &Item::AIR), (1 << 4, &Item::STICK)] {
            let mut nbt = saved_stand(false, &GEAR);
            nbt.put_int("DisabledSlots", disabled);
            stand.read_nbt_non_mut(&nbt);
            let mut held = ItemStack::EMPTY.clone();
            click(1.7, &mut held);
            assert_eq!(held.item.id, expected.id, "DisabledSlots={disabled}");
        }

        stand.read_nbt_non_mut(&saved_stand(false, &[]));
        let mut held = ItemStack::new(3, &Item::CARVED_PUMPKIN);
        click(0.0, &mut held);
        click(0.0, &mut held);
        assert_eq!(held.item_count, 2);
        let worn = stand
            .living_entity
            .entity_equipment
            .lock()
            .map_err(|_| "poisoned")?
            .get(&EquipmentSlot::HEAD);
        assert_eq!(
            (worn.item.id, worn.item_count),
            (Item::CARVED_PUMPKIN.id, 1)
        );

        server.shutdown().await;
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn breaking_drops_the_stand_and_what_it_wears() -> TestResult {
        let folder = tempfile::tempdir()?;
        let server = server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let drops = || {
            let mut ids: Vec<u16> = world
                .entities
                .load()
                .iter()
                .filter_map(|entity| entity.cast_any().downcast_ref::<ItemEntity>())
                .filter_map(|item| Some(item.get_item_stack().lock().ok()?.item.id))
                .collect();
            ids.sort_unstable();
            ids
        };

        let mut expected = Vec::new();
        for gear in [&[][..], &GEAR] {
            let stand = stand_at(&world, Vector3::new(0.5, 64.0, 0.5));
            stand.read_nbt_non_mut(&saved_stand(false, gear));
            assert!(world.add_entity_silent(stand.clone()));
            stand.damage_with_context(stand.as_ref(), 1.0, DamageType::ARROW, None, None, None);
            assert!(stand.get_entity().is_removed());

            expected.push(Item::ARMOR_STAND.id);
            expected.extend(
                gear.iter()
                    .filter_map(|(_, id)| {
                        Item::from_registry_key(id.trim_start_matches("minecraft:"))
                    })
                    .map(|item| item.id),
            );
            expected.sort_unstable();
            assert_eq!(drops(), expected);
        }

        server.shutdown().await;
        Ok(())
    }
}
