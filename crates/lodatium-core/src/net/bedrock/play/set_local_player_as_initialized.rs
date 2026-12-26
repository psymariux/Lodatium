#[allow(clippy::wildcard_imports)]
use super::*;
use crate::plugin::api::events::player::player_client_loaded_world::PlayerClientLoadedWorldEvent;

impl BedrockClient {
    pub fn handle_set_local_player_as_initialized(
        &self,
        player: &Arc<Player>,
        packet: &SSetLocalPlayerAsInitialized,
    ) {
        debug!(
            "Player {} initialized (Runtime ID: {})",
            player.gameprofile.name, packet.player_id.0
        );
        // This is sent when the client has finished loading and rendering the world.
        player.set_client_loaded(true);
        player.plugin_event(|player| PlayerClientLoadedWorldEvent::new(player, false));
        if let Some(server) = self.server.upgrade() {
            server.initialize_scoreboard(player);
        }
        // Resend persisted vitals after the client is ready, even if an earlier
        // pre-spawn update already populated the server's change-tracking cache.
        player.send_health();
        self.send_latency_probe();
    }
}
