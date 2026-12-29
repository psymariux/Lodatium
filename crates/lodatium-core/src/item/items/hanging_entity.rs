use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::block::registry::BlockActionResult;
use crate::entity::decoration::item_frame::ItemFrameEntity;
use crate::entity::decoration::painting::PaintingEntity;
use crate::entity::player::Player;
use crate::entity::{Entity, EntityBase};
use crate::item::{ItemBehaviour, ItemMetadata};
use crate::plugin::api::events::hanging::HangingPlaceEvent;
use crate::server::Server;
use crate::world::World;
use lodatium_data::data_component_impl::PaintingVariantImpl;
use lodatium_data::entity::EntityType;
use lodatium_data::game_event::GameEvent;
use lodatium_data::item::Item;
use lodatium_data::item_stack::ItemStack;
use lodatium_data::sound::{Sound, SoundCategory};
use lodatium_data::{Block, BlockDirection};
use lodatium_inventory::Inventory;
use lodatium_inventory::player::player_inventory::PlayerInventory;
use lodatium_util::math::boundingbox::BoundingBox;
use lodatium_util::math::position::BlockPos;
use lodatium_util::math::vector3::Vector3;

pub struct HangingEntityItem;

/// Spawns the entity, unless a plugin cancels `HangingPlaceEvent`.
fn place(
    world: &Arc<World>,
    entity: Arc<dyn EntityBase>,
    player: &Player,
    location: BlockPos,
    face: BlockDirection,
    sound: Sound,
    position: Vector3<f64>,
) -> bool {
    if let Some(server) = world.server.upgrade() {
        let placer = world.get_player_by_uuid(player.gameprofile.id);
        let event = server.plugin_manager.fire_blocking(
            &server,
            HangingPlaceEvent::new(entity.clone(), placer, location, face),
        );
        if event.cancelled {
            // The client has already taken the item from its hand.
            for slot in [
                player.inventory.get_selected_slot() as usize,
                PlayerInventory::OFF_HAND_SLOT,
            ] {
                player.sync_hand_slot(slot, player.inventory.get_stack(slot));
            }
            return false;
        }
    }
    world.play_sound(sound, SoundCategory::Blocks, &position);
    world.emit_game_event(GameEvent::EntityPlace.name(), position);
    world.spawn_entity(entity);
    true
}

impl ItemMetadata for HangingEntityItem {
    fn ids() -> Box<[u16]> {
        [
            Item::PAINTING.id,
            Item::ITEM_FRAME.id,
            Item::GLOW_ITEM_FRAME.id,
        ]
        .into()
    }
}

impl ItemBehaviour for HangingEntityItem {
    #[expect(clippy::too_many_lines)]
    fn use_on_block(
        &self,
        item: &mut ItemStack,
        player: &Player,
        location: BlockPos,
        face: BlockDirection,
        _cursor_pos: Vector3<f32>,
        _block: &Block,
        _server: &Server,
    ) -> BlockActionResult {
        let world = player.world();
        let target_pos = location.offset(face.to_offset());
        let pos = Vector3::new(
            f64::from(target_pos.0.x) + 0.5,
            f64::from(target_pos.0.y) + 0.5,
            f64::from(target_pos.0.z) + 0.5,
        );

        if item.item.id == Item::PAINTING.id {
            if face == BlockDirection::Up || face == BlockDirection::Down {
                return BlockActionResult::Fail;
            }

            let (variant_id, width, height) =
                if let Some(comp) = item.get_data_component::<PaintingVariantImpl>() {
                    if let Some((id, w, h)) = PaintingEntity::resolve_variant(&comp.value) {
                        if !PaintingEntity::painting_fits_dims(&world, location, face, w, h) {
                            return BlockActionResult::Consume;
                        }
                        (id, w, h)
                    } else {
                        return BlockActionResult::Consume;
                    }
                } else {
                    let Some(v) = PaintingEntity::choose_variant(&world, location, face) else {
                        return BlockActionResult::Consume;
                    };
                    (v.id(), v.width(), v.height())
                };

            let spawn_pos = PaintingEntity::calculate_center_pos(location, face, width, height);
            let entity = Entity::new(world.clone(), spawn_pos, &EntityType::PAINTING);
            entity
                .data
                .store(i32::from(face.to_index()), Ordering::Relaxed);
            let painting = Arc::new(PaintingEntity::new_with_variant_id(entity, variant_id));
            crate::item::items::spawn_egg::apply_entity_variant(
                item,
                painting.as_ref(),
                Some(player),
            );
            if !place(
                &world,
                painting,
                player,
                location,
                face,
                Sound::EntityPaintingPlace,
                spawn_pos,
            ) {
                return BlockActionResult::Fail;
            }
        } else {
            if !world.is_in_build_limit(target_pos) {
                return BlockActionResult::Fail;
            }
            let (support_block, support_state) = world.get_block_and_state(&location);
            let is_diode = face.is_horizontal()
                && (support_block == &Block::REPEATER || support_block == &Block::COMPARATOR);
            if !support_state.is_side_solid(face) && !support_state.is_solid() && !is_diode {
                return BlockActionResult::Consume;
            }

            let entity_type = if item.item.id == Item::GLOW_ITEM_FRAME.id {
                &EntityType::GLOW_ITEM_FRAME
            } else {
                &EntityType::ITEM_FRAME
            };

            let frame_pos = pos.sub(
                &face
                    .to_offset()
                    .to_f64()
                    .multiply(0.46875, 0.46875, 0.46875),
            );
            let offset = face.to_offset().to_f64();
            let half_size = Vector3::new(
                if offset.x == 0.0 { 0.375 } else { 0.031_25 },
                if offset.y == 0.0 { 0.375 } else { 0.031_25 },
                if offset.z == 0.0 { 0.375 } else { 0.031_25 },
            );
            let pop_box = BoundingBox::new(frame_pos.sub(&half_size), frame_pos.add(&half_size));
            if !world
                .worldborder
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .no_border_collision(frame_pos.x, frame_pos.z, &pop_box)
            {
                return BlockActionResult::Consume;
            }
            let entity = Entity::new(world.clone(), frame_pos, entity_type);
            let frame = ItemFrameEntity::new(entity);
            crate::item::items::spawn_egg::apply_entity_variant(item, &frame, Some(player));
            frame.set_facing(face);
            let sound = frame.get_place_sound();
            if !place(
                &world,
                Arc::new(frame),
                player,
                location,
                face,
                sound,
                frame_pos,
            ) {
                return BlockActionResult::Fail;
            }
        }
        item.decrement_unless_creative(player.gamemode.load(), 1);
        BlockActionResult::Success
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}
