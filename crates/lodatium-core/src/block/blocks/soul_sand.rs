use lodatium_macros::lodatium_block;

use crate::block::{BlockBehaviour, PathComputationType};

#[lodatium_block("minecraft:soul_sand")]
pub struct SoulSandBlock;

impl BlockBehaviour for SoulSandBlock {
    fn is_pathfindable(
        &self,
        _state: &lodatium_data::BlockState,
        _computation_type: PathComputationType,
    ) -> bool {
        false
    }
}
