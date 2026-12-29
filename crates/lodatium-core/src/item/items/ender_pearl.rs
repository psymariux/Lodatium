use rand::{RngExt, rng};

use std::sync::Arc;

use crate::entity::Entity;
use crate::entity::EntityBase;
use crate::entity::player::Player;
use crate::entity::projectile::ender_pearl::EnderPearlEntity;
use crate::item::{ItemBehaviour, ItemMetadata};
use lodatium_data::entity::EntityType;
use lodatium_data::item::Item;
use lodatium_data::sound::Sound;
use lodatium_data::statistic::StatisticCategory;

pub struct EnderPearlItem;

impl ItemMetadata for EnderPearlItem {
    fn ids() -> Box<[u16]> {
        [Item::ENDER_PEARL.id].into()
    }
}

const ROLL: f32 = 0.0;
const POWER: f32 = 1.5;
const DIVERGENCE: f32 = 1.0;
const THROW_SOUND_VOLUME: f32 = 0.5;

impl ItemBehaviour for EnderPearlItem {
    fn normal_use(&self, item: &Item, player: &Player) {
        let (yaw, pitch) = player.rotation();
        self.normal_use_with_hand(item, player, yaw, pitch, lodatium_util::Hand::Right);
    }

    fn normal_use_with_hand(
        &self,
        _item: &Item,
        player: &Player,
        yaw: f32,
        pitch: f32,
        hand: lodatium_util::Hand,
    ) {
        let mut stack = match hand {
            lodatium_util::Hand::Right => player.inventory.held_item(),
            lodatium_util::Hand::Left => player.inventory.off_hand_item(),
        };
        if stack.is_empty() || stack.item.id != Item::ENDER_PEARL.id {
            return;
        }

        let position = player.position();
        let world = player.world();
        let entity = Entity::new(world.clone(), position, &EntityType::ENDER_PEARL);
        if !player.allows_projectile_launch(&stack, entity.entity_id) {
            return;
        }
        world.play_sound_fine(
            Sound::EntityEnderPearlThrow,
            lodatium_data::sound::SoundCategory::Neutral,
            &position,
            THROW_SOUND_VOLUME,
            0.4 / (rng().random::<f32>() * 0.4 + 0.8),
        );

        let pearl = EnderPearlEntity::new_shot(entity, player.get_entity());
        pearl
            .thrown
            .shoot_from_rotation(player.get_entity(), pitch, yaw, ROLL, POWER, DIVERGENCE);
        let uuid = pearl.thrown.entity.entity_uuid;
        if world.spawn_entity(Arc::new(pearl)) {
            player.register_ender_pearl(uuid);
        }

        let item_id = stack.item.id;
        stack.decrement_unless_creative(player.gamemode.load(), 1);
        match hand {
            lodatium_util::Hand::Right => player.inventory.set_held_item(stack),
            lodatium_util::Hand::Left => player
                .inventory
                .set_stack_in_hand(lodatium_util::Hand::Left, stack),
        }
        player.increment_stat(StatisticCategory::Used, i32::from(item_id), 1);
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
