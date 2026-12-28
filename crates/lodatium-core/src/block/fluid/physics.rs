use lodatium_data::tag::Taggable;
use lodatium_data::{Block, tag};

/// Check if a specific block can be replaced by fluid spreading.
#[must_use]
pub fn can_be_replaced(block: &Block) -> bool {
    // Waterloggable blocks and aquatic water blocks can't be replaced by fluid spreading.
    if block.is_waterloggable()
        || block == &Block::KELP
        || block == &Block::KELP_PLANT
        || block == &Block::SEAGRASS
        || block == &Block::TALL_SEAGRASS
        || block == &Block::BUBBLE_COLUMN
    {
        return false;
    }
    block.has_tag(&tag::Block::MINECRAFT_WASHED_AWAY_BY_FLUIDS)
}
