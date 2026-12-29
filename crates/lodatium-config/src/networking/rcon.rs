use std::net::{Ipv4Addr, SocketAddr};

use serde::{Deserialize, Serialize};

/// Configuration for the Source RCON remote console protocol.
///
/// Controls whether the RCON listener is enabled, the address it binds to,
/// and the shared password required for authentication.
#[derive(Deserialize, Serialize, Clone, toml_spanner::Toml)]
#[serde(default)]
#[toml(ignore_unknown_fields, recoverable)]
pub struct RconConfig {
    /// Whether the RCON TCP listener is enabled.
    #[toml(default = Self::default().enabled)]
    pub enabled: bool,
    /// The address and port the RCON listener binds to.
    #[toml(default = Self::default().address, with = toml_spanner::helper::parse_string)]
    pub address: SocketAddr,
    /// Password required to authenticate RCON clients.
    ///
    /// An empty password prevents the listener from starting.
    #[toml(default = Self::default().password)]
    pub password: String,
}

impl Default for RconConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            address: SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 25575),
            password: String::new(),
        }
    }
}
