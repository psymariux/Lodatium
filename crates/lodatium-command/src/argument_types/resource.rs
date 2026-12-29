use crate::argument_types::FromStringReader;
use crate::argument_types::argument_type::{ArgumentType, JavaClientArgumentType};
use crate::context::command_context::CommandContext;
use crate::errors::command_syntax_error::CommandSyntaxError;
use crate::errors::error_types::{CommandErrorType, DISPATCHER_PARSE_EXCEPTION};
use crate::node::attached::AttachedNode;
use crate::string_reader::StringReader;
use crate::suggestion::suggestions::{Suggestions, SuggestionsBuilder};
use lodatium_data::entity::EntityType;
use lodatium_data::translation;
use lodatium_protocol::java::client::play::SuggestionProviders;
use lodatium_util::identifier::Identifier;
use lodatium_util::text::TextComponent;
use std::any::Any;
use std::iter::Iterator;

pub static ENTITY_TYPE_REGISTRY: &Identifier = &Identifier::vanilla_static("entity_type");
pub static ENCHANTMENT_REGISTRY: &Identifier = &Identifier::vanilla_static("enchantment");
pub static MOB_EFFECT_REGISTRY: &Identifier = &Identifier::vanilla_static("mob_effect");
pub static DAMAGE_TYPE_REGISTRY: &Identifier = &Identifier::vanilla_static("damage_type");

static DAMAGE_TYPES: [lodatium_data::damage::DamageType; 51] = [
    lodatium_data::damage::DamageType::ARROW,
    lodatium_data::damage::DamageType::BAD_RESPAWN_POINT,
    lodatium_data::damage::DamageType::CACTUS,
    lodatium_data::damage::DamageType::CAMPFIRE,
    lodatium_data::damage::DamageType::CRAMMING,
    lodatium_data::damage::DamageType::DRAGON_BREATH,
    lodatium_data::damage::DamageType::DROWN,
    lodatium_data::damage::DamageType::DRY_OUT,
    lodatium_data::damage::DamageType::ENDER_PEARL,
    lodatium_data::damage::DamageType::EXPLOSION,
    lodatium_data::damage::DamageType::FALL,
    lodatium_data::damage::DamageType::FALLING_ANVIL,
    lodatium_data::damage::DamageType::FALLING_BLOCK,
    lodatium_data::damage::DamageType::FALLING_STALACTITE,
    lodatium_data::damage::DamageType::FIREBALL,
    lodatium_data::damage::DamageType::FIREWORKS,
    lodatium_data::damage::DamageType::FLY_INTO_WALL,
    lodatium_data::damage::DamageType::FREEZE,
    lodatium_data::damage::DamageType::GENERIC,
    lodatium_data::damage::DamageType::GENERIC_KILL,
    lodatium_data::damage::DamageType::HOT_FLOOR,
    lodatium_data::damage::DamageType::IN_FIRE,
    lodatium_data::damage::DamageType::IN_WALL,
    lodatium_data::damage::DamageType::INDIRECT_MAGIC,
    lodatium_data::damage::DamageType::LAVA,
    lodatium_data::damage::DamageType::LIGHTNING_BOLT,
    lodatium_data::damage::DamageType::MACE_SMASH,
    lodatium_data::damage::DamageType::MAGIC,
    lodatium_data::damage::DamageType::MOB_ATTACK,
    lodatium_data::damage::DamageType::MOB_ATTACK_NO_AGGRO,
    lodatium_data::damage::DamageType::MOB_PROJECTILE,
    lodatium_data::damage::DamageType::ON_FIRE,
    lodatium_data::damage::DamageType::OUT_OF_WORLD,
    lodatium_data::damage::DamageType::OUTSIDE_BORDER,
    lodatium_data::damage::DamageType::PLAYER_ATTACK,
    lodatium_data::damage::DamageType::PLAYER_EXPLOSION,
    lodatium_data::damage::DamageType::SONIC_BOOM,
    lodatium_data::damage::DamageType::SPEAR,
    lodatium_data::damage::DamageType::SPIT,
    lodatium_data::damage::DamageType::STALAGMITE,
    lodatium_data::damage::DamageType::STARVE,
    lodatium_data::damage::DamageType::STING,
    lodatium_data::damage::DamageType::SULFUR_CUBE_HOT,
    lodatium_data::damage::DamageType::SWEET_BERRY_BUSH,
    lodatium_data::damage::DamageType::THORNS,
    lodatium_data::damage::DamageType::THROWN,
    lodatium_data::damage::DamageType::TRIDENT,
    lodatium_data::damage::DamageType::UNATTRIBUTED_FIREBALL,
    lodatium_data::damage::DamageType::WIND_CHARGE,
    lodatium_data::damage::DamageType::WITHER,
    lodatium_data::damage::DamageType::WITHER_SKULL,
];

static ERROR_UNKNOWN_RESOURCE: CommandErrorType<2> = CommandErrorType::new(
    translation::java::ARGUMENT_RESOURCE_NOT_FOUND,
    translation::java::ARGUMENT_RESOURCE_NOT_FOUND,
);

