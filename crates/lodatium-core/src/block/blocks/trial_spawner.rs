use lodatium_macros::lodatium_block;

use crate::block::{BlockBehaviour, BrokenArgs};

#[lodatium_block("minecraft:trial_spawner")]
pub struct TrialSpawnerBlock;

impl BlockBehaviour for TrialSpawnerBlock {
    fn broken(&self, args: BrokenArgs<'_>) {
        args.world.remove_block_entity(args.position);
    }
}
