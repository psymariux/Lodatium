use lodatium_data::{item::Item, translation};
use lodatium_nbt::{compound::NbtCompound, tag::NbtTag};
use lodatium_util::identifier::Identifier;
use lodatium_util::text::TextComponent;

use crate::ser::{NetworkWriteExt, WritingError};
use lodatium_util::version::JavaMinecraftVersion;

pub struct DialogNBT<'a>(pub DialogNBTSource<'a>);

impl<'a> DialogNBT<'a> {
    #[must_use]
    pub const fn from_dialog(dialog: &'a Dialog) -> Self {
        Self(DialogNBTSource::Struct(dialog))
    }

    #[must_use]
    pub const fn from_nbt(compound: &'a lodatium_nbt::compound::NbtCompound) -> Self {
        Self(DialogNBTSource::Nbt(compound))
    }

    pub fn write_packet_data(
        &self,
        mut write: impl std::io::Write,
        version: &JavaMinecraftVersion,
    ) -> Result<(), crate::ser::WritingError> {
        let tag = NbtTag::Compound(match &self.0 {
            DialogNBTSource::Struct(dialog) => dialog.to_nbt(*version)?,
            DialogNBTSource::Nbt(nbt) => (*nbt).clone(),
        });
        write.write_nbt_with_version(Some(&tag), version)
    }
}