static ERROR_INVALID_RESOURCE_TYPE: CommandErrorType<3> = CommandErrorType::new(
    translation::java::ARGUMENT_RESOURCE_INVALID_TYPE,
    translation::java::ARGUMENT_RESOURCE_INVALID_TYPE,
);

static ERROR_NOT_SUMMONABLE_ENTITY: CommandErrorType<1> = CommandErrorType::new(
    translation::java::ENTITY_NOT_SUMMONABLE,
    translation::java::ENTITY_NOT_SUMMONABLE,
);

pub static ENTITY_TYPE_ARGUMENT: ResourceArgument =
    ResourceArgument(ENTITY_TYPE_REGISTRY, &|id: Identifier| {
        EntityType::from_name(id.path()).map(|value| value as &'static (dyn Any + Send + Sync))
    });

pub static ENCHANTMENT_ARGUMENT: ResourceArgument =
    ResourceArgument(ENCHANTMENT_REGISTRY, &|id: Identifier| {
        lodatium_data::Enchantment::from_name(&id.to_string())
            .or_else(|| {
                (id.namespace() == "minecraft")
                    .then(|| lodatium_data::Enchantment::from_name(id.path()))
                    .flatten()
            })
            .map(|value| value as &'static (dyn Any + Send + Sync))
    });

pub static MOB_EFFECT_ARGUMENT: ResourceArgument =
    ResourceArgument(MOB_EFFECT_REGISTRY, &|id: Identifier| {
        lodatium_data::effect::StatusEffect::from_name(id.path())
            .or_else(|| lodatium_data::effect::StatusEffect::from_minecraft_name(&id.to_string()))
            .map(|value| value as &'static (dyn Any + Send + Sync))
    });

pub type DynamicDamageTypeResolver =
    Box<dyn Fn(&str) -> Option<&'static lodatium_data::damage::DamageType> + Send + Sync>;

pub static DYNAMIC_DAMAGE_TYPE_RESOLVER: std::sync::RwLock<Option<DynamicDamageTypeResolver>> =
    std::sync::RwLock::new(None);
pub static DYNAMIC_DAMAGE_TYPE_NAMES: std::sync::RwLock<Vec<String>> =
    std::sync::RwLock::new(Vec::new());

pub fn register_dynamic_damage_types(resolver: DynamicDamageTypeResolver, names: Vec<String>) {
    if let Ok(mut guard) = DYNAMIC_DAMAGE_TYPE_RESOLVER.write() {
        *guard = Some(resolver);
    }
    if let Ok(mut guard) = DYNAMIC_DAMAGE_TYPE_NAMES.write() {
        *guard = names;
    }
}

pub static DAMAGE_TYPE_ARGUMENT: ResourceArgument =
    ResourceArgument(DAMAGE_TYPE_REGISTRY, &|id: Identifier| {
        if let Ok(guard) = DYNAMIC_DAMAGE_TYPE_RESOLVER.read()
            && let Some(resolver) = guard.as_ref()
        {
            let id_str = id.to_string();
            let path_str = id.path();
            if let Some(dt) = resolver(&id_str).or_else(|| resolver(path_str)) {
                return Some(dt as &'static (dyn Any + Send + Sync));
            }
        }

        let dt = lodatium_data::damage::DamageType::from_name(id.path())
            .or_else(|| lodatium_data::damage::DamageType::from_name(&id.to_string()))?;
        let idx = dt.id as usize;
        DAMAGE_TYPES
            .get(idx)
            .map(|val| val as &'static (dyn Any + Send + Sync))
    });

#[derive(Clone)]
pub struct ResourceArgument(
    pub &'static Identifier,
    pub &'static (dyn Fn(Identifier) -> Option<&'static (dyn Any + Send + Sync)> + Send + Sync),
);

impl<S: crate::source::CommandSource> ArgumentType<S> for ResourceArgument {
    type Item = &'static (dyn Any + Send + Sync);

    fn parse(&self, reader: &mut StringReader) -> Result<Self::Item, CommandSyntaxError> {
        let identifier = Identifier::from_reader(reader)?;
        self.1(identifier.clone()).ok_or_else(|| {
            ERROR_UNKNOWN_RESOURCE.create(
                reader,
                TextComponent::text(identifier.path().to_string()),
                TextComponent::text(self.0.to_string()),
            )
        })
    }

    fn list_suggestions(
        &self,
        _context: &CommandContext<S>,
        suggestions_builder: SuggestionsBuilder,
    ) -> Suggestions {
        if self.0 == ENTITY_TYPE_REGISTRY {
            let entity_types = EntityType::ALL
                .iter()
                .filter(|entity_type| entity_type.summonable)
                .map(|entity_type| format!("minecraft:{}", entity_type.resource_name));
            suggestions_builder
                .filter_and_suggest_iter(entity_types)
                .build()
        } else if self.0 == ENCHANTMENT_REGISTRY {
            let enchantments = lodatium_data::Enchantment::ALL
                .iter()
                .map(|e| format!("minecraft:{}", e.name));
            suggestions_builder
                .filter_and_suggest_iter(enchantments)
                .build()
        } else if self.0 == MOB_EFFECT_REGISTRY {
            let effects = lodatium_data::effect::StatusEffect::ALL
                .iter()
                .map(|e| e.minecraft_name.to_string());
            suggestions_builder.filter_and_suggest_iter(effects).build()
        } else if self.0 == DAMAGE_TYPE_REGISTRY {
            let types = DAMAGE_TYPES
                .iter()
                .map(|dt| format!("minecraft:{}", dt.message_id));
            let extra = DYNAMIC_DAMAGE_TYPE_NAMES
                .read()
                .map(|g| g.clone())
                .unwrap_or_default();
            suggestions_builder
                .filter_and_suggest_iter(types.chain(extra))
                .build()
        } else {
            Suggestions::empty()
        }
    }

    fn client_side_parser(&'_ self) -> JavaClientArgumentType {
        JavaClientArgumentType::Resource {
            identifier: self.0.clone(),
        }
    }

    fn override_suggestion_providers(&self) -> Option<SuggestionProviders> {
        (self.0 == ENTITY_TYPE_REGISTRY).then_some(SuggestionProviders::SummonableEntities)
    }
}

impl ResourceArgument {
    pub fn get_resource<T: 'static, S: crate::source::CommandSource>(
        context: &CommandContext<S>,
        name: &str,
        registry_key: &Identifier,
    ) -> Result<&'static T, CommandSyntaxError> {
        let missing_argument = DISPATCHER_PARSE_EXCEPTION.create_without_context(
            TextComponent::text(format!("Could not find argument with name '{name}'")),
        );
        let node = context
            .nodes
            .iter()
            .rev()
            .find_map(|parsed| {
                if let AttachedNode::Argument(cur) = &context.tree[parsed.node]
                    && cur.meta.name == name
                {
                    Some(cur)
                } else {
                    None
                }
            })
            .or_else(|| {
                context.tree.iter().find_map(|node| {
                    if let AttachedNode::Argument(cur) = node
                        && cur.meta.name == name
                    {
                        Some(cur)
                    } else {
                        None
                    }
                })
            })
            .ok_or(missing_argument.clone())?;
        let invalid_argument =
            DISPATCHER_PARSE_EXCEPTION.create_without_context(TextComponent::text(format!(
                "argument with name '{name}' isn't a ResourceArgument"
            )));
        let result_argument = node
            .meta
            .argument_type
            .as_any()
            .downcast_ref::<Self>()
            .ok_or(invalid_argument)?;
        let registry_name = result_argument.0;
        let identifier = context
            .arguments
            .get(name)
            .ok_or(missing_argument)?
            .range
            .substring_slice(context.input.as_str())
            .to_string();
        let err = ERROR_INVALID_RESOURCE_TYPE.create_without_context(
            TextComponent::text(identifier),
            TextComponent::text(registry_name.to_string()),
            TextComponent::text(registry_key.to_string()),
        );
        if registry_name == registry_key {
            context
                .get_argument::<&'static (dyn Any + Send + Sync)>(name)?
                .downcast_ref::<T>()
                .ok_or(err)
        } else {
            Err(err)
        }
    }

    pub fn get_entity_type<S: crate::source::CommandSource>(
        context: &CommandContext<S>,
        name: &str,
    ) -> Result<&'static EntityType, CommandSyntaxError> {
        Self::get_resource(context, name, ENTITY_TYPE_REGISTRY)
    }

    pub fn get_enchantment<S: crate::source::CommandSource>(
        context: &CommandContext<S>,
        name: &str,
    ) -> Result<&'static lodatium_data::Enchantment, CommandSyntaxError> {
        Self::get_resource(context, name, ENCHANTMENT_REGISTRY)
    }

    pub fn get_mob_effect<S: crate::source::CommandSource>(
        context: &CommandContext<S>,
        name: &str,
    ) -> Result<&'static lodatium_data::effect::StatusEffect, CommandSyntaxError> {
        Self::get_resource(context, name, MOB_EFFECT_REGISTRY)
    }

    pub fn get_damage_type<S: crate::source::CommandSource>(
        context: &CommandContext<S>,
        name: &str,
    ) -> Result<&'static lodatium_data::damage::DamageType, CommandSyntaxError> {
        Self::get_resource(context, name, DAMAGE_TYPE_REGISTRY)
    }

    pub fn get_summonable_entity_type<S: crate::source::CommandSource>(
        context: &CommandContext<S>,
        name: &str,
    ) -> Result<&'static EntityType, CommandSyntaxError> {
        let val: &'static EntityType = Self::get_resource(context, name, ENTITY_TYPE_REGISTRY)?;
        if val.summonable {
            Ok(val)
        } else {
            Err(ERROR_NOT_SUMMONABLE_ENTITY
                .create_without_context(TextComponent::text(val.resource_name)))
        }
    }
}
