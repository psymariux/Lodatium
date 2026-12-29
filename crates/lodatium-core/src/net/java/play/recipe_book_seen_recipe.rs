#[allow(clippy::wildcard_imports)]
use super::*;

impl JavaClient {
    pub fn handle_recipe_book_seen_recipe(
        &self,
        server: &Arc<Server>,
        player: &Arc<Player>,
        packet: &SRecipeBookSeenRecipe,
    ) {
        let recipe_id = crate::net::java::recipe_helper::recipe_id_for_display_id(
            server,
            packet.recipe_display_id.0 as usize,
        );
        if let Some(ref id) = recipe_id {
            player
                .recipe_book
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove_highlight(id);
        }
        let event = crate::plugin::api::events::player::player_recipe_discover::PlayerRecipeDiscoverEvent::new(
            player.clone(),
            recipe_id.unwrap_or_else(|| format!("display_{}", packet.recipe_display_id.0)),
        );
        server.plugin_manager.fire_blocking(server, event);
    }
}
