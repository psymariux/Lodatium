//! World settings and metadata: generator type, name, spawn, difficulty and game rules.

use crate::entity::player::Player;
use crate::plugin::api::events::world::world_difficulty_change::WorldDifficultyChangeEvent;
use crate::plugin::api::events::world::world_game_rule_change::WorldGameRuleChangeEvent;
use crate::world::World;
use lodatium_config::lighting::LightingEngineConfig;
use lodatium_data::dimension::Dimension;
use lodatium_data::game_rules::{GameRule, GameRuleValue};
use lodatium_util::{Difficulty, math::position::BlockPos};
use lodatium_world::generation::generator::WorldGenerator;
use std::sync::Arc;
use tracing::warn;

impl World {
    #[must_use]
    pub fn is_flat(&self) -> bool {
        // Vanilla ServerLevel.isFlat uses the Overworld generator for every dimension.
        let overworld_id = Dimension::OVERWORLD.minecraft_name;
        if let Some(server) = self.server.upgrade()
            && let Some(overworld) = server
                .worlds
                .load()
                .iter()
                .find(|world| world.dimension.minecraft_name == overworld_id)
        {
            return matches!(
                overworld.level.world_gen().as_ref(),
                WorldGenerator::Flat(_)
            );
        }
        if self.dimension.minecraft_name == overworld_id {
            return matches!(self.level.world_gen().as_ref(), WorldGenerator::Flat(_));
        }
        self.level_info
            .load()
            .world_gen_settings
            .dimensions
            .get(overworld_id)
            .is_some_and(|dimension| dimension.generator.generator_type == "minecraft:flat")
    }

    pub fn get_lighting_config(&self) -> LightingEngineConfig {
        self.server
            .upgrade()
            .map(|s| s.advanced_config.world.lighting)
            .unwrap_or_default()
    }

    /// Get the world folder name (e.g., `world`, `world_nether`, `world_the_end`).
    /// Falls back to "world" if the name cannot be determined.
    pub fn get_world_name(&self) -> &str {
        self.level
            .level_folder
            .root_folder
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("world")
    }

    /// Returns the configured shared world spawn block position and rotation.
    #[must_use]
    pub fn get_spawn_location(&self) -> (BlockPos, f32, f32) {
        let level_info = self.level_info.load();
        (
            BlockPos::new(level_info.spawn_x, level_info.spawn_y, level_info.spawn_z),
            level_info.spawn_yaw,
            level_info.spawn_pitch,
        )
    }

    #[must_use]
    pub fn is_in_spawn_protection(&self, player: &Player, position: &BlockPos) -> bool {
        let level_info = self.level_info.load();
        if level_info.spawn_dimension != self.dimension.minecraft_name {
            return false;
        }

        if player.permission_lvl.load() == lodatium_util::permission::PermissionLvl::Four {
            return false;
        }

        let Some(server) = self.server.upgrade() else {
            return false;
        };

        let radius = server.basic_config.spawn_protection;
        if radius == 0 {
            return false;
        }

        let radius = i32::try_from(radius).unwrap_or(i32::MAX);
        let dx = (level_info.spawn_x - position.0.x).abs();
        let dz = (level_info.spawn_z - position.0.z).abs();

        dx <= radius && dz <= radius
    }

    pub fn set_difficulty(self: &Arc<Self>, difficulty: Difficulty) {
        self.level_info.rcu(|current_info| {
            let mut new_info = (**current_info).clone();
            new_info.difficulty = difficulty;
            new_info
        });
        if let Some(server) = self.server.upgrade() {
            server.plugin_manager.fire_blocking(
                &server,
                WorldDifficultyChangeEvent::new(self.clone(), difficulty),
            );
        }
    }

    pub fn get_game_rule(&self, rule: &GameRule) -> GameRuleValue<i64, bool> {
        let level_info = self.level_info.load();
        match level_info.game_rules.get(rule) {
            GameRuleValue::Int(v) => GameRuleValue::Int(*v),
            GameRuleValue::Bool(v) => GameRuleValue::Bool(*v),
        }
    }

