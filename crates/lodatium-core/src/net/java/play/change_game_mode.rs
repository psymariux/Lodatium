#[allow(clippy::wildcard_imports)]
use super::*;

impl JavaClient {
    pub fn handle_change_game_mode(
        &self,
        player: &Arc<Player>,
        change_game_mode: &SChangeGameMode,
    ) {
        if player.permission_lvl.load() >= PermissionLvl::Two
            && player.set_gamemode(change_game_mode.game_mode)
        {
            let gamemode_string = format!("gameMode.{}", change_game_mode.game_mode.name());
            player.send_system_message(&TextComponent::translate_cross(
                translation::java::COMMANDS_GAMEMODE_SUCCESS_SELF,
                translation::bedrock::COMMANDS_GAMEMODE_SUCCESS_SELF,
                [TextComponent::translate_cross(
                    gamemode_string.clone(),
                    gamemode_string,
                    [],
                )],
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use lodatium_data::{Block, dimension::Dimension};
    use lodatium_nbt::compound::NbtCompound;
    use lodatium_protocol::java::server::play::SChangeGameMode;
    use lodatium_util::{
        GameMode, PermissionLvl, math::position::BlockPos, math::vector3::Vector3,
    };
    use lodatium_world::{chunk::ChunkData, world::BlockFlags};

    use crate::entity::EntityBase;
    use crate::entity::ai::test_support::java_sound_recipient;
    use crate::test_support::TestServer;
    use lodatium_data::entity::EntityPose;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn spectator_nbt_load_forces_flying_and_no_physics()
    -> Result<(), Box<dyn std::error::Error>> {
        let server = TestServer::new();
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = java_sound_recipient(&server, &world, "SpecLoad")?;

        let mut abilities = NbtCompound::new();
        abilities.put_bool("flying", false);
        abilities.put_bool("mayfly", false);
        let mut nbt = NbtCompound::new();
        nbt.put_int("playerGameType", GameMode::Spectator as i32);
        nbt.put_compound("abilities", abilities);

        player.read_custom_nbt(&nbt);
        assert!(player.is_spectator());
        assert!(player.get_entity().no_physics.load(Ordering::Relaxed));
        let loaded_abilities = *player
            .abilities
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(loaded_abilities.flying);
        assert!(loaded_abilities.allow_flying);
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn switching_from_spectator_updates_pose_collision_and_chunk_tickets()
    -> Result<(), Box<dyn std::error::Error>> {
        let server = TestServer::new();
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = java_sound_recipient(&server, &world, "SpecSwitch")?;
        player.permission_lvl.store(PermissionLvl::Two);
        world.level.loaded_chunks.insert(
            BlockPos::new(8, 64, 8).chunk_position(),
            ChunkData::empty_sync(0, 0),
        );

        // Disable spectator chunk generation and place a ceiling at y=66 (head room = 1.6 -> crouch).
        let mut info = (**world.level_info.load()).clone();
        info.game_rules.spectators_generate_chunks = false;
        world.level_info.store(std::sync::Arc::new(info));
        for x in 7..=9 {
            for z in 7..=9 {
                world.set_block_state(
                    &BlockPos::new(x, 66, z),
                    Block::STONE.default_state.id,
                    BlockFlags::NOTIFY_ALL,
                );
            }
        }
        player.get_entity().set_pos(Vector3::new(8.5, 64.4, 8.5));
        assert!(player.set_gamemode(GameMode::Spectator));
        assert!(player.get_entity().no_physics.load(Ordering::Relaxed));
        assert!(
            matches!(
                *player
                    .held_chunk_tickets
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
                Some((_, None, None))
            ),
            "spectator should not hold chunk tickets when rule is false"
        );

        let client = player.client.java().ok_or("expected java client")?;
        client.handle_change_game_mode(
            &player,
            &SChangeGameMode {
                game_mode: GameMode::Survival,
            },
        );

        assert_eq!(player.gamemode.load(), GameMode::Survival);
        assert!(!player.get_entity().no_physics.load(Ordering::Relaxed));
        let abilities = *player
            .abilities
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(!abilities.flying);
        assert!(!abilities.allow_flying);
        assert_eq!(player.get_entity().pose.load(), EntityPose::Crouching);
        assert!(player.get_entity().bounding_box.load().max.y < 66.0);
        assert!(matches!(
            *player
                .held_chunk_tickets
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            Some((_, Some(_), Some(_)))
        ));
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn change_game_mode_same_mode_is_noop() -> Result<(), Box<dyn std::error::Error>> {
        let server = TestServer::new();
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (player, _peer) = java_sound_recipient(&server, &world, "SameMode")?;
        player.permission_lvl.store(PermissionLvl::Two);
        assert_eq!(player.gamemode.load(), GameMode::Survival);

        let client = player.client.java().ok_or("expected java client")?;
        client.handle_change_game_mode(
            &player,
            &SChangeGameMode {
                game_mode: GameMode::Survival,
            },
        );
        assert_eq!(player.gamemode.load(), GameMode::Survival);
        assert!(!player.get_entity().no_physics.load(Ordering::Relaxed));
        Ok(())
    }
}