pub enum DialogNBTSource<'a> {
    Struct(&'a Dialog),
    Nbt(&'a lodatium_nbt::compound::NbtCompound),
}

#[derive(Clone, Debug)]
pub struct Dialog {
    pub r#type: String,
    pub title: TextComponent,
    pub body: Vec<DialogBody>,
    pub inputs: Vec<DialogInput>,
    pub buttons: Vec<ActionButton>,
    pub links: Vec<DialogLink>,
    pub exit_action: Option<DialogAction>,
    pub after_action: Option<String>,
    pub can_close_with_escape: bool,
    pub external_title: Option<TextComponent>,
}

#[derive(Clone, Debug)]
pub enum DialogBody {
    PlainMessage { contents: TextComponent },
    Item { item: i32 }, // Item id. TODO: count and components
}

#[derive(Clone, Debug)]
pub enum DialogInput {
    Boolean {
        label: TextComponent,
        default_value: bool,
    },
    Text {
        label: TextComponent,
        placeholder: TextComponent,
        default_value: String,
    },
    NumberRange {
        label: TextComponent,
        min: f32,
        max: f32,
        initial: f32,
        step: f32,
        label_format: Option<String>,
    },
    SingleOption {
        label: TextComponent,
        options: Vec<TextComponent>,
        initial_index: u32,
    },
}

#[derive(Clone, Debug)]
pub struct ActionButton {
    pub text: TextComponent,
    pub tooltip: Option<TextComponent>,
    pub width: Option<u32>,
    pub action: DialogAction,
}

#[derive(Clone, Debug)]
pub enum DialogAction {
    OpenUrl {
        url: String,
    },
    Custom {
        id: String,
        payload: Option<Vec<u8>>,
    },
}

#[derive(Clone, Debug)]
pub struct DialogLink {
    pub label: crate::Label,
    pub url: String,
}

fn invalid(reason: &str) -> WritingError {
    WritingError::Message(format!("Invalid dialog: {reason}"))
}

impl Dialog {
    /// Builds the compound vanilla's `Dialog.DIRECT_CODEC` reads.
    fn to_nbt(&self, version: JavaMinecraftVersion) -> Result<NbtCompound, WritingError> {
        let mut nbt = NbtCompound::new();
        nbt.put_string("type", self.r#type.clone());
        nbt.put("title", self.title.to_nbt_tag_for_version(&version));
        if let Some(external_title) = &self.external_title {
            nbt.put(
                "external_title",
                external_title.to_nbt_tag_for_version(&version),
            );
        }
        nbt.put_bool("can_close_with_escape", self.can_close_with_escape);
        // The plugin API's `peek` and `pop` have no vanilla value, so they keep the default `close`.
        if let Some(after @ ("none" | "wait_for_response")) = self.after_action.as_deref() {
            nbt.put_string("after_action", after.to_string());
            // Vanilla rejects a pausing dialog that never unpauses.
            if after == "none" {
                nbt.put_bool("pause", false);
            }
        }
        if !self.body.is_empty() {
            let body = self.body.iter().map(|body| body.to_nbt(version));
            nbt.put_list("body", body.collect::<Result<_, _>>()?);
        }
        if !self.inputs.is_empty() {
            let inputs = self.inputs.iter().enumerate();
            let inputs = inputs.map(|(index, input)| input.to_nbt(index, version));
            nbt.put_list("inputs", inputs.collect::<Result<_, _>>()?);
        }

        let buttons = self.buttons.iter();
        let buttons = buttons.map(|button| self.button_nbt(button, version));
        let mut buttons = buttons.collect::<Result<Vec<_>, _>>()?.into_iter();
        match self.r#type.as_str() {
            "minecraft:notice" => {
                if let Some(action) = buttons.next() {
                    nbt.put("action", action);
                }
            }
            "minecraft:confirmation" => {
                let (Some(yes), Some(no)) = (buttons.next(), buttons.next()) else {
                    return Err(invalid("a confirmation needs two buttons"));
                };
                nbt.put("yes", yes);
                nbt.put("no", no);
            }
            "minecraft:multi_action" => {
                if self.buttons.is_empty() {
                    return Err(invalid("a multi action needs a button"));
                }
                nbt.put_list("actions", buttons.collect());
            }
            // The struct has no dialogs to list here.
            "minecraft:dialog_list" => nbt.put_list("dialogs", Vec::new()),
            // The client shows the links of the server links packet, not `self.links`.
            "minecraft:server_links" => {}
            _ => return Err(invalid("unknown type")),
        }
        if let Some(action) = &self.exit_action {
            // Label and width of vanilla's own exit buttons.
            let button = ActionButton {
                text: lodatium_macros::translate_cross!(
                    translation::java::GUI_BACK,
                    translation::bedrock::GUI_BACK
                ),
                tooltip: None,
                width: Some(200),
                action: action.clone(),
            };
            nbt.put("exit_action", self.button_nbt(&button, version)?);
        }
        Ok(nbt)
    }

    fn button_nbt(
        &self,
        button: &ActionButton,
        version: JavaMinecraftVersion,
    ) -> Result<NbtTag, WritingError> {
        let mut action = NbtCompound::new();
        match &button.action {
            DialogAction::OpenUrl { url } => {
                let is_web = url.split_once("://").is_some_and(|(scheme, _)| {
                    scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
                });
                if !is_web || url.contains(char::is_whitespace) {
                    return Err(invalid("a button URL must be http or https"));
                }
                action.put_string("type", "minecraft:open_url".to_string());
                action.put_string("url", url.clone());
            }
            DialogAction::Custom { id, payload } => {
                if Identifier::parse(id).is_err() {
                    return Err(invalid("a button id is not an identifier"));
                }
                action.put_string("id", id.clone());
                let payload = payload.as_ref().map(|payload| {
                    NbtTag::ByteArray(payload.iter().map(|byte| byte.cast_signed()).collect())
                });
                // Only a dynamic action sends the input values back.
                if self.inputs.is_empty() {
                    action.put_string("type", "minecraft:custom".to_string());
                    if let Some(payload) = payload {
                        action.put("payload", payload);
                    }
                } else {
                    action.put_string("type", "minecraft:dynamic/custom".to_string());
                    if let Some(payload) = payload {
                        let mut additions = NbtCompound::new();
                        additions.put("payload", payload);
                        action.put_compound("additions", additions);
                    }
                }
            }
        }

        let mut nbt = NbtCompound::new();
        nbt.put("label", button.text.to_nbt_tag_for_version(&version));
        if let Some(tooltip) = &button.tooltip {
            nbt.put("tooltip", tooltip.to_nbt_tag_for_version(&version));
        }
        if let Some(width) = button.width {
            nbt.put_int("width", width.clamp(1, 1024).cast_signed());
        }
        nbt.put_compound("action", action);
        Ok(NbtTag::Compound(nbt))
    }
}

impl DialogBody {
    fn to_nbt(&self, version: JavaMinecraftVersion) -> Result<NbtTag, WritingError> {
        let mut nbt = NbtCompound::new();
        match self {
            Self::PlainMessage { contents } => {
                nbt.put_string("type", "minecraft:plain_message".to_string());
                nbt.put("contents", contents.to_nbt_tag_for_version(&version));
            }
            Self::Item { item } => {
                let item = u16::try_from(*item)
                    .ok()
                    .and_then(Item::from_id)
                    .filter(|item| item.id != Item::AIR.id)
                    .ok_or_else(|| invalid("an item body needs an item"))?;
                let mut stack = NbtCompound::new();
                stack.put_string("id", format!("minecraft:{}", item.registry_key));
                nbt.put_string("type", "minecraft:item".to_string());
                nbt.put_compound("item", stack);
            }
        }
        Ok(NbtTag::Compound(nbt))
    }
}

impl DialogInput {
    /// The API's inputs are unnamed, so the key is `input_<index>`.
    fn to_nbt(&self, index: usize, version: JavaMinecraftVersion) -> Result<NbtTag, WritingError> {
        let mut nbt = NbtCompound::new();
        nbt.put_string("key", format!("input_{index}"));
        let label = match self {
            Self::Boolean {
                label,
                default_value,
            } => {
                nbt.put_string("type", "minecraft:boolean".to_string());
                nbt.put_bool("initial", *default_value);
                label
            }
            // Vanilla has no placeholder.
            Self::Text {
                label,
                placeholder: _,
                default_value,
            } => {
                nbt.put_string("type", "minecraft:text".to_string());
                nbt.put_string("initial", default_value.clone());
                // Java counts UTF-16 units and refuses an initial text over `max_length`.
                let length = default_value.encode_utf16().count();
                if length > 32 {
                    let length = i32::try_from(length).map_err(|_| invalid("text too long"))?;
                    nbt.put_int("max_length", length);
                }
                label
            }
            Self::NumberRange {
                label,
                min,
                max,
                initial,
                step,
                label_format,
            } => {
                nbt.put_string("type", "minecraft:number_range".to_string());
                nbt.put_float("start", *min);
                nbt.put_float("end", *max);
                if (min.min(*max)..=max.max(*min)).contains(initial) {
                    nbt.put_float("initial", *initial);
                }
                if *step > 0.0 {
                    nbt.put_float("step", *step);
                }
                if let Some(label_format) = label_format {
                    nbt.put_string("label_format", label_format.clone());
                }
                label
            }
            Self::SingleOption {
                label,
                options,
                initial_index,
            } => {
                if options.is_empty() {
                    return Err(invalid("a single option input needs an option"));
                }
                nbt.put_string("type", "minecraft:single_option".to_string());
                let options = (0u32..).zip(options).map(|(id, display)| {
                    let mut option = NbtCompound::new();
                    option.put_string("id", id.to_string());
                    option.put("display", display.to_nbt_tag_for_version(&version));
                    option.put_bool("initial", id == *initial_index);
                    NbtTag::Compound(option)
                });
                nbt.put_list("options", options.collect());
                label
            }
        };
        nbt.put("label", label.to_nbt_tag_for_version(&version));
        Ok(NbtTag::Compound(nbt))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lodatium_data::packet::CURRENT_MC_VERSION;

    fn compound(entries: Vec<(&str, NbtTag)>) -> NbtTag {
        let mut nbt = NbtCompound::new();
        for (name, tag) in entries {
            nbt.put(name, tag);
        }
        NbtTag::Compound(nbt)
    }

    fn string(value: &str) -> NbtTag {
        NbtTag::String(value.into())
    }

    // Keys and types as in vanilla's `ConfirmationDialog`, `NumberRangeInput`,
    // `SingleOptionInput`, `ActionButton` and `CustomAll` codecs.
    #[test]
    fn confirmation_matches_vanillas_codec() -> Result<(), WritingError> {
        let button = |text: &str, id: &str, width| ActionButton {
            text: TextComponent::text(text.to_string()),
            tooltip: None,
            width,
            action: DialogAction::Custom {
                id: id.to_string(),
                payload: None,
            },
        };
        let dialog = Dialog {
            r#type: "minecraft:confirmation".to_string(),
            title: TextComponent::text("Title"),
            body: Vec::new(),
            inputs: vec![
                DialogInput::NumberRange {
                    label: TextComponent::text("Amount"),
                    min: 0.0,
                    max: 10.0,
                    initial: 5.0,
                    step: 1.0,
                    label_format: None,
                },
                DialogInput::SingleOption {
                    label: TextComponent::text("Color"),
                    options: vec![TextComponent::text("Red")],
                    initial_index: 0,
                },
            ],
            buttons: vec![
                button("Yes", "plugin:yes", Some(100)),
                button("No", "plugin:no", None),
            ],
            links: Vec::new(),
            exit_action: None,
            after_action: None,
            can_close_with_escape: false,
            external_title: None,
        };
        let action = |id: &str| {
            compound(vec![
                ("type", string("minecraft:dynamic/custom")),
                ("id", string(id)),
            ])
        };
        let expected = compound(vec![
            ("type", string("minecraft:confirmation")),
            ("title", string("Title")),
            ("can_close_with_escape", NbtTag::Byte(0)),
            (
                "inputs",
                NbtTag::List(vec![
                    compound(vec![
                        ("key", string("input_0")),
                        ("type", string("minecraft:number_range")),
                        ("label", string("Amount")),
                        ("start", NbtTag::Float(0.0)),
                        ("end", NbtTag::Float(10.0)),
                        ("initial", NbtTag::Float(5.0)),
                        ("step", NbtTag::Float(1.0)),
                    ]),
                    compound(vec![
                        ("key", string("input_1")),
                        ("type", string("minecraft:single_option")),
                        ("label", string("Color")),
                        (
                            "options",
                            NbtTag::List(vec![compound(vec![
                                ("id", string("0")),
                                ("display", string("Red")),
                                ("initial", NbtTag::Byte(1)),
                            ])]),
                        ),
                    ]),
                ]),
            ),
            (
                "yes",
                compound(vec![
                    ("label", string("Yes")),
                    ("width", NbtTag::Int(100)),
                    ("action", action("plugin:yes")),
                ]),
            ),
            (
                "no",
                compound(vec![
                    ("label", string("No")),
                    ("action", action("plugin:no")),
                ]),
            ),
        ]);

        assert_eq!(
            NbtTag::Compound(dialog.to_nbt(CURRENT_MC_VERSION)?),
            expected
        );
        Ok(())
    }
}
