//! Vanilla `PlayerSpawnFinder`: where a player without a spawn point of its own appears.

use lodatium_data::{BlockDirection, entity::EntityType, fluid::Fluid};
use lodatium_util::{
    GameMode,
    math::{position::BlockPos, vector2::Vector2},
};
use lodatium_world::{chunk::ChunkHeightmapType, chunk_system::ChunkLoading};
use rand::RngExt;

use crate::entity::Entity;
use crate::world::World;

/// Keeps the chunks the search has read loaded until it ends.
struct SearchChunks<'a> {
    world: &'a World,
    held: Vec<Vector2<i32>>,
}

impl SearchChunks<'_> {
    async fn load(&mut self, pos: BlockPos) -> Option<()> {
        let chunk = pos.chunk_position();
        if !self.held.contains(&chunk) {
            self.held.push(chunk);
            self.world
                .add_loading_ticket(chunk, ChunkLoading::FULL_CHUNK_LEVEL);
        }
        self.world.level.try_get_or_fetch_chunk(chunk, |_| ()).await
    }
}

impl Drop for SearchChunks<'_> {
    fn drop(&mut self) {
        for &chunk in &self.held {
            self.world
                .remove_loading_ticket(chunk, ChunkLoading::FULL_CHUNK_LEVEL);
        }
    }
}

pub struct PlayerSpawnFinder;

impl PlayerSpawnFinder {
    /// The block to stand in around `spawn`, or `None` if a chunk cannot be loaded.
    pub async fn find_spawn(world: &World, spawn: BlockPos) -> Option<BlockPos> {
        const ABSOLUTE_MAX_ATTEMPTS: i32 = 1024;
        let mode = world
            .server
            .upgrade()?
            .defaultgamemode
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .gamemode;
        if mode == GameMode::Spectator {
            return Some(spawn);
        }
        let mut chunks = SearchChunks {
            world,
            held: Vec::new(),
        };
        if mode != GameMode::Adventure {
            let border = world
                .worldborder
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get_distance_to_border(f64::from(spawn.0.x), f64::from(spawn.0.z))
                .floor() as i32;
            let radius = if border <= 1 {
                1
            } else {
                world
                    .level_info
                    .load()
                    .game_rules
                    .respawn_radius
                    .clamp(0, i64::from(border)) as i32
            };
            let side = radius.saturating_mul(2).saturating_add(1);
            let count = side.saturating_mul(side).min(ABSOLUTE_MAX_ATTEMPTS);
            let step = if count <= 16 { count - 1 } else { 17 };
            let offset = rand::rng().random_range(0..count);
            for index in 0..count {
                let value = (offset + step * index) % count;
                let x = spawn.0.x + value % side - radius;
                let z = spawn.0.z + value / side - radius;
                chunks.load(BlockPos::new(x, 0, z)).await?;
                if let Some(pos) = Self::level_respawn_pos(world, x, z)
                    && Self::clear_for_player(world, pos)
                {
                    return Some(pos);
                }
            }
        }

        chunks.load(spawn).await?;
        let mut pos = spawn;
        while pos.0.y < world.get_top_y() && !Self::clear_for_player(world, pos) {
            pos = pos.up();
        }
        while pos.0.y > world.min_y + 1 && Self::clear_for_player(world, pos.down()) {
            pos = pos.down();
        }
        Some(pos)
    }

    fn clear_for_player(world: &World, pos: BlockPos) -> bool {
        let player = &EntityType::PLAYER;
        let bounds =
            Entity::make_bounding_box(player, pos.to_f64(), &Entity::type_dimensions(player));
        world.is_space_empty(bounds)
            && !world.contains_any_liquid(bounds)
            && world.no_entity_collision(None, bounds)
    }

