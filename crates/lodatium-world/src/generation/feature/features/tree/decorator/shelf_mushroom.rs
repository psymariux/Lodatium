use lodatium_data::{
    Block, BlockDirection, BlockId, BlockState,
    block_properties::{HorizontalFacing, ShelfMushroomLikeProperties},
};
use lodatium_util::{
    math::position::BlockPos,
    random::{RandomGenerator, RandomImpl},
};

use crate::generation::proto_chunk::GenerationCache;

const PER_SIDE_PLACEMENT_CHANCE: f32 = 0.25;

pub struct ShelfMushroomTreeDecorator {
    pub probability: f32,
}

impl ShelfMushroomTreeDecorator {
    pub fn generate<T: GenerationCache>(
        &self,
        chunk: &mut T,
        random: &mut RandomGenerator,
        log_positions: &[BlockPos],
        decorations: &mut Vec<BlockPos>,
    ) {
        if random.next_f32() >= self.probability {
            return;
        }
        let (Some(first), Some(last)) = (log_positions.first(), log_positions.last()) else {
            return;
        };
        if first.0.y == last.0.y {
            let sides = if first.0.x == last.0.x {
                [HorizontalFacing::East, HorizontalFacing::West]
            } else {
                [HorizontalFacing::North, HorizontalFacing::South]
            };
            for &log in log_positions {
                for facing in sides {
                    if random.next_f32() > PER_SIDE_PLACEMENT_CHANCE {
                        continue;
                    }
                    let pos = beside(log, facing);
                    if is_free(chunk, pos)
                        && !has_mushroom_beside(chunk, pos)
                        && !has_mushroom_beside(chunk, log)
                    {
                        place(chunk, random, pos, facing, decorations);
                    }
                }
            }
        } else {
            let side = BlockDirection::random_horizontal(random);
            let clockwise = BlockDirection::from_cardinal_direction(side)
                .rotate_clockwise()
                .to_horizontal_facing()
                .unwrap_or(side);
            for &log in log_positions {
                if !(1..=4).contains(&(log.0.y - first.0.y)) {
                    continue;
                }
                for facing in [side, clockwise] {
                    if random.next_f32() > PER_SIDE_PLACEMENT_CHANCE {
                        continue;
                    }
                    let pos = beside(log, facing);
                    if is_free(chunk, pos) && !has_mushroom(chunk, pos.down()) {
                        place(chunk, random, pos, facing, decorations);
                        break;
                    }
                }
            }
        }
    }
}

fn beside(pos: BlockPos, facing: HorizontalFacing) -> BlockPos {
    pos.offset(BlockDirection::from_cardinal_direction(facing).to_offset())
}

/// Replaceable, with no water in it or next to it.
fn is_free<T: GenerationCache>(chunk: &T, pos: BlockPos) -> bool {
    let block = |pos: BlockPos| GenerationCache::get_block_state(chunk, &pos.0);
    block(pos).to_state().replaceable()
        && block(pos).to_block_id() != BlockId::WATER
        && BlockDirection::horizontal_worldgen()
            .into_iter()
            .all(|facing| block(beside(pos, facing)).to_block_id() != BlockId::WATER)
}

fn has_mushroom<T: GenerationCache>(chunk: &T, pos: BlockPos) -> bool {
    GenerationCache::get_block_state(chunk, &pos.0).to_block_id() == BlockId::SHELF_MUSHROOM
}

fn has_mushroom_beside<T: GenerationCache>(chunk: &T, pos: BlockPos) -> bool {
    BlockDirection::horizontal_worldgen()
        .into_iter()
        .any(|facing| has_mushroom(chunk, beside(pos, facing)))
}

fn place<T: GenerationCache>(
    chunk: &mut T,
    random: &mut RandomGenerator,
    pos: BlockPos,
    facing: HorizontalFacing,
    decorations: &mut Vec<BlockPos>,
) {
    let props = ShelfMushroomLikeProperties {
        age: random.next_bounded_i32(2) as u8,
        facing,
    };
    let state = props.to_state_id(&Block::SHELF_MUSHROOM);
    chunk.set_block_state(&pos.0, BlockState::from_id(state));
    decorations.push(pos);
}
