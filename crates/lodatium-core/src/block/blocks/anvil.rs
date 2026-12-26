use crate::block::blocks::falling::FallingBlock;
use crate::block::registry::BlockActionResult;
use crate::block::{
    BlockBehaviour, GetScreenHandlerFactoryArgs, GetStateForNeighborUpdateArgs, NormalUseArgs,
    OnPlaceArgs, OnScheduledTickArgs, PathComputationType, PlacedArgs,
};
use crate::entity::player::Player;
use crate::plugin::api::events::block::anvil_damaged::AnvilDamagedEvent;

use lodatium_data::block_properties::WallTorchLikeProperties;
use lodatium_data::translation;
use lodatium_data::{Block, BlockState, BlockStateId};
use lodatium_inventory::SimpleInventory;
use lodatium_inventory::anvil::AnvilScreenHandler;
use lodatium_inventory::player::player_inventory::PlayerInventory;
use lodatium_inventory::screen_handler::{
    InventoryPlayer, ScreenHandlerFactory, SharedScreenHandler,
};
use lodatium_macros::lodatium_block_from_tag;
use lodatium_util::math::position::BlockPos;
use lodatium_util::text::TextComponent;
use std::sync::Arc;
use std::sync::Mutex;

/// The outcome of using an anvil once.
pub(crate) enum AnvilUse {
    Damaged(BlockStateId),
    Broken,
    Cancelled,
}

#[lodatium_block_from_tag("minecraft:anvil")]
pub struct AnvilBlock;

impl AnvilBlock {
    #[must_use]
    pub fn damage(state_id: BlockStateId) -> Option<BlockStateId> {
        let block = Block::from_state_id(state_id);
        let next_block = if block == &Block::ANVIL {
            &Block::CHIPPED_ANVIL
        } else if block == &Block::CHIPPED_ANVIL {
            &Block::DAMAGED_ANVIL
        } else {
            return None;
        };
        let props = WallTorchLikeProperties::from_state_id(state_id);
        Some(props.to_state_id(next_block))
    }

    /// What a use does to the anvil, after plugins had their say.
    pub(crate) fn damage_from_use(
        player: &Player,
        pos: BlockPos,
        state_id: BlockStateId,
    ) -> AnvilUse {
        let damaged = Self::damage(state_id);
        let damage_state = damaged.map_or("broken", |damaged| {
            if Block::from_state_id(damaged) == &Block::CHIPPED_ANVIL {
                "chipped"
            } else {
                "damaged"
            }
        });
        let Some(event) = player.plugin_event(|player| {
            AnvilDamagedEvent::new(pos, player.world(), player, damage_state.to_string())
        }) else {
            return damaged.map_or(AnvilUse::Broken, AnvilUse::Damaged);
        };
        if event.cancelled {
            return AnvilUse::Cancelled;
        }
        let props = WallTorchLikeProperties::from_state_id(state_id);
        match event.damage_state.as_str() {
            "full" => AnvilUse::Damaged(props.to_state_id(&Block::ANVIL)),
            "chipped" => AnvilUse::Damaged(props.to_state_id(&Block::CHIPPED_ANVIL)),
            "damaged" => AnvilUse::Damaged(props.to_state_id(&Block::DAMAGED_ANVIL)),
            "broken" => AnvilUse::Broken,
            _ => damaged.map_or(AnvilUse::Broken, AnvilUse::Damaged),
        }
    }
}

impl BlockBehaviour for AnvilBlock {
    fn normal_use(&self, args: NormalUseArgs<'_>) -> BlockActionResult {
        if let Some(factory) = self.get_screen_handler_factory(GetScreenHandlerFactoryArgs {
            server: args.server,
            world: args.world,
            block: args.block,
            position: args.position,
            player: args.player,
        }) {
            args.player.increment_stat(
                lodatium_data::statistic::StatisticCategory::Custom,
                lodatium_data::statistic::CustomStatistic::InteractWithAnvil as i32,
                1,
            );
            args.player
                .open_handled_screen(factory.as_ref(), Some(*args.position));
        }

        BlockActionResult::Success
    }

    fn get_screen_handler_factory(
        &self,
        _args: GetScreenHandlerFactoryArgs<'_>,
    ) -> Option<Box<dyn ScreenHandlerFactory>> {
        Some(Box::new(AnvilScreenFactory))
    }

    fn placed(&self, args: PlacedArgs<'_>) {
        FallingBlock::placed(&FallingBlock, args);
    }

    fn on_place(&self, args: OnPlaceArgs<'_>) -> BlockStateId {
        let dir = args
            .player
            .living_entity
            .entity
            .get_horizontal_facing()
            .rotate_clockwise();

        let mut props = WallTorchLikeProperties::default(args.block);

        props.facing = dir;
        props.to_state_id(args.block)
    }

    fn on_scheduled_tick(&self, args: OnScheduledTickArgs<'_>) {
        FallingBlock::on_scheduled_tick(&FallingBlock, args);
    }

    fn get_state_for_neighbor_update(
        &self,
        args: GetStateForNeighborUpdateArgs<'_>,
    ) -> BlockStateId {
        FallingBlock::get_state_for_neighbor_update(&FallingBlock, args)
    }

    fn is_pathfindable(&self, _state: &BlockState, _computation_type: PathComputationType) -> bool {
        false
    }
}

struct AnvilScreenFactory;

impl ScreenHandlerFactory for AnvilScreenFactory {
    fn create_screen_handler(
        &self,
        sync_id: u8,
        player_inventory: &Arc<PlayerInventory>,
        _player: &dyn InventoryPlayer,
    ) -> Option<SharedScreenHandler> {
        let inventory = Arc::new(SimpleInventory::new(3));
        let handler = AnvilScreenHandler::new(sync_id, player_inventory, inventory);
        let concrete_arc = Arc::new(Mutex::new(handler));

        Some(concrete_arc as SharedScreenHandler)
    }

    fn get_display_name(&self) -> TextComponent {
        lodatium_macros::translate_cross!(
            translation::java::CONTAINER_REPAIR,
            translation::bedrock::CONTAINER_REPAIR
        )
    }
}