    fn level_respawn_pos(world: &World, x: i32, z: i32) -> Option<BlockPos> {
        // ChunkGenerator.getSpawnHeight for ceiling dimensions.
        const DEFAULT_SPAWN_HEIGHT: i32 = 64;
        let top = if world.dimension.has_ceiling {
            DEFAULT_SPAWN_HEIGHT
        } else {
            world.get_heightmap_height(ChunkHeightmapType::MotionBlocking, x, z)
        };
        if top < world.min_y {
            return None;
        }
        let surface = world.get_heightmap_height(ChunkHeightmapType::WorldSurface, x, z);
        if surface <= top {
            // Lodatium doesn't store OCEAN_FLOOR. Its predicate on the surface
            // block tells us whether the two heights differ.
            let state = world.get_block_state(&BlockPos::new(x, surface, z));
            if surface >= world.min_y
                && !lodatium_data::block_properties::blocks_movement(state, state.id.to_block_id())
            {
                return None;
            }
        }
        for y in (world.min_y..=top + 1).rev() {
            let pos = BlockPos::new(x, y, z);
            let state = world.get_block_state(&pos);
            if Fluid::of_block_state(state.id) != &Fluid::EMPTY {
                break;
            }
            if state.is_collision_face_full(BlockDirection::Up) {
                return Some(pos.up());
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::entity::ai::test_support;
    use crate::test_support::TestServer;
    use lodatium_data::Block;
    use lodatium_data::dimension::Dimension;
    use lodatium_data::game_rules::{GameRule, GameRuleValue};
    use lodatium_world::{chunk::ChunkData, world::BlockFlags};

    #[tokio::test]
    async fn the_search_takes_a_dry_floor_inside_respawn_radius()
    -> Result<(), Box<dyn std::error::Error>> {
        let server = TestServer::new();
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let spawn = BlockPos::new(8, 70, 8);
        world
            .level
            .loaded_chunks
            .insert(spawn.chunk_position(), ChunkData::empty_sync(0, 0));
        world.set_game_rule(&GameRule::RespawnRadius, GameRuleValue::Int(1));
        world.set_block_state(
            &spawn.down(),
            Block::STONE.default_state.id,
            BlockFlags::empty(),
        );
        world.set_block_state(&spawn, Block::WATER.default_state.id, BlockFlags::empty());
        let floor = spawn.add(-1, -3, 1);
        world.set_block_state(&floor, Block::STONE.default_state.id, BlockFlags::empty());
        assert_eq!(
            PlayerSpawnFinder::find_spawn(&world, spawn).await,
            Some(floor.up())
        );
        world.set_game_rule(&GameRule::RespawnRadius, GameRuleValue::Int(0));
        assert_eq!(
            PlayerSpawnFinder::find_spawn(&world, spawn).await,
            Some(spawn.up())
        );
        Ok(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn respawns_without_a_bed_spread_over_the_respawn_radius()
    -> Result<(), Box<dyn std::error::Error>> {
        const RADIUS: i32 = 3;
        let server = TestServer::new();
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (spawn, ..) = world.get_spawn_location();
        let center = spawn.chunk_position();
        for x in center.x - 1..=center.x + 1 {
            for z in center.y - 1..=center.y + 1 {
                world
                    .level
                    .loaded_chunks
                    .insert(Vector2::new(x, z), ChunkData::empty_sync(x, z));
            }
        }
        for x in -RADIUS..=RADIUS {
            for z in -RADIUS..=RADIUS {
                world.set_block_state(
                    &spawn.add(x, -1, z),
                    Block::STONE.default_state.id,
                    BlockFlags::FORCE_STATE,
                );
            }
        }
        world.set_game_rule(
            &GameRule::RespawnRadius,
            GameRuleValue::Int(i64::from(RADIUS)),
        );
        let (player, mut peer) = test_support::java_sound_recipient(&server, &world, "Spread")?;
        tokio::spawn(async move { tokio::io::copy(&mut peer, &mut tokio::io::sink()).await });

        let mut columns = HashSet::new();
        for _ in 0..12 {
            world.respawn_player(&player, false).await;
            let pos = player.position();
            let pos = BlockPos::new(
                pos.x.floor() as i32,
                pos.y.floor() as i32,
                pos.z.floor() as i32,
            );
            assert_eq!(pos.0.y, spawn.0.y);
            assert!((pos.0.x - spawn.0.x).abs() <= RADIUS);
            assert!((pos.0.z - spawn.0.z).abs() <= RADIUS);
            columns.insert((pos.0.x, pos.0.z));
        }
        assert!(columns.len() > 1);
        Ok(())
    }
}
