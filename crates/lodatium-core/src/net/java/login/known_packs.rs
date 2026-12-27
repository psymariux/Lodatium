#[allow(clippy::wildcard_imports)]
use super::*;

impl PendingConnection {
    /// Registries and tags are sent in the 26.4 format; for older clients the multiversion
    /// plugin rewrites them in `JavaConnectionPacketSentEvent`.
    ///
    /// Entries whose pack was confirmed by the client in `SKnownPacks` and were not overridden
    /// by another datapack are sent with `data: None`, matching vanilla `RegistryDataLoader`.
    pub async fn handle_known_packs(
        &mut self,
        server: &Server,
        client_known_packs: &[lodatium_protocol::KnownPack<'_>],
    ) {
        let version = CURRENT_MC_VERSION;
        let server_version = version.to_string();
        let synced = server
            .datapack_manager
            .get_all_synced_registries_for_client(client_known_packs, &server_version);
        for reg in &synced {
            self.send_packet_now(&CRegistryData::new(&reg.registry_id, &reg.registry_entries))
                .await;
        }
        let mut tags = Vec::new();
        for &key in lodatium_data::tag::RegistryKey::NETWORK_KEYS {
            if lodatium_data::tag_runtime::has_network_tags(version, key) {
                tags.push(key);
            }
        }
        self.send_packet_now(&CUpdateTags::new(&tags)).await;
        self.finish_config_sent = true;
        self.send_packet_now(&CFinishConfig).await;
    }
}
