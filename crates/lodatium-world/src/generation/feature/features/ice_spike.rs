use lodatium_data::{Block, BlockId, BlockState, block_properties::is_air, tag};
use lodatium_util::{
    math::{position::BlockPos, vector3::Vector3},
    random::{RandomGenerator, RandomImpl},
};

use crate::generation::block_predicate::BlockPredicate;
use crate::generation::proto_chunk::GenerationCache;
use crate::world::WorldPortalExt;

pub struct IceSpikeFeature;

/// `minecraft:spike`, the ice spike with a datapack's own block and tests.
pub struct SpikeFeature {
    pub state: &'static BlockState,
    pub can_place_on: BlockPredicate,
    pub can_replace: BlockPredicate,
}

impl SpikeFeature {
    pub fn generate<T: GenerationCache>(
        &self,
        chunk: &mut T,
        block_registry: &dyn WorldPortalExt,
        random: &mut RandomGenerator,
        pos: BlockPos,
    ) -> bool {
        grow(
            chunk,
            random,
            pos,
            self.state,
            |chunk, ground| self.can_place_on.test(block_registry, chunk, &ground),
            |chunk, target| self.can_replace.test(block_registry, chunk, &target),
        )
    }
}

impl IceSpikeFeature {
    pub fn generate<T: GenerationCache>(
        chunk: &mut T,
        _min_y: i8,
        _height: u16,
        _feature: lodatium_data::placed_feature::PlacedFeature,
        random: &mut RandomGenerator,
        pos: BlockPos,
    ) -> bool {
        grow(
            chunk,
            random,
            pos,
            Block::PACKED_ICE.default_state,
            |chunk, ground| {
                GenerationCache::get_block_state(chunk, &ground.0).to_block_id()
                    == Block::SNOW_BLOCK.id
            },
            |chunk, target| {
                let block = GenerationCache::get_block_state(chunk, &target.0).to_block_id();
                block.has_tag(tag::Block::MINECRAFT_DIRT)
                    || block == BlockId::SNOW_BLOCK
                    || block == BlockId::ICE
            },
        )
    }
}

fn grow<T: GenerationCache>(
    chunk: &mut T,
    random: &mut RandomGenerator,
    pos: BlockPos,
    spike: &'static BlockState,
    can_place_on: impl Fn(&T, BlockPos) -> bool,
    can_replace: impl Fn(&T, BlockPos) -> bool,
) -> bool {
    let mut origin = pos.0;

    // Walk down while block is air, staying above minY + 2
    while chunk.is_air(&origin) && origin.y > chunk.bottom_y() as i32 + 2 {
        origin.y -= 1;
    }

    if !can_place_on(chunk, BlockPos(origin)) {
        return false;
    }

    origin.y += random.next_bounded_i32(4);
    let height = random.next_bounded_i32(4) + 7;
    let width = height / 4 + random.next_bounded_i32(2);

    // Occasionally create extra-tall spires
    if width > 1 && random.next_bounded_i32(60) == 0 {
        origin.y += 10 + random.next_bounded_i32(30);
    }

    for y_off in 0..height {
        let scale = (1.0f32 - y_off as f32 / height as f32) * width as f32;
        let new_width = scale.ceil() as i32;

        for xo in -new_width..=new_width {
            let dx = xo.abs() as f32 - 0.25f32;

            for zo in -new_width..=new_width {
                let dz = zo.abs() as f32 - 0.25f32;

                let in_sphere = (xo == 0 && zo == 0) || (dx * dx + dz * dz <= scale * scale);
                let edge =
                    xo == -new_width || xo == new_width || zo == -new_width || zo == new_width;

                // Only positions inside the circle draw for the edge.
                if in_sphere && (!edge || random.next_f32() <= 0.75f32) {
                    // Grow upward
                    let place_pos = origin.add(&Vector3::new(xo, y_off, zo));
                    if is_air(GenerationCache::get_block_state(chunk, &place_pos))
                        || can_replace(chunk, BlockPos(place_pos))
                    {
                        chunk.set_block_state(&place_pos, spike);
                    }

                    // Mirror downward
                    if y_off != 0 && new_width > 1 {
                        let neg_pos = origin.add(&Vector3::new(xo, -y_off, zo));
                        if is_air(GenerationCache::get_block_state(chunk, &neg_pos))
                            || can_replace(chunk, BlockPos(neg_pos))
                        {
                            chunk.set_block_state(&neg_pos, spike);
                        }
                    }
                }
            }
        }
    }

    // Build roots downward from the spike base
    let pillar_width = (width - 1).clamp(0, 1);

    for xo in -pillar_width..=pillar_width {
        for zo in -pillar_width..=pillar_width {
            let mut ice_block = origin.add(&Vector3::new(xo, -1, zo));
            // Corner positions get a short random run; others run 50 blocks
            let mut run_length: i32 = if xo.abs() == 1 && zo.abs() == 1 {
                random.next_bounded_i32(5)
            } else {
                50
            };

            while ice_block.y > 50 {
                let state_id = GenerationCache::get_block_state(chunk, &ice_block);
                if !is_air(state_id)
                    && !can_replace(chunk, BlockPos(ice_block))
                    && state_id != spike.id
                {
                    break;
                }

                chunk.set_block_state(&ice_block, spike);
                ice_block.y -= 1;
                run_length -= 1;
                if run_length <= 0 {
                    ice_block.y -= random.next_bounded_i32(5) + 1;
                    run_length = random.next_bounded_i32(5);
                }
            }
        }
    }

    true
}