    /// Vanilla `GameRules.set`. Returns whether a value was applied.
    pub fn set_game_rule(
        self: &Arc<Self>,
        rule: &GameRule,
        value: GameRuleValue<i64, bool>,
    ) -> bool {
        self.set_game_rule_by(rule, value, None)
    }

    /// [`Self::set_game_rule`], telling plugins who asked for the change.
    pub fn set_game_rule_by(
        self: &Arc<Self>,
        rule: &GameRule,
        mut value: GameRuleValue<i64, bool>,
        sender_name: Option<String>,
    ) -> bool {
        if !self.accepts_game_rule(rule, &value) {
            return false;
        }
        if let Some(server) = self.server.upgrade() {
            let requested = value.to_string();
            let event = server.plugin_manager.fire_blocking(
                &server,
                WorldGameRuleChangeEvent::new(
                    self.clone(),
                    rule.to_string(),
                    requested.clone(),
                    sender_name,
                ),
            );
            if event.cancelled {
                return false;
            }
            if event.value != requested {
                let changed: Option<GameRuleValue<i64, bool>> = match value {
                    GameRuleValue::Int(_) => event.value.parse().ok().map(GameRuleValue::Int),
                    GameRuleValue::Bool(_) => event.value.parse().ok().map(GameRuleValue::Bool),
                };
                let Some(changed) = changed.filter(|value| self.accepts_game_rule(rule, value))
                else {
                    warn!("A plugin set game rule {rule} to an invalid value");
                    return false;
                };
                value = changed;
            }
        }
        let mut new_info = (**self.level_info.load()).clone();
        match (new_info.game_rules.get_mut(rule), &value) {
            (GameRuleValue::Int(target), GameRuleValue::Int(val)) => *target = *val,
            (GameRuleValue::Bool(target), GameRuleValue::Bool(val)) => *target = *val,
            _ => return false,
        }
        self.level_info.store(Arc::new(new_info));
        if *rule == GameRule::AdvanceTime {
            let level_time = self
                .level_time
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            level_time.send_time(self);
<<<<<<< HEAD
        } else if let Some(server) = self.server.upgrade() {
            match (rule, value) {
                (GameRule::ReducedDebugInfo, GameRuleValue::Bool(enabled)) => {
                    let status = if enabled {
                        lodatium_data::entity::EntityStatus::ReducedDebugInfo as i8
                    } else {
                        lodatium_data::entity::EntityStatus::FullDebugInfo as i8
                    };
                    for player in server.get_all_players() {
                        let packet = lodatium_protocol::java::client::play::CEntityStatus::new(
                            player.entity_id(),
                            status,
                        );
                        player.try_send_client_packet(&packet);
                    }
                }
                (GameRule::ImmediateRespawn, GameRuleValue::Bool(enabled)) => {
                    let packet = lodatium_protocol::java::client::play::CGameEvent::new(
                        lodatium_protocol::java::client::play::GameEvent::EnabledRespawnScreen,
                        if enabled { 1.0 } else { 0.0 },
                    );
                    for player in server.get_all_players() {
                        player.try_send_client_packet(&packet);
                    }
                }
                (GameRule::LimitedCrafting, GameRuleValue::Bool(enabled)) => {
                    let packet = lodatium_protocol::java::client::play::CGameEvent::new(
                        lodatium_protocol::java::client::play::GameEvent::LimitedCrafting,
                        if enabled { 1.0 } else { 0.0 },
                    );
                    for player in self.players.load().iter() {
                        player.try_send_client_packet(&packet);
                    }
                }
                _ => {}
            }
        }
        true
    }

