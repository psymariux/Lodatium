use std::sync::Arc;

use lodatium_util::PermissionLvl;
use lodatium_util::permission::{Permission, PermissionDefault, PermissionRegistry};

use crate::command::argument_builder::{ArgumentBuilder, argument, command, literal};
use crate::command::argument_types::core::integer::IntegerArgumentType;
use crate::command::context::command_context::CommandContext;
use crate::command::context::command_source::{
    ResultValueTaker, ReturnValue, ReturnValueCallable, ReturnValueCallback,
};
use crate::command::errors::command_syntax_error::CommandSyntaxError;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{
    CommandExecutor, CommandExecutorResult, RedirectModifier, RedirectModifierResult, Redirection,
};
use crate::data::datapack::{override_next_call_result, set_current_function_return};

const DESCRIPTION: &str = "Controls execution flow in functions and sets return values.";
const PERMISSION: &str = "minecraft:command.return";

struct ReturnValueExecutor;

impl CommandExecutor for ReturnValueExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let value = IntegerArgumentType::get(context, "value")?;
        set_current_function_return(ReturnValue::Success(value));
        Ok(value)
    }
}

struct ReturnFailExecutor;

impl CommandExecutor for ReturnFailExecutor {
    fn execute(&self, _context: &CommandContext) -> CommandExecutorResult {
        set_current_function_return(ReturnValue::Failure);
        override_next_call_result(ReturnValue::Failure);
        Ok(0)
    }
}

struct ReturnRunCallback;

impl ReturnValueCallable for ReturnRunCallback {
    fn call(&self, value: ReturnValue) -> Result<(), CommandSyntaxError> {
        set_current_function_return(value);
        Ok(())
    }
}

#[allow(clippy::unnecessary_wraps)]
fn return_run_modifier(context: &CommandContext) -> RedirectModifierResult {
    // Mark the enclosing function as returned immediately (defaulting to failure if the
    // redirected command produces zero forked executions or fails before reporting a value).
    set_current_function_return(ReturnValue::Failure);
    let callback: ReturnValueCallback = Arc::new(ReturnRunCallback);
    let source = context
        .source
        .as_ref()
        .clone()
        .merge_command_result_taker(&ResultValueTaker(vec![callback]));
    Ok(vec![Arc::new(source)])
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::Two),
    ));

    dispatcher.register(
        command("return", DESCRIPTION)
            .requires(PERMISSION)
            .then(argument("value", IntegerArgumentType::any()).executes(ReturnValueExecutor))
            .then(literal("fail").executes(ReturnFailExecutor))
            .then(literal("run").redirect_with_modifier(
                Redirection::Root,
                RedirectModifier::Custom(Arc::new(return_run_modifier)),
            )),
    );
}
