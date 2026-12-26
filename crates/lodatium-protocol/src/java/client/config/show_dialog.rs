use crate::IdOr;
use crate::java::client::dialog::DialogNBT;
use lodatium_data::packet::clientbound::config::SHOW_DIALOG;
use lodatium_macros::java_packet;

use crate::ClientPacket;
use lodatium_util::version::JavaMinecraftVersion;

#[java_packet(SHOW_DIALOG)]
pub struct CConfigShowDialog<'a> {
    pub dialog: IdOr<DialogNBT<'a>>,
}

impl<'a> CConfigShowDialog<'a> {
    #[must_use]
    pub const fn new(dialog: IdOr<DialogNBT<'a>>) -> Self {
        Self { dialog }
    }
}

impl ClientPacket for CConfigShowDialog<'_> {
    fn write_packet_data(
        &self,
        mut write: impl std::io::Write,
        version: &JavaMinecraftVersion,
    ) -> Result<(), crate::ser::WritingError> {
        // The configuration packet has no holder id, only the dialog itself.
        match &self.dialog {
            IdOr::Value(dialog) => dialog.write_packet_data(&mut write, version),
            IdOr::Id(_) => Err(crate::ser::WritingError::Message(
                "Registry dialogs cannot be shown during configuration".to_string(),
            )),
        }
    }
}
