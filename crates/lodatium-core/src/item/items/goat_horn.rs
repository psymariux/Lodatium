use std::any::Any;

use crate::entity::player::Player;
use crate::item::{ItemBehaviour, ItemMetadata};
use lodatium_data::data_component_impl::{CustomDataImpl, InstrumentImpl};
use lodatium_data::game_event::GameEvent;
use lodatium_data::instrument::Instrument;
use lodatium_data::item::Item;
use lodatium_data::sound::SoundCategory;
use lodatium_data::statistic::StatisticCategory;
use lodatium_util::Hand;

pub struct GoatHornItem;

impl ItemMetadata for GoatHornItem {
    fn ids() -> Box<[u16]> {
        Box::new([Item::GOAT_HORN.id])
    }
}

impl ItemBehaviour for GoatHornItem {
    fn normal_use(&self, item: &Item, player: &Player) {
        let (yaw, pitch) = player.rotation();
        self.normal_use_with_hand(item, player, yaw, pitch, Hand::Right);
    }

    fn normal_use_with_hand(
        &self,
        item: &Item,
        player: &Player,
        _yaw: f32,
        _pitch: f32,
        hand: Hand,
    ) {
        let stack = player.inventory().get_stack_in_hand(hand);
        let inst_name = stack
            .get_data_component::<InstrumentImpl>()
            .map(|inst| inst.instrument.to_string())
            .or_else(|| {
                stack
                    .get_data_component::<CustomDataImpl>()
                    .and_then(|custom| {
                        custom
                            .data
                            .get_string("instrument")
                            .or_else(|| custom.data.get_string("Instrument"))
                            .map(str::to_owned)
                    })
            });
        let Some(inst_name) = inst_name else {
            return;
        };

        let (duration, volume, sound_event) = if let Some(runtime) =
            lodatium_data::registry_runtime::instrument_by_name(&inst_name)
        {
            (
                i32::try_from(runtime.use_duration_ticks()).unwrap_or(i32::MAX),
                runtime.range / 16.0,
                runtime.sound_event,
            )
        } else if let Some(instrument) = Instrument::from_name(&inst_name) {
            (
                i32::try_from(instrument.use_duration_ticks()).unwrap_or(i32::MAX),
                instrument.range() / 16.0,
                instrument.sound().to_name().to_owned(),
            )
        } else {
            return;
        };

        let world = player.world();
        let pos = player.position();

        let cooldown_group = stack
            .get_use_cooldown()
            .and_then(|c| c.cooldown_group.clone())
            .unwrap_or_else(|| item.registry_key.to_string());
        if player.is_on_cooldown(&cooldown_group) {
            return;
        }

        player.living_entity.set_active_hand(hand, stack, duration);
        if let Some(sound) = lodatium_data::sound::Sound::from_name(&sound_event) {
            world.play_sound_raw(sound as u16, SoundCategory::Records, &pos, volume, 1.0);
        } else {
            let sound = lodatium_data::data_component_impl::IdOr::Value(
                lodatium_data::data_component_impl::SoundEvent {
                    sound_name: sound_event,
                    range: None,
                },
            );
            world.play_sound_event_fine(&sound, SoundCategory::Records, &pos, volume, 1.0);
        }
        world.emit_game_event(GameEvent::InstrumentPlay.name(), pos);
        if duration > 0 {
            player.start_item_cooldown(cooldown_group, duration);
        }
        player.increment_stat(StatisticCategory::Used, i32::from(item.id), 1);
    }

    fn get_use_duration(&self) -> i32 {
        Instrument::PonderGoatHorn.use_duration_ticks() as i32
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl GoatHornItem {
    pub const USE_DURATION: i32 = Instrument::PonderGoatHorn.use_duration_ticks() as i32;
}
