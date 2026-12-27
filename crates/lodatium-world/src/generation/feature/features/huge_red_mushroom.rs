use lodatium_data::tag::Taggable;
use lodatium_data::{Block, block_properties::BrownMushroomBlockLikeProperties, tag};
use lodatium_util::{math::position::BlockPos, random::RandomGenerator};

use super::huge_brown_mushroom::{
    ConfiguredMushroom, mushroom_cap_state, place_mushroom_block, place_mushroom_stem,
};
use crate::generation::proto_chunk::GenerationCache;

pub struct HugeRedMushroomFeature;

impl HugeRedMushroomFeature {
    const FOLIAGE_RADIUS: i32 = 2;

    #[allow(clippy::unused_self)]
    pub fn generate<T: GenerationCache>(
        &self,
        chunk: &mut T,
        min_y: i8,
        height: u16,
        _feature: lodatium_data::placed_feature::PlacedFeature,
        random: &mut RandomGenerator,
        pos: BlockPos,
    ) -> bool {
        Self::grow(None, chunk, min_y, height, random, pos)
    }

    pub fn grow<T: GenerationCache>(
        configured: ConfiguredMushroom<'_>,
        chunk: &mut T,
        min_y: i8,
        height: u16,
        random: &mut RandomGenerator,
        pos: BlockPos,
    ) -> bool {
        let tree_height = super::huge_brown_mushroom::mushroom_tree_height(random);

        let min_y = i32::from(min_y);
        let max_y = min_y + i32::from(height);
        if pos.0.y < min_y + 1 || pos.0.y + tree_height + 1 > max_y {
            return false;
        }

        let can_place = configured.map_or_else(
            || {
                chunk
                    .get_block(&pos.down())
                    .has_tag(&tag::Block::MINECRAFT_HUGE_RED_MUSHROOM_CAN_PLACE_ON)
            },
            |(config, block_registry)| config.can_place_on.test(block_registry, chunk, &pos.down()),
        );
        if !can_place {
            return false;
        }
        let foliage_radius =
            configured.map_or(Self::FOLIAGE_RADIUS, |(config, _)| config.foliage_radius);

        for dy in 0..=tree_height {
            // Vanilla's red mushroom only asks for a free column.
            let radius = if configured.is_none() && dy >= tree_height - 3 {
                foliage_radius
            } else {
                0
            };
            for dx in -radius..=radius {
                for dz in -radius..=radius {
                    let check_pos = BlockPos::new(pos.0.x + dx, pos.0.y + dy, pos.0.z + dz);
                    let (block, state) = chunk.get_block_and_state(&check_pos);
                    if !state.is_air() && !block.has_tag(&tag::Block::MINECRAFT_LEAVES) {
                        return false;
                    }
                }
            }
        }

        let radius = foliage_radius;
        for i in (tree_height - 3)..=tree_height {
            let j = if i < tree_height { radius } else { radius - 1 };
            let k = radius - 2;

            for l in -j..=j {
                for m in -j..=j {
                    let on_x_edge = l == -j || l == j;
                    let on_z_edge = m == -j || m == j;

                    if i < tree_height && on_x_edge == on_z_edge {
                        continue;
                    }

                    let props = BrownMushroomBlockLikeProperties {
                        up: i >= tree_height - 1,
                        down: false,
                        west: l < -k,
                        east: l > k,
                        north: m < -k,
                        south: m > k,
                    };
                    let state = mushroom_cap_state(
                        configured,
                        chunk,
                        random,
                        pos,
                        &Block::RED_MUSHROOM_BLOCK,
                        props,
                        true,
                    );
                    let cap_pos = BlockPos::new(pos.0.x + l, pos.0.y + i, pos.0.z + m);
                    place_mushroom_block(chunk, &cap_pos, state);
                }
            }
        }

        place_mushroom_stem(configured, chunk, random, pos, tree_height);

        true
    }
}
