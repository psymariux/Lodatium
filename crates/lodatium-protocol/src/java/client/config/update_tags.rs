use std::io::Write;

use crate::{ClientPacket, WritingError, ser::NetworkWriteExt};

use crate::codec::var_int::VarInt;
use lodatium_data::{
    packet::clientbound::config::UPDATE_TAGS, tag::RegistryKey, tag_runtime::get_network_tags,
};
use lodatium_macros::java_packet;
use lodatium_util::version::JavaMinecraftVersion;

#[java_packet(UPDATE_TAGS)]
pub struct CUpdateTags<'a> {
    pub tags: &'a [lodatium_data::tag::RegistryKey],
}

impl<'a> CUpdateTags<'a> {
    #[must_use]
    pub const fn new(tags: &'a [RegistryKey]) -> Self {
        Self { tags }
    }
}

impl ClientPacket for CUpdateTags<'_> {
    fn write_packet_data(
        &self,
        mut write: impl Write,
        version: &JavaMinecraftVersion,
    ) -> Result<(), WritingError> {
        let valid_keys: Vec<_> = self
            .tags
            .iter()
            .copied()
            .filter(|key| key.is_valid_for_version(*version))
            .collect();

        write.write_list(&valid_keys, |p, &registry_key| {
            p.write_string(&format!("minecraft:{}", registry_key.identifier_string()))?;

            let entries = get_network_tags(*version, registry_key);
            p.write_var_int(&entries.len().try_into().map_err(|_| {
                WritingError::Message(format!("{} isn't representable as a VarInt", entries.len()))
            })?)?;

            for (key, ids) in &entries {
                p.write_string_bounded(key, u16::MAX as usize)?;
                p.write_list(ids, |p, &id| p.write_var_int(&VarInt::from(id)))?;
            }

            Ok(())
        })
    }
}
