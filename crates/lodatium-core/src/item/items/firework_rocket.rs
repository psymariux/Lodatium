use crate::block::registry::BlockActionResult;
use std::sync::Arc;

use crate::entity::player::Player;
use crate::entity::projectile::firework_rocket::FireworkRocketEntity;
use crate::entity::{Entity, EntityBase};
use crate::item::{ItemBehaviour, ItemMetadata};
use crate::server::Server;
use lodatium_data::Block;
use lodatium_data::BlockDirection;
use lodatium_data::entity::EntityType;
use lodatium_data::item::Item;
use lodatium_data::item_stack::ItemStack;
use lodatium_data::sound::{Sound, SoundCategory};
use lodatium_data::statistic::StatisticCategory;
use lodatium_util::math::position::BlockPos;
use lodatium_util::math::vector3::Vector3;

pub struct FireworkRocketItem;

impl ItemMetadata for FireworkRocketItem {
    fn ids() -> Box<[u16]> {
        [Item::FIREWORK_ROCKET.id].into()
    }
}

const ROCKET_PLACEMENT_OFFSET: f64 = 0.15;

impl ItemBehaviour for FireworkRocketItem {
    fn use_on_block(
        &self,
        item: &mut ItemStack,
        player: &Player,
        location: BlockPos,
        face: BlockDirection,
        cursor_pos: Vector3<f32>,
        _block: &Block,
        _server: &Server,
    ) -> BlockActionResult {
        if player.get_entity().is_fall_flying() {
            return BlockActionResult::Pass;
        }
        let world = player.world();
        let step = face.to_offset();
        let entity = Entity::new(
            world.clone(),
            Vector3::new(
                f64::from(location.0.x)
                    + f64::from(cursor_pos.x)
                    + f64::from(step.x) * ROCKET_PLACEMENT_OFFSET,
                f64::from(location.0.y)
                    + f64::from(cursor_pos.y)
                    + f64::from(step.y) * ROCKET_PLACEMENT_OFFSET,
                f64::from(location.0.z)
                    + f64::from(cursor_pos.z)
                    + f64::from(step.z) * ROCKET_PLACEMENT_OFFSET,
            ),
            &EntityType::FIREWORK_ROCKET,
        );
        if !player.allows_projectile_launch(item, entity.entity_id) {
            return BlockActionResult::Pass;
        }
        let entity = FireworkRocketEntity::new_with_stack(entity, item.copy_with_count(1));
        world.spawn_entity(Arc::new(entity));
        item.decrement_unless_creative(player.gamemode.load(), 1);
        BlockActionResult::Success
    }

    fn normal_use(&self, item: &Item, player: &Player) {
        let (yaw, pitch) = player.rotation();
        self.normal_use_with_hand(item, player, yaw, pitch, lodatium_util::Hand::Right);
    }

    fn normal_use_with_hand(
        &self,
        _item: &Item,
        player: &Player,
        _yaw: f32,
        _pitch: f32,
        hand: lodatium_util::Hand,
    ) {
        if player.get_entity().is_fall_flying() {
            let mut held = match hand {
                lodatium_util::Hand::Right => player.inventory().held_item(),
                lodatium_util::Hand::Left => player.inventory().off_hand_item(),
            };
            if held.is_empty() || held.item.id != Item::FIREWORK_ROCKET.id {
                return;
            }

            let world = player.world();
            let entity = Entity::new(
                world.clone(),
                player.get_entity().pos.load(),
                &EntityType::FIREWORK_ROCKET,
            );
            if !player.allows_projectile_launch(&held, entity.entity_id) {
                return;
            }
            if player.get_entity().drop_all_leash_connections() {
                world.play_sound_fine(
                    Sound::ItemLeadBreak,
                    SoundCategory::Neutral,
                    &player.position(),
                    1.0,
                    1.0,
                );
            }

            let entity = FireworkRocketEntity::new_shot_with_stack(
                entity,
                player.get_entity(),
                held.copy_with_count(1),
            );
            world.spawn_entity(Arc::new(entity));

            let item_id = held.item.id;
            held.decrement_unless_creative(player.gamemode.load(), 1);
            match hand {
                lodatium_util::Hand::Right => player.inventory().set_held_item(held),
                lodatium_util::Hand::Left => player
                    .inventory()
                    .set_stack_in_hand(lodatium_util::Hand::Left, held),
            }
            player.increment_stat(StatisticCategory::Used, i32::from(item_id), 1);
        }
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
