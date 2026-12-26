use crate::block::UseWithItemArgs;
use crate::block::registry::BlockActionResult;
use crate::entity::Entity;
use crate::entity::item::ItemEntity;
use crate::plugin::api::events::player::player_shear_block::PlayerShearBlockEvent;
use lodatium_data::Block;
use lodatium_data::block_properties::WallTorchLikeProperties;
use lodatium_data::entity::EntityType;
use lodatium_data::item::Item;
use lodatium_data::item_stack::ItemStack;
use lodatium_macros::lodatium_block;
use lodatium_world::world::BlockFlags;
use std::sync::Arc;

#[lodatium_block("minecraft:pumpkin")]
pub struct PumpkinBlock;

impl crate::block::BlockBehaviour for PumpkinBlock {
    fn use_with_item(&self, args: UseWithItemArgs<'_>) -> BlockActionResult {
        if args.item_stack.item != &Item::SHEARS {
            return BlockActionResult::PassToDefaultBlockAction;
        }
        let mut props = WallTorchLikeProperties::default(&Block::CARVED_PUMPKIN);
        props.facing = args.hit.face.to_horizontal_facing().unwrap_or_else(|| {
            args.player
                .living_entity
                .entity
                .get_horizontal_facing()
                .opposite()
        });
        let drop_pos = args.position.to_centered_f64();
        let mut drops = args
            .world
            .get_loot_table("minecraft:carve/pumpkin")
            .map_or_else(
                || vec![ItemStack::new(4, &Item::PUMPKIN_SEEDS)],
                |handle| {
                    let params = crate::world::loot::LootContextParameters {
                        world: Some(args.world),
                        position: Some(drop_pos),
                        this_entity: Some(args.player.as_ref() as &dyn crate::entity::EntityBase),
                        tool: Some(args.item_stack.clone()),
                        ..Default::default()
                    };
                    crate::world::loot::generate_loot_from_handle(&handle, rand::random(), &params)
                },
            );
        if let Some(event) = args.world.plugin_event(|| {
            PlayerShearBlockEvent::new(
                args.player.clone(),
                *args.position,
                args.world.clone(),
                args.item_stack.clone(),
                drops.clone(),
            )
        }) {
            if event.cancelled {
                return BlockActionResult::Pass;
            }
            drops = event.drops;
        }
        args.world.play_sound(
            lodatium_data::sound::Sound::BlockPumpkinCarve,
            lodatium_data::sound::SoundCategory::Blocks,
            &args.position.to_f64(),
        );
        args.world.set_block_state(
            args.position,
            props.to_state_id(&Block::CARVED_PUMPKIN),
            BlockFlags::NOTIFY_ALL,
        );
        for drop_stack in drops.into_iter().filter(|stack| !stack.is_empty()) {
            let entity = Entity::new(args.world.clone(), drop_pos, &EntityType::ITEM);
            let item_entity = Arc::new(ItemEntity::new(entity, drop_stack));
            args.world.spawn_entity(item_entity);
        }
        args.player.damage_item_in_slot(args.equipment_slot, 1);
        args.world.emit_game_event(
            lodatium_data::game_event::GameEvent::Shear.name(),
            args.position.to_centered_f64(),
        );
        args.player.increment_stat(
            lodatium_data::statistic::StatisticCategory::Used,
            i32::from(Item::SHEARS.id),
            1,
        );
        BlockActionResult::Success
    }
}
