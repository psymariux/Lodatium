use lodatium_data::translation;
use lodatium_util::PermissionLvl;
use lodatium_util::difficulty::Difficulty;
use lodatium_util::math::position::BlockPos;
use lodatium_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use lodatium_util::text::TextComponent;
use uuid::Uuid;

use crate::command::argument_builder::{ArgumentBuilder, argument, command};
use crate::command::argument_types::coordinates::vec3::Vec3ArgumentType;
use crate::command::argument_types::nbt::NbtCompoundArgumentType;
use crate::command::argument_types::resource::{ENTITY_TYPE_ARGUMENT, ResourceArgument};
use crate::command::context::command_context::CommandContext;
use crate::command::errors::error_types::CommandErrorType;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};
use crate::entity::mob::spawn::finalize_spawn;
use crate::entity::r#type::{from_type, load_entity, self_and_passengers};
use crate::world::World;

const DESCRIPTION: &str = "Spawns an entity at position.";
const PERMISSION: &str = "minecraft:command.summon";

const ERROR_FAILED: CommandErrorType<0> = CommandErrorType::new(
    translation::java::COMMANDS_SUMMON_FAILED,
    translation::bedrock::COMMANDS_SUMMON_FAILED,
);
const ERROR_FAILED_PEACEFUL: CommandErrorType<0> = CommandErrorType::new(
    translation::java::COMMANDS_SUMMON_FAILED_PEACEFUL,
    translation::bedrock::COMMANDS_SUMMON_FAILED,
);
const ERROR_DUPLICATE_UUID: CommandErrorType<0> = CommandErrorType::new(
    translation::java::COMMANDS_SUMMON_FAILED_UUID,
    translation::bedrock::COMMANDS_SUMMON_FAILED,
);
const INVALID_POSITION: CommandErrorType<0> = CommandErrorType::new(
    translation::java::COMMANDS_SUMMON_INVALIDPOSITION,
    translation::bedrock::COMMANDS_SUMMON_OUTOFWORLD,
);

struct SummonExecutor {
    has_pos: bool,
    has_nbt: bool,
}

