#[allow(clippy::wildcard_imports)]
use super::*;
use crate::plugin::api::events::player::player_client_loaded_world::PlayerClientLoadedWorldEvent;

impl JavaClient {
    pub fn handle_player_loaded(player: &Player) {
        let first = !player.has_client_loaded();
        player.set_client_loaded(true);
        if first {
            player.plugin_event(|player| PlayerClientLoadedWorldEvent::new(player, false));
        }
    }
}
