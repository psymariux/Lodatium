use lodatium_data::tag::Taggable;
use lodatium_data::{
    Block, BlockState,
    block_properties::{BlockProperties, BrownMushroomBlockLikeProperties},
    tag,
};
use lodatium_util::{
    math::position::BlockPos,
    random::{RandomGenerator, RandomImpl},
};

use crate::generation::proto_chunk::GenerationCache;
use crate::generation::{
    block_predicate::BlockPredicate, block_state_provider::BlockStateProvider,
};
use crate::world::WorldPortalExt;

/// The fields a datapack can set on a huge mushroom. Built-in ones use fixed values.
pub struct HugeMushroomConfig {
    pub cap_provider: BlockStateProvider,
    pub stem_provider: BlockStateProvider,
    pub foliage_radius: i32,
    pub can_place_on: BlockPredicate,
}

pub type ConfiguredMushroom<'a> = Option<(&'a HugeMushroomConfig, &'a dyn WorldPortalExt)>;

/// The cap block with the faces of `faces`, which also sets `up` for a red cap.
pub fn mushroom_cap_state<T: GenerationCache>(
    configured: ConfiguredMushroom<'_>,
    chunk: &T,
    random: &mut RandomGenerator,
    origin: BlockPos,
    block: &Block,
    faces: BrownMushroomBlockLikeProperties,
    set_up: bool,
) -> &'static BlockState {
    let Some((config, block_registry)) = configured else {
        return BlockState::from_id(faces.to_state_id(block));
    };
    let state = config
        .cap_provider
        .get(random, origin, chunk, block_registry);
    let cap = Block::from_state_id(state.id);
    if !BrownMushroomBlockLikeProperties::handles_block_id(cap.id) {
        return state;
    }
    let mut own = BrownMushroomBlockLikeProperties::from_state_id(state.id);
    own.west = faces.west;
    own.east = faces.east;
    own.north = faces.north;
    own.south = faces.south;
    if set_up {
        own.up = faces.up;
    }
    BlockState::from_id(own.to_state_id(cap))
}

pub fn place_mushroom_stem<T: GenerationCache>(
    configured: ConfiguredMushroom<'_>,
    chunk: &mut T,
    random: &mut RandomGenerator,
    origin: BlockPos,
    tree_height: i32,
) {
    let stem_props = BrownMushroomBlockLikeProperties {
        up: false,
        down: false,
        north: true,
        east: true,
        south: true,
        west: true,
    };
    for i in 0..tree_height {
        let stem_state = configured.map_or_else(
            || BlockState::from_id(stem_props.to_state_id(&Block::MUSHROOM_STEM)),
            |(config, block_registry)| {
                config
                    .stem_provider
                    .get(random, origin, chunk, block_registry)
            },
        );
        let stem_pos = BlockPos::new(origin.0.x, origin.0.y + i, origin.0.z);
        place_mushroom_block(chunk, &stem_pos, stem_state);
    }
}

pub fn mushroom_tree_height(random: &mut RandomGenerator) -> i32 {
    let mut height = random.next_bounded_i32(3) + 4;
    if random.next_bounded_i32(12) == 0 {
        height *= 2;
    }
    height
}

pub fn place_mushroom_block<T: GenerationCache>(
    chunk: &mut T,
    pos: &BlockPos,
    state: &'static BlockState,
) {
    let (current_block, current_state) = chunk.get_block_and_state(pos);
    if current_state.is_air()
        || current_block.has_tag(&tag::Block::MINECRAFT_REPLACEABLE_BY_MUSHROOMS)
    {
        chunk.set_block_state(&pos.0, state);
    }
}

pub struct HugeBrownMushroomFeature;

impl HugeBrownMushroomFeature {
    const FOLIAGE_RADIUS: i32 = 3;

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
        let tree_height = mushroom_tree_height(random);

        let min_y = i32::from(min_y);
        let max_y = min_y + i32::from(height);
        if pos.0.y < min_y + 1 || pos.0.y + tree_height + 1 > max_y {
            return false;
        }

        let can_place = configured.map_or_else(
            || {
                chunk
                    .get_block(&pos.down())
                    .has_tag(&tag::Block::MINECRAFT_HUGE_BROWN_MUSHROOM_CAN_PLACE_ON)
            },
            |(config, block_registry)| config.can_place_on.test(block_registry, chunk, &pos.down()),
        );
        if !can_place {
            return false;
        }
        let foliage_radius =
            configured.map_or(Self::FOLIAGE_RADIUS, |(config, _)| config.foliage_radius);

        for dy in 0..=tree_height {
            let radius = if dy <= 3 { 0 } else { foliage_radius };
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
        let cap_y = pos.0.y + tree_height;
        for j in -radius..=radius {
            for k in -radius..=radius {
                let on_x_edge = j == -radius || j == radius;
                let on_z_edge = k == -radius || k == radius;

                if on_x_edge && on_z_edge {
                    continue;
                }

                let props = BrownMushroomBlockLikeProperties {
                    up: true,
                    down: false,
                    west: j == -radius || (on_z_edge && j == 1 - radius),
                    east: j == radius || (on_z_edge && j == radius - 1),
                    north: k == -radius || (on_x_edge && k == 1 - radius),
                    south: k == radius || (on_x_edge && k == radius - 1),
                };
                let state = mushroom_cap_state(
                    configured,
                    chunk,
                    random,
                    pos,
                    &Block::BROWN_MUSHROOM_BLOCK,
                    props,
                    false,
                );
                let cap_pos = BlockPos::new(pos.0.x + j, cap_y, pos.0.z + k);
                place_mushroom_block(chunk, &cap_pos, state);
            }
        }

        place_mushroom_stem(configured, chunk, random, pos, tree_height);

        true
    }
}
