use lodatium_data::{BlockId, BlockStateId};
use lodatium_util::random::{RandomGenerator, RandomImpl};

pub struct RandomBlockMatchRuleTest {
    pub block: BlockId,
    pub probability: f32,
}

impl RandomBlockMatchRuleTest {
    pub fn test(&self, state: BlockStateId, random: &mut RandomGenerator) -> bool {
        self.block == state.to_block_id() && random.next_f32() < self.probability
    }
}
