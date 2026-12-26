use crate::command::context::command_context::CommandContext;
use crate::command::context::command_source::CommandSource;

pub use lodatium_command::node::*;

pub mod attached {
    pub use lodatium_command::node::attached::*;
    pub type AttachedNode =
        lodatium_command::node::attached::AttachedNode<crate::command::CommandSource>;
    pub type RootAttachedNode =
        lodatium_command::node::attached::RootAttachedNode<crate::command::CommandSource>;
    pub type LiteralAttachedNode =
        lodatium_command::node::attached::LiteralAttachedNode<crate::command::CommandSource>;
    pub type CommandAttachedNode =
        lodatium_command::node::attached::CommandAttachedNode<crate::command::CommandSource>;
    pub type ArgumentAttachedNode =
        lodatium_command::node::attached::ArgumentAttachedNode<crate::command::CommandSource>;
}

pub mod detached {
    pub use lodatium_command::node::detached::*;
    pub type DetachedNode =
        lodatium_command::node::detached::DetachedNode<crate::command::CommandSource>;
    pub type LiteralDetachedNode =
        lodatium_command::node::detached::LiteralDetachedNode<crate::command::CommandSource>;
    pub type CommandDetachedNode =
        lodatium_command::node::detached::CommandDetachedNode<crate::command::CommandSource>;
    pub type ArgumentDetachedNode =
        lodatium_command::node::detached::ArgumentDetachedNode<crate::command::CommandSource>;
}

pub mod tree {
    pub use lodatium_command::node::tree::*;
    pub type Tree = lodatium_command::node::tree::Tree<crate::command::CommandSource>;
}

pub mod dispatcher {
    pub use lodatium_command::dispatcher::*;
    pub type CommandDispatcher =
        lodatium_command::dispatcher::CommandDispatcher<crate::command::CommandSource>;
}

pub type Command = lodatium_command::node::Command<CommandSource>;
pub type Requirement = lodatium_command::node::Requirement<CommandSource>;
pub type Requirements = lodatium_command::node::Requirements<CommandSource>;
pub type RedirectModifier = lodatium_command::node::RedirectModifier<CommandSource>;
pub type RedirectModifierResult = lodatium_command::node::RedirectModifierResult<CommandSource>;
pub type RedirectModifierExecutor = lodatium_command::node::RedirectModifierExecutor<CommandSource>;

/// A struct implementing this trait is able to run with a given context.
pub trait CommandExecutor: Sync + Send {
    /// Executes this executor for a command.
    fn execute(&self, context: &CommandContext) -> lodatium_command::node::CommandExecutorResult;
}

pub struct CommandExecutorAdapter<T>(pub T);

impl<T: CommandExecutor> lodatium_command::node::CommandExecutor<CommandSource>
    for CommandExecutorAdapter<T>
{
    fn execute(
        &self,
        context: &lodatium_command::context::command_context::CommandContext<'_, CommandSource>,
    ) -> lodatium_command::node::CommandExecutorResult {
        self.0.execute(context)
    }
}

pub struct ArcCommandExecutorAdapter(pub std::sync::Arc<dyn CommandExecutor>);

impl lodatium_command::node::CommandExecutor<CommandSource> for ArcCommandExecutorAdapter {
    fn execute(
        &self,
        context: &lodatium_command::context::command_context::CommandContext<'_, CommandSource>,
    ) -> lodatium_command::node::CommandExecutorResult {
        self.0.execute(context)
    }
}
