use std::sync::Arc;

use lodatium_data::{BlockState, BlockStateId, Mirror, Rotation};
use lodatium_nbt::compound::NbtCompound;
use lodatium_util::{
    HeightMap,
    math::{position::BlockPos, vector3::Vector3},
    random::{RandomGenerator, RandomImpl},
};

use crate::generation::proto_chunk::GenerationCache;
use crate::generation::structure::template::{
    BlockPlacer, BlockStateResolver, StructureProcessor, StructureTemplate, get_template,
    load_processor_list, place_template_entities, place_template_with_options,
};

pub struct TemplateEntry {
    pub weight: i32,
    pub template: String,
    pub rotations: Vec<Rotation>,
}

pub enum TemplateProcessors {
    Named(String),
    Inline(Arc<[StructureProcessor]>),
}

/// `minecraft:template`: places one weighted structure template centred on the origin.
pub struct TemplateFeature {
    pub templates: Vec<TemplateEntry>,
    pub processors: TemplateProcessors,
}

impl TemplateFeature {
    pub fn generate<T: GenerationCache>(
        &self,
        chunk: &mut T,
        random: &mut RandomGenerator,
        origin: BlockPos,
    ) -> bool {
        let total: i32 = self.templates.iter().map(|t| t.weight).sum();
        if total <= 0 {
            return false;
        }
        let mut roll = random.next_bounded_i32(total);
        let Some(entry) = self.templates.iter().find(|t| {
            roll -= t.weight;
            roll < 0
        }) else {
            return false;
        };
        let rotation =
            entry.rotations[random.next_bounded_i32(entry.rotations.len() as i32) as usize];
        let Some(template) = get_template(&entry.template) else {
            return false;
        };
        let size = template.size;
        let (offset_x, offset_z) = rotation.rotate_offset(-(size.x / 2), -(size.z / 2));
        // Vanilla rotates around the position; `place_template` keeps the box on its positive side.
        let (corner_x, corner_z) = match rotation {
            Rotation::None => (0, 0),
            Rotation::Clockwise90 => (1 - size.z, 0),
            Rotation::Rotate180 => (1 - size.x, 1 - size.z),
            Rotation::CounterClockwise90 => (0, 1 - size.x),
        };
        let corner = Vector3::new(
            origin.0.x + offset_x + corner_x,
            origin.0.y,
            origin.0.z + offset_z + corner_z,
        );
        let processors = match &self.processors {
            TemplateProcessors::Named(id) => load_processor_list(id),
            TemplateProcessors::Inline(processors) => processors.clone(),
        };
        let mut placer = CachePlacer(chunk);
        place_template_with_options(
            &mut placer,
            &template,
            corner,
            (0, 0),
            rotation,
            false,
            true,
            &processors,
            None,
            true,
        );
        place_structure_blocks(&mut placer, &template, corner, rotation);
        place_template_entities(&mut placer, &template, corner, rotation, None, true);
        !template.blocks.is_empty()
    }
}

/// Vanilla's template feature, unlike its structure pieces, places structure blocks too.
fn place_structure_blocks(
    placer: &mut impl BlockPlacer,
    template: &StructureTemplate,
    corner: Vector3<i32>,
    rotation: Rotation,
) {
    for block in &template.blocks {
        let Some(entry) = template.palette.get(block.state as usize) else {
            continue;
        };
        if entry.name != "minecraft:structure_block" {
            continue;
        }
        let Some(state) = BlockStateResolver::resolve(entry, rotation, Mirror::default()) else {
            continue;
        };
        let pos = corner.add(&rotation.transform_pos(block.pos, template.size));
        placer.set_block_state(&pos, state);
        if let Some(mut nbt) = block.nbt.clone() {
            nbt.put_string("id", "minecraft:structure_block".to_owned());
            nbt.put_int("x", pos.x);
            nbt.put_int("y", pos.y);
            nbt.put_int("z", pos.z);
            placer.add_block_entity(nbt);
        }
    }
}

/// Routes template blocks to the chunks of a generation region.
struct CachePlacer<'a, T: GenerationCache>(&'a mut T);

impl<T: GenerationCache> BlockPlacer for CachePlacer<'_, T> {
    fn get_block_state(&self, pos: &Vector3<i32>) -> BlockStateId {
        GenerationCache::get_block_state(self.0, pos)
    }

    fn set_block_state(&mut self, pos: &Vector3<i32>, state: &BlockState) {
        GenerationCache::set_block_state(self.0, pos, state);
    }

    fn add_block_entity(&mut self, nbt: NbtCompound) {
        let (Some(x), Some(z)) = (nbt.get_int("x"), nbt.get_int("z")) else {
            return;
        };
        if let Some(chunk) = self.0.get_chunk_mut(x >> 4, z >> 4) {
            chunk.add_block_entity(nbt);
        }
    }

    fn add_template_entity(&mut self, nbt: NbtCompound, finalize: bool) {
        self.0
            .get_center_chunk_mut()
            .add_template_entity(nbt, finalize);
    }

    fn get_height(&self, heightmap: HeightMap, x: i32, z: i32) -> Option<i32> {
        Some(self.0.get_top_y(&heightmap, x, z))
    }
}
