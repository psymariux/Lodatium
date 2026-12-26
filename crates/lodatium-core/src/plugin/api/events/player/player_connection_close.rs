use lodatium_macros::Event;
use std::net::SocketAddr;
use uuid::Uuid;

/// An event that occurs when a connection closes, even before the player joined.
#[derive(Event, Clone)]
pub struct PlayerConnectionCloseEvent {
    pub player_name: String,
    pub player_uuid: Uuid,
    pub ip_address: SocketAddr,
}

impl PlayerConnectionCloseEvent {
    #[must_use]
    pub const fn new(player_name: String, player_uuid: Uuid, ip_address: SocketAddr) -> Self {
        Self {
            player_name,
            player_uuid,
            ip_address,
        }
    }
}
