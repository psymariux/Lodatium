use lodatium_data::Block;
use lodatium_data::entity::EntityType;
use lodatium_gametest::{GameTestContext, GameTestResult};
use lodatium_util::math::position::BlockPos;
use lodatium_util::math::vector3::Vector3;
use uuid::Uuid;

use crate::entity::r#type::from_type;
use crate::server::server_test_manager::server_world;

pub(super) async fn test_farmland_and_dirt_path_push_entities_up(
    test: GameTestContext,
) -> GameTestResult<()> {
    test.set_dimensions(7, 5, 5).await?;
    test.build_floor(7, 5, &Block::STONE).await?;
    let world = server_world(&test)?;

    let farm = BlockPos::new(1, 1, 2);
    let path = BlockPos::new(5, 1, 2);
    test.set_block_default(&farm, &Block::FARMLAND).await?;
    test.set_block_default(&path, &Block::DIRT_PATH).await?;

    let farm_cow_pos = test.absolute_vec(Vector3::new(1.5, 1.0 + 15.0 / 16.0, 2.5));
    let path_cow_pos = test.absolute_vec(Vector3::new(5.5, 1.0 + 15.0 / 16.0, 2.5));
    let farm_cow = from_type(&EntityType::COW, farm_cow_pos, &world, Uuid::new_v4());
    let path_cow = from_type(&EntityType::COW, path_cow_pos, &world, Uuid::new_v4());
    farm_cow.get_entity().set_has_no_gravity(true);
    path_cow.get_entity().set_has_no_gravity(true);
    world.spawn_entity(farm_cow.clone());
    world.spawn_entity(path_cow.clone());

    let expected_y = f64::from(test.absolute_pos(&farm).0.y) + 1.0;
    test.set_block_default(&farm.up(), &Block::STONE).await?;
    test.set_block_default(&path.up(), &Block::STONE).await?;

    test.succeed_when(move |test| {
        let farm_cow = farm_cow.clone();
        let path_cow = path_cow.clone();
        async move {
            test.assert_block_present(&farm, &Block::DIRT).await?;
            test.assert_block_present(&path, &Block::DIRT).await?;
            test.assert_true(
                farm_cow.get_entity().pos.load().y >= expected_y - 1.0e-6,
                "Cow on farmland was not lifted when turning into dirt",
            )?;
            test.assert_true(
                path_cow.get_entity().pos.load().y >= expected_y - 1.0e-6,
                "Cow on dirt path was not lifted when turning into dirt",
            )?;
            Ok(())
        }
    })
}
