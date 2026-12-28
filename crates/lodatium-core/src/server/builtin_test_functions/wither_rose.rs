use lodatium_data::Block;
use lodatium_data::damage::DamageType;
use lodatium_data::entity::EntityType;
use lodatium_gametest::{GameTestContext, GameTestResult};
use lodatium_nbt::compound::NbtCompound;
use lodatium_util::math::position::BlockPos;
use lodatium_util::math::vector3::Vector3;
use uuid::Uuid;

use crate::entity::item::ItemEntity;
use crate::entity::r#type::from_type;
use crate::server::server_test_manager::server_world;

fn has_dropped_wither_rose(world: &crate::world::World, center: Vector3<f64>) -> bool {
    world.entities.load().iter().any(|entity| {
        if entity.cast_any().downcast_ref::<ItemEntity>().is_none() {
            return false;
        }
        let pos = entity.get_entity().pos.load();
        if pos.sub(&center).length_squared() > 4.0 {
            return false;
        }
        let mut nbt = NbtCompound::new();
        entity.write_nbt(&mut nbt);
        nbt.get_compound("Item")
            .and_then(|stack| stack.get_string("id"))
            == Some("minecraft:wither_rose")
    })
}

pub(super) async fn test_wither_rose_on_kill(test: GameTestContext) -> GameTestResult<()> {
    test.set_dimensions(7, 5, 5).await?;
    test.build_floor(7, 5, &Block::STONE).await?;
    let world = server_world(&test)?;

    let dirt = BlockPos::new(2, 0, 2);
    let dirt_above = dirt.up();
    let stone_above = BlockPos::new(5, 1, 2);
    test.set_block_default(&dirt, &Block::DIRT).await?;
    test.set_air(&dirt_above).await?;
    test.set_air(&stone_above).await?;

    let wither = from_type(
        &EntityType::WITHER,
        test.absolute_vec(Vector3::new(3.5, 3.0, 2.5)),
        &world,
        Uuid::new_v4(),
    );
    wither.get_entity().set_has_no_gravity(true);

    let dirt_cow = from_type(
        &EntityType::COW,
        test.absolute_vec(Vector3::new(2.5, 1.0, 2.5)),
        &world,
        Uuid::new_v4(),
    );
    world.spawn_entity(dirt_cow.clone());
    let dirt_living = dirt_cow
        .get_living_entity()
        .ok_or_else(|| test.fail("cow missing living"))?;
    dirt_living.damage_with_context(
        dirt_cow.as_ref(),
        100.0,
        DamageType::WITHER_SKULL,
        None,
        Some(wither.as_ref()),
        Some(wither.as_ref()),
    );
    test.assert_block_present(&dirt_above, &Block::WITHER_ROSE)
        .await?;

    let stone_cow = from_type(
        &EntityType::COW,
        test.absolute_vec(Vector3::new(5.5, 1.0, 2.5)),
        &world,
        Uuid::new_v4(),
    );
    world.spawn_entity(stone_cow.clone());
    let stone_living = stone_cow
        .get_living_entity()
        .ok_or_else(|| test.fail("cow missing living"))?;
    let stone_center = test.absolute_vec(Vector3::new(5.5, 1.0, 2.5));
    stone_living.damage_with_context(
        stone_cow.as_ref(),
        100.0,
        DamageType::WITHER_SKULL,
        None,
        Some(wither.as_ref()),
        Some(wither.as_ref()),
    );
    test.assert_block_present(&stone_above, &Block::AIR).await?;
    test.assert_true(
        has_dropped_wither_rose(&world, stone_center),
        "Wither kill over stone must drop a wither rose item",
    )?;

    test.succeed();
    Ok(())
}
