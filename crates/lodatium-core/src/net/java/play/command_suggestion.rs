#[allow(clippy::wildcard_imports)]
use super::*;
use crate::plugin::api::events::server::tab_complete::TabCompleteEvent;

impl JavaClient {
    pub fn handle_command_suggestion(
        &self,
        player: &Arc<Player>,
        packet: &SCommandSuggestion<'_>,
        server: &Arc<Server>,
    ) {
        let cmd = packet.command.strip_prefix('/').unwrap_or(packet.command);
        let offset = packet.command.len() - cmd.len();

        let suggestions = server
            .command_dispatcher
            .load()
            .suggest_with_range(cmd, &player.get_command_source(server));
        let range = suggestions.range;
        let mut matches: Vec<_> = suggestions
            .suggestions
            .into_iter()
            .map(|suggestion| {
                CommandSuggestion::new(suggestion.text.cached_text().clone(), suggestion.tooltip)
            })
            .collect();

        if let Some(event) = player.world().plugin_event(|| {
            let completions = matches.iter().map(|m| m.suggestion.clone()).collect();
            TabCompleteEvent::new(packet.command.to_string(), completions)
        }) {
            // Cancelled still answers, the client is waiting for this request id
            let completions = if event.cancelled {
                Vec::new()
            } else {
                event.completions
            };
            matches = completions
                .into_iter()
                .map(|text| {
                    let tooltip = matches
                        .iter()
                        .find(|m| m.suggestion == text)
                        .and_then(|m| m.tooltip.clone());
                    CommandSuggestion::new(text, tooltip)
                })
                .collect();
        }

        let response = CCommandSuggestions::new(
            packet.id,
            // Command blocks can omit the slash. Client ranges count UTF-16 units.
            ((cmd[..range.start].encode_utf16().count() + offset) as i32).into(),
            (cmd[range.start..range.end].encode_utf16().count() as i32).into(),
            matches.into(),
        );

        player.try_send_client_packet(&response);
    }
}
