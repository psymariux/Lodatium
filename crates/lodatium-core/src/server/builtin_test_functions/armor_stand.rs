use lodatium_data::{Block, item::Item, item_stack::ItemStack};
use lodatium_gametest::{GameTestContext, GameTestResult};
use lodatium_util::{GameMode, Hand, math::position::BlockPos, math::vector3::Vector3};

pub(super) async fn test_armor_stand_dress_and_break(test: GameTestContext) -> GameTestResult<()> {
    test.set_dimensions(5, 5, 5).await?;
    test.build_floor(5, 5, &Block::STONE).await?;

    let player = test
        .spawn_simulated_player(
            "ArmorStandTester",
            Vector3::new(1.5, 1.0, 2.5),
            GameMode::Survival,
        )
        .await?;
    let stand = test
        .spawn_entity("minecraft:armor_stand", Vector3::new(2.5, 1.0, 2.5))
        .await?;
    player.set_held_item(Hand::Right, ItemStack::new(1, &Item::DIAMOND_HELMET))?;

    let dress = (player, stand);
    let destroy = dress.clone();
    test.start_sequence()
        .then_idle(2)
        .then_execute(move |test| {
            let (player, stand) = dress.clone();
            async move {
                player.interact_with(&stand, Hand::Right)?;
                test.assert_true(
                    player.held_item(Hand::Right).is_empty(),
                    "The armor stand did not take the helmet",
                )
            }
        })
        .then_idle(2)
        .then_execute(move |_| {
            let (player, _) = destroy.clone();
            async move {
                player.set_permission_level(lodatium_util::PermissionLvl::Two)?;
                player.run_command("damage @e[type=armor_stand,limit=1,sort=nearest] 1 arrow")
            }
        })
        .then_idle(2)
        .then_execute(move |test| async move {
            let pos = BlockPos::new(2, 1, 2);
            test.assert_entity_not_present("minecraft:armor_stand")
                .await?;
            test.assert_item_entity_present("minecraft:armor_stand", &pos, 2.0)
                .await?;
            test.assert_item_entity_present("minecraft:diamond_helmet", &pos, 2.0)
                .await
        })
        .then_succeed();
    Ok(())
}
