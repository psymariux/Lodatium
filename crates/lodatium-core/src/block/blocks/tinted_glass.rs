use lodatium_macros::lodatium_block;

use crate::block::BlockBehaviour;

#[lodatium_block("minecraft:tinted_glass")]
pub struct TintedGlassBlock;

impl BlockBehaviour for TintedGlassBlock {}