    fn accepts_game_rule(&self, rule: &GameRule, value: &GameRuleValue<i64, bool>) -> bool {
        let level_info = self.level_info.load();
        if !level_info.is_game_rule_enabled(rule) {
            warn!("Tried to set invalid game rule '{rule}' to value '{value}'");
            return false;
        }
        match (level_info.game_rules.get(rule), value) {
            (GameRuleValue::Int(_), GameRuleValue::Int(val)) => {
                let in_range = rule
                    .int_bounds()
                    .is_none_or(|(min, max)| (i64::from(min)..=i64::from(max)).contains(val));
                if !in_range {
                    warn!("Game rule {rule} value {val} is out of range");
                }
                in_range
            }
            (GameRuleValue::Bool(_), GameRuleValue::Bool(_)) => true,
            _ => false,
        }
    }

    pub fn is_spawning_monsters(&self) -> bool {
        let level_data = self.level_info.load();
        level_data.game_rules.spawn_mobs && level_data.game_rules.spawn_monsters
    }

    /// Returns whether monsters can be spawned in the world
    pub fn should_spawn_monsters(&self) -> bool {
        let level_data = self.level_info.load();
        level_data.game_rules.spawn_mobs
            && level_data.game_rules.spawn_monsters
            && level_data.difficulty != Difficulty::Peaceful
    }
}

#[cfg(test)]
mod tests {
    use crate::entity::ai::test_support::{java_sound_recipient, read_java_packets_through_marker};
    use crate::test_support::TestServer;
    use lodatium_data::dimension::Dimension;
    use lodatium_data::entity::EntityStatus;
    use lodatium_data::game_rules::{GameRule, GameRuleValue};
    use lodatium_protocol::MultiVersionJavaPacket;
    use lodatium_protocol::java::client::play::{CEntityStatus, CGameEvent, CKeepAlive, GameEvent};
    use lodatium_protocol::ser::NetworkReadExt;
    use lodatium_util::version::JavaMinecraftVersion;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn gamerule_changes_notify_online_players() -> Result<(), Box<dyn std::error::Error>> {
        let server = TestServer::new();
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, peer) = java_sound_recipient(&server, &world, "RuleTest")?;
        let client = player.client.java().ok_or("missing java client")?;
        let version = JavaMinecraftVersion::V_26_4;

        assert!(world.set_game_rule_by(
            &GameRule::ReducedDebugInfo,
            GameRuleValue::Bool(true),
            None
        ));
        assert!(world.set_game_rule_by(
            &GameRule::ReducedDebugInfo,
            GameRuleValue::Bool(false),
            None
        ));
        assert!(world.set_game_rule_by(
            &GameRule::ImmediateRespawn,
            GameRuleValue::Bool(true),
            None
        ));
        assert!(world.set_game_rule_by(
            &GameRule::ImmediateRespawn,
            GameRuleValue::Bool(false),
            None
        ));

        client.try_enqueue_packet_data_unobserved(client.serialize_packet(&CKeepAlive::new(99))?);
        let mut decoder = lodatium_protocol::java::packet_decoder::TCPNetworkDecoder::new(
            tokio::io::BufReader::new(peer),
        );
        let packets = read_java_packets_through_marker(&mut decoder, version, 99).await?;

        let statuses: Vec<i8> = packets
            .iter()
            .filter(|p| p.id == CEntityStatus::to_id(version))
            .filter_map(|p| {
                let mut r = p.payload.as_ref();
                let _id = r.get_i32_be().ok()?;
                r.get_i8().ok()
            })
            .collect();
        assert_eq!(
            statuses,
            vec![
                EntityStatus::ReducedDebugInfo as i8,
                EntityStatus::FullDebugInfo as i8
            ]
        );

        let events: Vec<(u8, u32)> = packets
            .iter()
            .filter(|p| p.id == CGameEvent::to_id(version))
            .filter_map(|p| {
                let mut r = p.payload.as_ref();
                let event = r.get_u8().ok()?;
                let value = r.get_f32_be().ok()?.to_bits();
                Some((event, value))
            })
            .collect();
        assert_eq!(
            events,
            vec![
                (GameEvent::EnabledRespawnScreen as u8, 1.0f32.to_bits()),
                (GameEvent::EnabledRespawnScreen as u8, 0.0f32.to_bits()),
            ]
        );
        Ok(())
    }
}
