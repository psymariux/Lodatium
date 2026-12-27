use crate::codec::item_stack_seralizer::ItemStackTemplateSerializer;
use crate::codec::var_int::VarInt;
use lodatium_data::Advancement;
use lodatium_data::advancement_data::{AdvancementProgressData, FrameType};
use lodatium_data::item_stack::ItemStack;
use lodatium_data::packet::clientbound::play::UPDATE_ADVANCEMENTS;
use lodatium_macros::java_packet;
use lodatium_util::identifier::Identifier;
use lodatium_util::text::TextComponent;

use crate::ClientPacket;
use crate::ser::NetworkWriteExt;
use lodatium_util::version::JavaMinecraftVersion;

/// Owned wire representation of an advancement's display metadata, supporting both vanilla
/// static advancements and runtime datapack advancements.
#[derive(Clone)]
pub struct NetworkAdvancementDisplay {
    pub title: TextComponent,
    pub description: TextComponent,
    pub item_icon: ItemStack,
    pub frame_type: FrameType,
    pub background_texture: Option<String>,
    pub show_toast: bool,
    pub hidden: bool,
    pub x: f32,
    pub y: f32,
}

/// Owned wire representation of an advancement sent in [`CUpdateAdvancements`].
#[derive(Clone)]
pub struct NetworkAdvancement {
    pub id: Identifier,
    pub parent: Option<Identifier>,
    pub display: Option<NetworkAdvancementDisplay>,
    pub criteria: Vec<String>,
    pub requirements: Vec<Vec<String>>,
    pub send_telemetry: bool,
}

impl From<&'static Advancement> for NetworkAdvancement {
    fn from(adv: &'static Advancement) -> Self {
        Self {
            id: adv.id.clone(),
            parent: adv.parent.clone(),
            display: adv.display.as_ref().map(|d| NetworkAdvancementDisplay {
                title: d.get_title(),
                description: d.get_description(),
                item_icon: d.item_icon.clone(),
                frame_type: d.frame_type,
                background_texture: d.background_texture.map(ToOwned::to_owned),
                show_toast: d.show_toast,
                hidden: d.hidden,
                x: d.x,
                y: d.y,
            }),
            criteria: adv.criteria.iter().map(|c| (*c).to_owned()).collect(),
            requirements: adv
                .requirements
                .iter()
                .map(|group| group.iter().map(|r| (*r).to_owned()).collect())
                .collect(),
            send_telemetry: adv.send_telemetry,
        }
    }
}

#[java_packet(UPDATE_ADVANCEMENTS)]
#[allow(unused)]
pub struct CUpdateAdvancements {
    pub reset: bool,
    pub added: Vec<NetworkAdvancement>,
    pub removed: Vec<Identifier>,
    pub progress: Vec<AdvancementProgressData>,
    pub show_advancements: bool,
}

impl CUpdateAdvancements {
    #[must_use]
    #[allow(unused)]
    pub const fn new(
        reset: bool,
        added: Vec<NetworkAdvancement>,
        progress: Vec<AdvancementProgressData>,
        removed: Vec<Identifier>,
        show_advancements: bool,
    ) -> Self {
        Self {
            reset,
            added,
            removed,
            progress,
            show_advancements,
        }
    }
}

impl ClientPacket for CUpdateAdvancements {
    fn write_packet_data(
        &self,
        mut write: impl std::io::Write,
        version: &JavaMinecraftVersion,
    ) -> Result<(), crate::ser::WritingError> {
        write.write_bool(self.reset)?;

        write.write_var_int(&VarInt(self.added.len() as i32))?;
        for adv in &self.added {
            write.write_string(&adv.id.to_string())?;

            let has_parent = adv.parent.is_some();
            write.write_bool(has_parent)?;
            if let Some(ref p) = adv.parent {
                write.write_string(&p.to_string())?;
            }

            let has_display = adv.display.is_some();
            write.write_bool(has_display)?;
            if let Some(ref display) = adv.display {
                write.write_component(&display.title, version)?;
                write.write_component(&display.description, version)?;

                // Item icon
                ItemStackTemplateSerializer::from(display.item_icon.clone())
                    .write_with_version(&mut write, version)?;

                write.write_var_int(&VarInt(display.frame_type as i32))?;
                let flags = i32::from(display.background_texture.is_some())
                    | (i32::from(display.show_toast) << 1)
                    | (i32::from(display.hidden) << 2);
                write.write_i32_be(flags)?;
                if let Some(ref bg) = display.background_texture {
                    write.write_string(bg)?;
                }
                if *version < JavaMinecraftVersion::V_26_3 {
                    write.write_f32_be(display.x)?;
                    write.write_f32_be(display.y)?;
                }
            }

            if *version < JavaMinecraftVersion::V_1_20_2 {
                write.write_var_int(&VarInt(adv.criteria.len() as i32))?;
                for crit in &adv.criteria {
                    write.write_string(crit)?;
                }
            }

            write.write_var_int(&VarInt(adv.requirements.len() as i32))?;
            for req in &adv.requirements {
                write.write_var_int(&VarInt(req.len() as i32))?;
                for r in req {
                    write.write_string(r)?;
                }
            }

            if *version >= JavaMinecraftVersion::V_1_20 {
                write.write_bool(adv.send_telemetry)?;
            }

            // Since 26.3 the position in the advancement tree is sent per advancement instead of
            // being part of its display.
            if *version >= JavaMinecraftVersion::V_26_3 {
                let (x, y) = adv.display.as_ref().map_or((0.0, 0.0), |d| (d.x, d.y));
                write.write_f32_be(x)?;
                write.write_f32_be(y)?;
            }
        }

        write.write_var_int(&VarInt(self.removed.len() as i32))?;
        for rem in &self.removed {
            write.write_string(&rem.to_string())?;
        }

        write.write_var_int(&VarInt(self.progress.len() as i32))?;
        for prog in &self.progress {
            write.write_string(&prog.id.to_string())?;
            write.write_var_int(&VarInt(prog.progress.len() as i32))?;
            for crit in &prog.progress {
                write.write_string(&crit.criterion_id)?;
                let has_date = crit.achieve_date.is_some();
                write.write_bool(has_date)?;
                if let Some(date) = crit.achieve_date {
                    write.write_i64_be(date)?;
                }
            }
        }

        if *version >= JavaMinecraftVersion::V_1_21_5 {
            write.write_bool(self.show_advancements)?;
        }

        Ok(())
    }
}
