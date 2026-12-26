use lodatium_macros::lodatium_block;

use crate::block::{BlockBehaviour, PathComputationType};

#[lodatium_block("minecraft:mud")]
pub struct MudBlock;

impl BlockBehaviour for MudBlock {
    fn is_pathfindable(
        &self,
        _state: &lodatium_data::BlockState,
        _computation_type: PathComputationType,
    ) -> bool {
        false
    }
}
