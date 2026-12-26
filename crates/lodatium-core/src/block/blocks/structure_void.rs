use lodatium_macros::lodatium_block;

use crate::block::BlockBehaviour;

#[lodatium_block("minecraft:structure_void")]
pub struct StructureVoidBlock;

impl BlockBehaviour for StructureVoidBlock {}
