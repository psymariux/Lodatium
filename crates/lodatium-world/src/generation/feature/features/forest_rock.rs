use crate::generation::block_predicate::BlockPredicate;
use crate::generation::proto_chunk::GenerationCache;
use crate::world::WorldPortalExt;
use lodatium_data::BlockState;
use lodatium_data::tag;
use lodatium_util::{
    math::position::BlockPos,
    random::{RandomGenerator, RandomImpl},
};

pub struct ForestRockFeature {
    pub state: &'static BlockState,
}

/// `minecraft:block_blob`, the forest rock with a datapack's own ground test.
pub struct BlockBlobFeature {
    pub state: &'static BlockState,
    pub can_place_on: BlockPredicate,
}

impl BlockBlobFeature {
    pub fn generate<T: GenerationCache>(
        &self,
        chunk: &mut T,
        block_registry: &dyn WorldPortalExt,
        random: &mut RandomGenerator,
        pos: BlockPos,
    ) -> bool {
        grow(chunk, random, pos, self.state, |chunk, below| {
            self.can_place_on.test(block_registry, chunk, &below)
        })
    }
}

impl ForestRockFeature {
    pub fn generate<T: GenerationCache>(
        &self,
        chunk: &mut T,
        random: &mut RandomGenerator,
        pos: BlockPos,
    ) -> bool {
        grow(chunk, random, pos, self.state, |chunk, below| {
            let below_id = GenerationCache::get_block_state(chunk, &below.0).to_block_id();
            !chunk.is_air(&below.0)
                && (below_id.has_tag(tag::Block::MINECRAFT_DIRT)
                    || below_id.has_tag(tag::Block::MINECRAFT_BASE_STONE_OVERWORLD))
        })
    }
}

fn grow<T: GenerationCache>(
    chunk: &mut T,
    random: &mut RandomGenerator,
    mut pos: BlockPos,
    block_state: &'static BlockState,
    can_place_on: impl Fn(&T, BlockPos) -> bool,
) -> bool {
    loop {
        if pos.0.y <= chunk.bottom_y() as i32 + 3 {
            return false;
        }
        if can_place_on(chunk, pos.down()) {
            break;
        }
        pos = pos.down();
    }

    for _ in 0..3 {
        let xr = random.next_bounded_i32(2);
        let yr = random.next_bounded_i32(2);
        let zr = random.next_bounded_i32(2);
        let threshold = (xr + yr + zr) as f32 * 0.333f32 + 0.5f32;
        let threshold_sq = threshold * threshold;

        let start = BlockPos::new(pos.0.x - xr, pos.0.y - yr, pos.0.z - zr);
        let end = BlockPos::new(pos.0.x + xr, pos.0.y + yr, pos.0.z + zr);

        for candidate in BlockPos::iterate(start, end) {
            let dx = (candidate.0.x - pos.0.x) as f32;
            let dy = (candidate.0.y - pos.0.y) as f32;
            let dz = (candidate.0.z - pos.0.z) as f32;
            if dx * dx + dy * dy + dz * dz <= threshold_sq {
                chunk.set_block_state(&candidate.0, block_state);
            }
        }

        pos = pos.add(
            -1 + random.next_bounded_i32(2),
            -random.next_bounded_i32(2),
            -1 + random.next_bounded_i32(2),
        );
    }

    true
}