impl CommandExecutor for SummonExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let entity_type = ResourceArgument::get_summonable_entity_type(context, "entity")?;
        let pos = if self.has_pos {
            Vec3ArgumentType::get_coordinates(context, "pos")?.resolve(&context.source)
        } else {
            context.source.position
        };

        let block_pos = BlockPos::floored_v(pos);
        if !World::is_valid(block_pos) {
            return Err(INVALID_POSITION.create_without_context());
        }

        let world = context.source.world();
        let difficulty = world.level_info.load().difficulty;
        if difficulty == Difficulty::Peaceful && !entity_type.category.is_friendly {
            return Err(ERROR_FAILED_PEACEFUL.create_without_context());
        }

        let nbt = if self.has_nbt {
            Some(NbtCompoundArgumentType::get(context, "nbt")?)
        } else {
            None
        };

        let entity = nbt.map_or_else(
            || from_type(entity_type, pos, world, Uuid::new_v4()),
            |nbt| {
                let entity = load_entity(entity_type, pos, nbt, world);
                entity.get_entity().set_pos(pos);
                entity
            },
        );
        let entities = self_and_passengers(&entity);

        if world.entities.load().iter().any(|existing| {
            entities
                .iter()
                .any(|e| e.get_entity().entity_uuid == existing.get_entity().entity_uuid)
        }) {
            return Err(ERROR_DUPLICATE_UUID.create_without_context());
        }

        let name = entity.get_display_name();
        // Vanilla only finalizes the spawn when no NBT argument was given.
        if !self.has_nbt {
            finalize_spawn(
                &entity,
                world,
                crate::entity::mob::spawn::EntitySpawnReason::Command,
                None,
            );
        }
        let Some((root, passengers)) = entities.split_first() else {
            return Err(ERROR_FAILED.create_without_context());
        };
        if !world.spawn_entity(root.clone()) {
            return Err(ERROR_FAILED.create_without_context());
        }
        let mut spawned_ids = vec![root.get_entity().entity_id];
        for passenger in passengers {
            let passenger_entity = passenger.get_entity();
            let vehicle = passenger_entity.get_vehicle();
            if let Some(ref v) = vehicle
                && !spawned_ids.contains(&v.get_entity().entity_id)
            {
                v.get_entity()
                    .remove_passenger_sync(passenger_entity.entity_id);
                continue;
            }
            if world.spawn_entity(passenger.clone()) {
                spawned_ids.push(passenger_entity.entity_id);
            } else if let Some(v) = vehicle {
                v.get_entity()
                    .remove_passenger_sync(passenger_entity.entity_id);
            }
        }

        context.source.send_feedback(
            TextComponent::translate_cross(
                translation::java::COMMANDS_SUMMON_SUCCESS,
                translation::bedrock::COMMANDS_SUMMON_SUCCESS,
                [name],
            ),
            true,
        );

        Ok(1)
    }
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Two),
    ));

    dispatcher.register(
        command("summon", DESCRIPTION).requires(PERMISSION).then(
            argument("entity", ENTITY_TYPE_ARGUMENT.clone())
                .executes(SummonExecutor {
                    has_pos: false,
                    has_nbt: false,
                })
                .then(
                    argument("pos", Vec3ArgumentType::Default)
                        .executes(SummonExecutor {
                            has_pos: true,
                            has_nbt: false,
                        })
                        .then(
                            argument("nbt", NbtCompoundArgumentType).executes(SummonExecutor {
                                has_pos: true,
                                has_nbt: true,
                            }),
                        ),
                ),
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::commands::fetchprofile;
    use crate::command::context::command_source::CommandSource;
    use std::sync::Arc;

    #[test]
    fn parse_summon_cat() {
        let mut dispatcher = CommandDispatcher::new();
        let registry = PermissionRegistry::default();

        // Register fetchprofile first to ensure its "entity" argument doesn't collide
        fetchprofile::register(&mut dispatcher, &registry);
        register(&mut dispatcher, &registry);

        let source = Arc::new(CommandSource::dummy());
        let result = dispatcher.parse_input("summon cat", &source);
        assert!(result.errors.is_empty());
        let context = result.context.build("summon cat");
        let entity_type = ResourceArgument::get_summonable_entity_type(&context, "entity")
            .expect("Should resolve summonable cat entity type");
        assert_eq!(entity_type.resource_name, "cat");
    }

    #[test]
    fn parse_summon_cat_with_pos_and_nbt() {
        let mut dispatcher = CommandDispatcher::new();
        let registry = PermissionRegistry::default();

        fetchprofile::register(&mut dispatcher, &registry);
        register(&mut dispatcher, &registry);

        let source = Arc::new(CommandSource::dummy());
        let result = dispatcher.parse_input("summon cat ~ ~ ~ {NoAI:1b}", &source);
        assert!(result.errors.is_empty());
        let context = result.context.build("summon cat ~ ~ ~ {NoAI:1b}");
        let entity_type = ResourceArgument::get_summonable_entity_type(&context, "entity")
            .expect("Should resolve summonable cat entity type");
        assert_eq!(entity_type.resource_name, "cat");
        let nbt =
            NbtCompoundArgumentType::get(&context, "nbt").expect("Should resolve NBT argument");
        assert_eq!(nbt.get_byte("NoAI"), Some(1));
    }

    struct CancelEntityType(String);

    impl
        crate::plugin::EventRwHandler<
            crate::plugin::api::events::entity::entity_spawn::EntitySpawnEvent,
        > for CancelEntityType
    {
        fn handle<'a>(
            &'a self,
            _server: &'a Arc<crate::server::Server>,
            event: &'a mut crate::plugin::api::events::entity::entity_spawn::EntitySpawnEvent,
        ) -> crate::plugin::BoxFuture<'a, ()> {
            let blocked = event.entity_type == self.0;
            Box::pin(async move {
                if blocked {
                    event.cancelled = true;
                }
            })
        }
    }

    fn run_summon(
        server: &Arc<crate::server::Server>,
        world: &Arc<World>,
        input: &str,
    ) -> CommandExecutorResult {
        use crate::command::CommandSender;
        use lodatium_util::math::{vector2::Vector2, vector3::Vector3};

        let mut dispatcher = CommandDispatcher::new();
        let registry = PermissionRegistry::default();
        register(&mut dispatcher, &registry);
        let source = Arc::new(CommandSource::new(
            CommandSender::Console,
            world.clone(),
            None,
            Vector3::new(0.0, 64.0, 0.0),
            Vector2::new(0.0, 0.0),
            "test".to_string(),
            TextComponent::text("test"),
            server.clone(),
        ));
        let parsed = dispatcher.parse_input(input, &source);
        assert!(
            parsed.errors.is_empty(),
            "parse errors: {:?}",
            parsed.errors
        );
        let context = parsed.context.build(input);
        SummonExecutor {
            has_pos: true,
            has_nbt: true,
        }
        .execute(&context)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn summon_fails_when_plugin_cancels_vehicle_and_detaches_cancelled_passenger()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::entity::ai::test_support;
        use crate::plugin::api::events::EventPriority;
        use lodatium_data::{dimension::Dimension, entity::EntityType};

        let pig_type = EntityType::PIG.id.to_string();
        let zombie_type = EntityType::ZOMBIE.id.to_string();

        // Cancelling the vehicle returns Err and spawns neither vehicle nor passenger.
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        server.plugin_manager.register_blocking(
            Arc::new(CancelEntityType(pig_type.clone())),
            EventPriority::Normal,
            None,
        );
        let result = run_summon(
            &server,
            &world,
            r#"summon pig 0 64 0 {Passengers:[{id:"minecraft:zombie"}]}"#,
        );
        assert!(result.is_err());
        assert!(world.entities.load().is_empty());
        server.shutdown().await;

        // Cancelling only the passenger still spawns the vehicle with no riders attached.
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        server.plugin_manager.register_blocking(
            Arc::new(CancelEntityType(zombie_type)),
            EventPriority::Normal,
            None,
        );
        let result = run_summon(
            &server,
            &world,
            r#"summon pig 0 64 0 {Passengers:[{id:"minecraft:zombie"}]}"#,
        );
        assert_eq!(result.ok(), Some(1));
        let entities = world.entities.load();
        assert_eq!(entities.len(), 1);
        assert_eq!(entities[0].get_entity().entity_type.id, EntityType::PIG.id);
        assert!(!entities[0].get_entity().has_passengers());
        server.shutdown().await;

        // Without cancellation, both vehicle and passenger spawn.
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let result = run_summon(
            &server,
            &world,
            r#"summon pig 0 64 0 {Passengers:[{id:"minecraft:zombie"}]}"#,
        );
        assert_eq!(result.ok(), Some(1));
        let entities = world.entities.load();
        assert_eq!(entities.len(), 2);
        server.shutdown().await;
        Ok(())
    }
}
