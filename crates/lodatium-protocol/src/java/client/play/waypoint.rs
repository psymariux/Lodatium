use std::io::Write;

use crate::ser::NetworkWriteExt;
use crate::{ClientPacket, VarInt, WritingError};
use lodatium_data::packet::clientbound::play::WAYPOINT;
use lodatium_macros::java_packet;
use lodatium_util::math::position::BlockPos;
use lodatium_util::math::vector2::Vector2;
use lodatium_util::version::JavaMinecraftVersion;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum WaypointOperation {
    Track = 0,
    Untrack = 1,
    Update = 2,
}

/// Where the client draws a waypoint (`TrackedWaypoint.Type`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WaypointTarget {
    Empty,
    Position(BlockPos),
    Chunk(Vector2<i32>),
    /// Radians.
    Azimuth(f32),
}

#[derive(Clone, Copy, Debug)]
pub struct WaypointIcon<'a> {
    pub style: &'a str,
    /// Only the red, green and blue bytes are sent.
    pub color: Option<i32>,
}

impl WaypointIcon<'_> {
    pub const DEFAULT_STYLE: &'static str = "minecraft:default";
}

/// Syncs tracked waypoints (`ClientboundTrackedWaypointPacket`) to client.
#[java_packet(WAYPOINT)]
pub struct CWaypoint<'a> {
    pub operation: WaypointOperation,
    pub identifier: Uuid,
    pub icon: WaypointIcon<'a>,
    pub target: WaypointTarget,
}

impl<'a> CWaypoint<'a> {
    #[must_use]
    pub const fn new(
        operation: WaypointOperation,
        identifier: Uuid,
        icon: WaypointIcon<'a>,
        target: WaypointTarget,
    ) -> Self {
        Self {
            operation,
            identifier,
            icon,
            target,
        }
    }

    #[must_use]
    pub const fn remove(identifier: Uuid) -> Self {
        Self::new(
            WaypointOperation::Untrack,
            identifier,
            WaypointIcon {
                style: WaypointIcon::DEFAULT_STYLE,
                color: None,
            },
            WaypointTarget::Empty,
        )
    }
}

impl ClientPacket for CWaypoint<'_> {
    fn write_packet_data(
        &self,
        mut write: impl Write,
        _version: &JavaMinecraftVersion,
    ) -> Result<(), WritingError> {
        write.write_var_int(&VarInt(self.operation as i32))?;

        // `Either<UUID, String>`, always the UUID side
        write.write_bool(true)?;
        write.write_uuid(&self.identifier)?;

        write.write_string(self.icon.style)?;
        write.write_bool(self.icon.color.is_some())?;
        if let Some(color) = self.icon.color {
            let [_, red, green, blue] = color.to_be_bytes();
            write.write_u8(red)?;
            write.write_u8(green)?;
            write.write_u8(blue)?;
        }

        match self.target {
            WaypointTarget::Empty => write.write_var_int(&VarInt(0))?,
            WaypointTarget::Position(pos) => {
                write.write_var_int(&VarInt(1))?;
                write.write_var_int(&VarInt(pos.0.x))?;
                write.write_var_int(&VarInt(pos.0.y))?;
                write.write_var_int(&VarInt(pos.0.z))?;
            }
            WaypointTarget::Chunk(chunk) => {
                write.write_var_int(&VarInt(2))?;
                write.write_var_int(&VarInt(chunk.x))?;
                write.write_var_int(&VarInt(chunk.y))?;
            }
            WaypointTarget::Azimuth(angle) => {
                write.write_var_int(&VarInt(3))?;
                write.write_f32_be(angle)?;
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(packet: &CWaypoint<'_>) -> Vec<u8> {
        let mut bytes = Vec::new();
        packet
            .write_packet_data(&mut bytes, &JavaMinecraftVersion::V_26_4_1)
            .unwrap();
        bytes
    }

    // Bytes worked out from `ClientboundTrackedWaypointPacket.STREAM_CODEC`.
    #[test]
    fn waypoint_packets_match_the_vanilla_codec() {
        let id = Uuid::from_u128(0x0011_2233_4455_6677_8899_aabb_ccdd_eeff);
        let uuid = [
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff,
        ];
        let prefix = |operation: u8| [&[operation, 1][..], &uuid].concat();
        let plain = [&[17][..], b"minecraft:default", &[0]].concat();
        let red = [&[16][..], b"minecraft:bowtie", &[1, 0x12, 0x34, 0x56]].concat();

        assert_eq!(
            bytes(&CWaypoint::remove(id)),
            [prefix(1), plain.clone(), vec![0]].concat()
        );
        assert_eq!(
            bytes(&CWaypoint::new(
                WaypointOperation::Track,
                id,
                WaypointIcon {
                    style: "minecraft:bowtie",
                    color: Some(0x7f12_3456),
                },
                WaypointTarget::Position(BlockPos::new(1, -1, 300)),
            )),
            [
                prefix(0),
                red,
                vec![1, 1, 0xff, 0xff, 0xff, 0xff, 0x0f, 0xac, 0x02]
            ]
            .concat()
        );
        let icon = WaypointIcon {
            style: WaypointIcon::DEFAULT_STYLE,
            color: None,
        };
        assert_eq!(
            bytes(&CWaypoint::new(
                WaypointOperation::Update,
                id,
                icon,
                WaypointTarget::Chunk(Vector2::new(2, -2)),
            )),
            [
                prefix(2),
                plain.clone(),
                vec![2, 2, 0xfe, 0xff, 0xff, 0xff, 0x0f]
            ]
            .concat()
        );
        assert_eq!(
            bytes(&CWaypoint::new(
                WaypointOperation::Update,
                id,
                icon,
                WaypointTarget::Azimuth(1.0),
            )),
            [prefix(2), plain, vec![3, 0x3f, 0x80, 0, 0]].concat()
        );
    }
}
