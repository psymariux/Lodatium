use lodatium_macros::Event;
use lodatium_util::text::TextComponent;
use uuid::Uuid;

/// An event that occurs when the server checks whether it has room for a joining player.
#[derive(Event, Clone)]
pub struct PlayerServerFullCheckEvent {
    pub player_name: String,
    pub player_uuid: Uuid,
    pub allowed: bool,
    pub kick_message: TextComponent,
}

impl PlayerServerFullCheckEvent {
    #[must_use]
    pub const fn new(
        player_name: String,
        player_uuid: Uuid,
        allowed: bool,
        kick_message: TextComponent,
    ) -> Self {
        Self {
            player_name,
            player_uuid,
            allowed,
            kick_message,
        }
    }
}
