use std::sync::Arc;

use lodatium_data::{Block, BlockDirection, world::WorldEvent};
use lodatium_util::math::{position::BlockPos, vector3::Vector3};
use lodatium_world::world::BlockFlags;

use crate::world::World;

type EndPortalFrameProperties = lodatium_data::block_properties::EndPortalFrameLikeProperties;

pub struct EndPortal;

impl EndPortal {
    pub fn get_new_portal(world: &Arc<World>, pos: BlockPos) {
        if let Some(origin) = Self::find_portal(world, pos) {
            // EnderEyeItem uses the match origin even for a rotated pattern.
            Self::create_portal(world, origin.add(-2, 0, -2));
        }
    }

    fn find_portal(world: &World, pos: BlockPos) -> Option<BlockPos> {
        use lodatium_data::block_properties::HorizontalFacing::{East, North, South, West};

        // BlockPattern.find visits candidate origins in X, Y, Z order. Only the
        // twelve edge frames matter, and their facings are absolute.
        let mut cache = rustc_hash::FxHashMap::default();
        let mut facing = |at: BlockPos| {
            *cache.entry(at).or_insert_with(|| {
                let state = world.get_block_state_id_if_loaded(&at)?;
                if state.to_block() != &Block::END_PORTAL_FRAME {
                    return None;
                }
                let frame = EndPortalFrameProperties::from_state_id(state);
                frame.eye.then_some(frame.facing)
            })
        };
        for origin in BlockPos::between_closed(pos, pos.add(4, 4, 4)) {
            for forward in BlockDirection::all() {
                for up in BlockDirection::all() {
                    if forward == up || forward == up.opposite() {
                        continue;
                    }
                    let right = forward.to_offset().cross(&up.to_offset());
                    let down = up.opposite().to_offset();
                    let at = |x, y| origin.offset_dir(right, x).offset_dir(down, y);
                    if (1..=3).all(|i| {
                        facing(at(0, i)) == Some(West)
                            && facing(at(4, i)) == Some(East)
                            && facing(at(i, 0)) == Some(North)
                            && facing(at(i, 4)) == Some(South)
                    }) {
                        return Some(origin);
                    }
                }
            }
        }
        None
    }

    pub(super) const END_SPAWN_POINT: BlockPos = BlockPos::new(100, 50, 0);

    pub(crate) fn create_platform(world: &Arc<World>) -> bool {
        let mut complete = true;
        let origin = Self::END_SPAWN_POINT.add(0, -1, 0);
        for z in -2..=2 {
            for x in -2..=2 {
                for y in -1..=2 {
                    let pos = origin.add(x, y, z);
                    let block = if y == -1 {
                        &Block::OBSIDIAN
                    } else {
                        &Block::AIR
                    };
                    if world.get_block(&pos) != block {
                        complete &= Self::replace(world, pos, block, BlockFlags::NOTIFY_ALL);
                    }
                }
            }
        }
        complete
    }

    fn replace(world: &Arc<World>, pos: BlockPos, block: &Block, flags: BlockFlags) -> bool {
        if !world.get_block_state(&pos).is_air()
            && world
                .break_block(&pos, None, BlockFlags::NOTIFY_ALL)
                .is_none()
        {
            return false;
        }
        world.set_block_state(&pos, block.default_state.id, flags);
        true
    }

    fn create_portal(world: &Arc<World>, pos: BlockPos) {
        for x in -1..=1 {
            for z in -1..=1 {
                Self::replace(
                    world,
                    pos.offset(Vector3::new(x, 0, z)),
                    &Block::END_PORTAL,
                    BlockFlags::NOTIFY_LISTENERS,
                );
            }
        }

        if BlockPos::between_closed(pos.add(-1, 0, -1), pos.add(1, 0, 1))
            .all(|at| world.get_block(&at) == &Block::END_PORTAL)
        {
            world.sync_global_world_event(WorldEvent::SoundEndPortalSpawn, pos, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestServer;
    use lodatium_data::block_properties::HorizontalFacing::{East, North, South, West};
    use lodatium_data::dimension::Dimension;
    use lodatium_world::chunk::ChunkData;

    #[tokio::test]
    async fn portal_search_includes_corner_and_rejects_a_reversed_frame()
    -> Result<(), Box<dyn std::error::Error>> {
        let server = TestServer::new();
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let corner = BlockPos::new(4, 64, 4);
        world
            .level
            .loaded_chunks
            .insert(corner.chunk_position(), ChunkData::empty_sync(0, 0));
        let frame = |x, z, facing| {
            let state = EndPortalFrameProperties { eye: true, facing };
            world.set_block_state(
                &corner.add(x, 0, z),
                state.to_state_id(&Block::END_PORTAL_FRAME),
                BlockFlags::empty(),
            );
        };
        for i in 1..=3 {
            frame(0, i, East);
            frame(4, i, West);
            frame(i, 0, South);
            frame(i, 4, North);
        }
        frame(0, 0, West);
        frame(4, 2, East);
        assert_eq!(EndPortal::find_portal(&world, corner), None);
        frame(4, 2, West);
        assert_eq!(
            EndPortal::find_portal(&world, corner),
            Some(corner.add(4, 0, 4))
        );
        Ok(())
    }
}
