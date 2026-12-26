use lodatium_macros::Event;
use lodatium_util::text::TextComponent;

/// An event that occurs when a command line matches no registered command.
#[derive(Event, Clone)]
pub struct UnknownCommandEvent {
    pub sender_name: String,
    pub command_line: String,
    /// The reply to the sender, none to send nothing.
    pub message: Option<TextComponent>,
}

impl UnknownCommandEvent {
    #[must_use]
    pub const fn new(
        sender_name: String,
        command_line: String,
        message: Option<TextComponent>,
    ) -> Self {
        Self {
            sender_name,
            command_line,
            message,
        }
    }
}
