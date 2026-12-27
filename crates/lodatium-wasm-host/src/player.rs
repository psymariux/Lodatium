use super::{AccessorExt, in_active_context, run_blocking};
use crate::LockIgnorePoison;
use crate::RequireServer;

use crate::forms::FormsHostStateExt;
use lodatium_protocol::bedrock::client::PackIdVersion;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use wasmtime::component::{Accessor, HasSelf, Resource};

use crate::lodatium::plugin::forms::Form;
use crate::lodatium::plugin::java_dialogs::Dialog;
use crate::lodatium::plugin::player::PlayerInput;
use crate::state::{InventoryProvider, PluginHostState};
use crate::world::MAX_SEARCH_RADIUS;
use crate::{
    events::{from_wasm_game_mode, from_wasm_position, to_wasm_game_mode, to_wasm_position},
    living_entity::from_wit_damage_type,
    lodatium::{
        self,
        plugin::{
            damage_types::DamageType as WitDamageType,
            player::{Player, PlayerSkin, SkinParts},
            statistics::{
                CustomStatistic as WitCustomStatistic, StatisticCategory as WitStatisticCategory,
            },
            uuid::Uuid,
            world::World,
        },
    },
    uuid::UuidExt,
};
use lodatium_core::command::client_suggestions;
use lodatium_core::plugin::api::gui::PluginScreenHandler;
use lodatium_core::{
    entity::{
        EntityBase,
        player::{
            TitleMode,
            advancement::{AdvancementAward, PlayerAdvancement},
        },
    },
    net::DisconnectReason,
};
use lodatium_inventory::generic_container_screen_handler::{
    create_generic_3x3, create_generic_9x3, create_generic_9x6, create_hopper,
};
use lodatium_inventory::player::player_inventory::PlayerInventory;
use lodatium_protocol::Property;
use lodatium_protocol::bedrock::client::modal_form_request::CModalFormRequest;
use lodatium_protocol::java::client::dialog::DialogNBT;
use lodatium_protocol::java::server::play::SPlayerInput;
use lodatium_util::permission::PermissionLvl;
use lodatium_util::translation::Locale;
use std::str::FromStr;

use lodatium_protocol::bedrock::client::set_actor_data::{
    CSetActorData, MetadataValue, PropertySyncData, SyncedActorDataList, entity_data_key,
};
use lodatium_protocol::codec::var_ulong::VarULong;
use lodatium_util::version::{BedrockMinecraftVersion, JavaMinecraftVersion};

const fn from_wit_client_game_event(
    event: lodatium::plugin::player::ClientGameEvent,
) -> lodatium_protocol::java::client::play::GameEvent {
    use lodatium::plugin::player::ClientGameEvent as W;
    use lodatium_protocol::java::client::play::GameEvent as G;
    match event {
        W::NoRespawnBlockAvailable => G::NoRespawnBlockAvailable,
        W::BeginRaining => G::BeginRaining,
        W::EndRaining => G::EndRaining,
        W::ChangeGameMode => G::ChangeGameMode,
        W::WinGame => G::WinGame,
        W::DemoEvent => G::DemoEvent,
        W::ArrowHitPlayer => G::ArrowHitPlayer,
        W::RainLevelChange => G::RainLevelChange,
        W::ThunderLevelChange => G::ThunderLevelChange,
        W::PlayPufferfishStringSound => G::PlayPufferfishStringSound,
        W::PlayElderGuardianMobAppearance => G::PlayElderGuardianMobAppearance,
        W::EnabledRespawnScreen => G::EnabledRespawnScreen,
        W::LimitedCrafting => G::LimitedCrafting,
        W::StartWaitingChunks => G::StartWaitingChunks,
    }
}

pub(crate) fn from_wit_server_link(
    state: &mut PluginHostState,
    link: lodatium::plugin::player::ServerLink,
) -> wasmtime::Result<(lodatium_protocol::Label, String)> {
    use lodatium::plugin::player::{KnownServerLink, ServerLinkLabel};
    let label = match link.label {
        ServerLinkLabel::Known(known) => {
            let link_type = match known {
                KnownServerLink::BugReport => lodatium_protocol::LinkType::BugReport,
                KnownServerLink::CommunityGuidelines => {
                    lodatium_protocol::LinkType::CommunityGuidelines
                }
                KnownServerLink::Support => lodatium_protocol::LinkType::Support,
                KnownServerLink::Status => lodatium_protocol::LinkType::Status,
                KnownServerLink::Feedback => lodatium_protocol::LinkType::Feedback,
                KnownServerLink::Community => lodatium_protocol::LinkType::Community,
                KnownServerLink::Website => lodatium_protocol::LinkType::Website,
                KnownServerLink::Forums => lodatium_protocol::LinkType::Forums,
                KnownServerLink::News => lodatium_protocol::LinkType::News,
                KnownServerLink::Announcements => lodatium_protocol::LinkType::Announcements,
            };
            lodatium_protocol::Label::BuiltIn(link_type)
        }
        ServerLinkLabel::Custom(text) => {
            let text_res = state.take(text)?;
            lodatium_protocol::Label::TextComponent(Box::new(text_res))
        }
    };
    Ok((label, link.url))
}

pub(crate) const fn to_wasm_java_version(
    version: JavaMinecraftVersion,
) -> lodatium::plugin::player::JavaMinecraftVersion {
    match version {
        JavaMinecraftVersion::V_1_7_2 => lodatium::plugin::player::JavaMinecraftVersion::V172,
        JavaMinecraftVersion::V_1_7_6 => lodatium::plugin::player::JavaMinecraftVersion::V176,
        JavaMinecraftVersion::V_1_8 => lodatium::plugin::player::JavaMinecraftVersion::V18,
        JavaMinecraftVersion::V_1_9 => lodatium::plugin::player::JavaMinecraftVersion::V19,
        JavaMinecraftVersion::V_1_9_1 => lodatium::plugin::player::JavaMinecraftVersion::V191,
        JavaMinecraftVersion::V_1_9_2 => lodatium::plugin::player::JavaMinecraftVersion::V192,
        JavaMinecraftVersion::V_1_9_3 => lodatium::plugin::player::JavaMinecraftVersion::V193,
        JavaMinecraftVersion::V_1_10 => lodatium::plugin::player::JavaMinecraftVersion::V110,
        JavaMinecraftVersion::V_1_11 => lodatium::plugin::player::JavaMinecraftVersion::V111,
        JavaMinecraftVersion::V_1_11_1 => lodatium::plugin::player::JavaMinecraftVersion::V1111,
        JavaMinecraftVersion::V_1_12 => lodatium::plugin::player::JavaMinecraftVersion::V112,
        JavaMinecraftVersion::V_1_12_1 => lodatium::plugin::player::JavaMinecraftVersion::V1121,
        JavaMinecraftVersion::V_1_12_2 => lodatium::plugin::player::JavaMinecraftVersion::V1122,
        JavaMinecraftVersion::V_1_13 => lodatium::plugin::player::JavaMinecraftVersion::V113,
        JavaMinecraftVersion::V_1_13_1 => lodatium::plugin::player::JavaMinecraftVersion::V1131,
        JavaMinecraftVersion::V_1_13_2 => lodatium::plugin::player::JavaMinecraftVersion::V1132,
        JavaMinecraftVersion::V_1_14 => lodatium::plugin::player::JavaMinecraftVersion::V114,
        JavaMinecraftVersion::V_1_14_1 => lodatium::plugin::player::JavaMinecraftVersion::V1141,
        JavaMinecraftVersion::V_1_14_2 => lodatium::plugin::player::JavaMinecraftVersion::V1142,
        JavaMinecraftVersion::V_1_14_3 => lodatium::plugin::player::JavaMinecraftVersion::V1143,
        JavaMinecraftVersion::V_1_14_4 => lodatium::plugin::player::JavaMinecraftVersion::V1144,
        JavaMinecraftVersion::V_1_15 => lodatium::plugin::player::JavaMinecraftVersion::V115,
        JavaMinecraftVersion::V_1_15_1 => lodatium::plugin::player::JavaMinecraftVersion::V1151,
        JavaMinecraftVersion::V_1_15_2 => lodatium::plugin::player::JavaMinecraftVersion::V1152,
        JavaMinecraftVersion::V_1_16 => lodatium::plugin::player::JavaMinecraftVersion::V116,
        JavaMinecraftVersion::V_1_16_1 => lodatium::plugin::player::JavaMinecraftVersion::V1161,
        JavaMinecraftVersion::V_1_16_2 => lodatium::plugin::player::JavaMinecraftVersion::V1162,
        JavaMinecraftVersion::V_1_16_3 => lodatium::plugin::player::JavaMinecraftVersion::V1163,
        JavaMinecraftVersion::V_1_16_4 => lodatium::plugin::player::JavaMinecraftVersion::V1164,
        JavaMinecraftVersion::V_1_17 => lodatium::plugin::player::JavaMinecraftVersion::V117,
        JavaMinecraftVersion::V_1_17_1 => lodatium::plugin::player::JavaMinecraftVersion::V1171,
        JavaMinecraftVersion::V_1_18 => lodatium::plugin::player::JavaMinecraftVersion::V118,
        JavaMinecraftVersion::V_1_18_2 => lodatium::plugin::player::JavaMinecraftVersion::V1182,
        JavaMinecraftVersion::V_1_19 => lodatium::plugin::player::JavaMinecraftVersion::V119,
        JavaMinecraftVersion::V_1_19_1 => lodatium::plugin::player::JavaMinecraftVersion::V1191,
        JavaMinecraftVersion::V_1_19_3 => lodatium::plugin::player::JavaMinecraftVersion::V1193,
        JavaMinecraftVersion::V_1_19_4 => lodatium::plugin::player::JavaMinecraftVersion::V1194,
        JavaMinecraftVersion::V_1_20 => lodatium::plugin::player::JavaMinecraftVersion::V120,
        JavaMinecraftVersion::V_1_20_2 => lodatium::plugin::player::JavaMinecraftVersion::V1202,
        JavaMinecraftVersion::V_1_20_3 => lodatium::plugin::player::JavaMinecraftVersion::V1203,
        JavaMinecraftVersion::V_1_20_5 => lodatium::plugin::player::JavaMinecraftVersion::V1205,
        JavaMinecraftVersion::V_1_21 => lodatium::plugin::player::JavaMinecraftVersion::V121,
        JavaMinecraftVersion::V_1_21_2 => lodatium::plugin::player::JavaMinecraftVersion::V1212,
        JavaMinecraftVersion::V_1_21_4 => lodatium::plugin::player::JavaMinecraftVersion::V1214,
        JavaMinecraftVersion::V_1_21_5 => lodatium::plugin::player::JavaMinecraftVersion::V1215,
        JavaMinecraftVersion::V_1_21_6 => lodatium::plugin::player::JavaMinecraftVersion::V1216,
        JavaMinecraftVersion::V_1_21_7 => lodatium::plugin::player::JavaMinecraftVersion::V1217,
        JavaMinecraftVersion::V_1_21_9 => lodatium::plugin::player::JavaMinecraftVersion::V1219,
        JavaMinecraftVersion::V_1_21_11 => lodatium::plugin::player::JavaMinecraftVersion::V12111,
        JavaMinecraftVersion::V_26_1 => lodatium::plugin::player::JavaMinecraftVersion::V261,
        JavaMinecraftVersion::V_26_2 => lodatium::plugin::player::JavaMinecraftVersion::V262,
        JavaMinecraftVersion::V_26_3 => lodatium::plugin::player::JavaMinecraftVersion::V263,
        JavaMinecraftVersion::V_26_4 => lodatium::plugin::player::JavaMinecraftVersion::V264,
        JavaMinecraftVersion::V_26_4_1 => lodatium::plugin::player::JavaMinecraftVersion::V2641,
        JavaMinecraftVersion::Unknown => lodatium::plugin::player::JavaMinecraftVersion::Unknown,
    }
}

pub(crate) const fn from_wasm_java_version(
    version: lodatium::plugin::player::JavaMinecraftVersion,
) -> JavaMinecraftVersion {
    match version {
        lodatium::plugin::player::JavaMinecraftVersion::V172 => JavaMinecraftVersion::V_1_7_2,
        lodatium::plugin::player::JavaMinecraftVersion::V176 => JavaMinecraftVersion::V_1_7_6,
        lodatium::plugin::player::JavaMinecraftVersion::V18 => JavaMinecraftVersion::V_1_8,
        lodatium::plugin::player::JavaMinecraftVersion::V19 => JavaMinecraftVersion::V_1_9,
        lodatium::plugin::player::JavaMinecraftVersion::V191 => JavaMinecraftVersion::V_1_9_1,
        lodatium::plugin::player::JavaMinecraftVersion::V192 => JavaMinecraftVersion::V_1_9_2,
        lodatium::plugin::player::JavaMinecraftVersion::V193 => JavaMinecraftVersion::V_1_9_3,
        lodatium::plugin::player::JavaMinecraftVersion::V110 => JavaMinecraftVersion::V_1_10,
        lodatium::plugin::player::JavaMinecraftVersion::V111 => JavaMinecraftVersion::V_1_11,
        lodatium::plugin::player::JavaMinecraftVersion::V1111 => JavaMinecraftVersion::V_1_11_1,
        lodatium::plugin::player::JavaMinecraftVersion::V112 => JavaMinecraftVersion::V_1_12,
        lodatium::plugin::player::JavaMinecraftVersion::V1121 => JavaMinecraftVersion::V_1_12_1,
        lodatium::plugin::player::JavaMinecraftVersion::V1122 => JavaMinecraftVersion::V_1_12_2,
        lodatium::plugin::player::JavaMinecraftVersion::V113 => JavaMinecraftVersion::V_1_13,
        lodatium::plugin::player::JavaMinecraftVersion::V1131 => JavaMinecraftVersion::V_1_13_1,
        lodatium::plugin::player::JavaMinecraftVersion::V1132 => JavaMinecraftVersion::V_1_13_2,
        lodatium::plugin::player::JavaMinecraftVersion::V114 => JavaMinecraftVersion::V_1_14,
        lodatium::plugin::player::JavaMinecraftVersion::V1141 => JavaMinecraftVersion::V_1_14_1,
        lodatium::plugin::player::JavaMinecraftVersion::V1142 => JavaMinecraftVersion::V_1_14_2,
        lodatium::plugin::player::JavaMinecraftVersion::V1143 => JavaMinecraftVersion::V_1_14_3,
        lodatium::plugin::player::JavaMinecraftVersion::V1144 => JavaMinecraftVersion::V_1_14_4,
        lodatium::plugin::player::JavaMinecraftVersion::V115 => JavaMinecraftVersion::V_1_15,
        lodatium::plugin::player::JavaMinecraftVersion::V1151 => JavaMinecraftVersion::V_1_15_1,
        lodatium::plugin::player::JavaMinecraftVersion::V1152 => JavaMinecraftVersion::V_1_15_2,
        lodatium::plugin::player::JavaMinecraftVersion::V116 => JavaMinecraftVersion::V_1_16,
        lodatium::plugin::player::JavaMinecraftVersion::V1161 => JavaMinecraftVersion::V_1_16_1,
        lodatium::plugin::player::JavaMinecraftVersion::V1162 => JavaMinecraftVersion::V_1_16_2,
        lodatium::plugin::player::JavaMinecraftVersion::V1163 => JavaMinecraftVersion::V_1_16_3,
        lodatium::plugin::player::JavaMinecraftVersion::V1164 => JavaMinecraftVersion::V_1_16_4,
        lodatium::plugin::player::JavaMinecraftVersion::V117 => JavaMinecraftVersion::V_1_17,
        lodatium::plugin::player::JavaMinecraftVersion::V1171 => JavaMinecraftVersion::V_1_17_1,
        lodatium::plugin::player::JavaMinecraftVersion::V118 => JavaMinecraftVersion::V_1_18,
        lodatium::plugin::player::JavaMinecraftVersion::V1182 => JavaMinecraftVersion::V_1_18_2,
        lodatium::plugin::player::JavaMinecraftVersion::V119 => JavaMinecraftVersion::V_1_19,
        lodatium::plugin::player::JavaMinecraftVersion::V1191 => JavaMinecraftVersion::V_1_19_1,
        lodatium::plugin::player::JavaMinecraftVersion::V1193 => JavaMinecraftVersion::V_1_19_3,
        lodatium::plugin::player::JavaMinecraftVersion::V1194 => JavaMinecraftVersion::V_1_19_4,
        lodatium::plugin::player::JavaMinecraftVersion::V120 => JavaMinecraftVersion::V_1_20,
        lodatium::plugin::player::JavaMinecraftVersion::V1202 => JavaMinecraftVersion::V_1_20_2,
        lodatium::plugin::player::JavaMinecraftVersion::V1203 => JavaMinecraftVersion::V_1_20_3,
        lodatium::plugin::player::JavaMinecraftVersion::V1205 => JavaMinecraftVersion::V_1_20_5,
        lodatium::plugin::player::JavaMinecraftVersion::V121 => JavaMinecraftVersion::V_1_21,
        lodatium::plugin::player::JavaMinecraftVersion::V1212 => JavaMinecraftVersion::V_1_21_2,
        lodatium::plugin::player::JavaMinecraftVersion::V1214 => JavaMinecraftVersion::V_1_21_4,
        lodatium::plugin::player::JavaMinecraftVersion::V1215 => JavaMinecraftVersion::V_1_21_5,
        lodatium::plugin::player::JavaMinecraftVersion::V1216 => JavaMinecraftVersion::V_1_21_6,
        lodatium::plugin::player::JavaMinecraftVersion::V1217 => JavaMinecraftVersion::V_1_21_7,
        lodatium::plugin::player::JavaMinecraftVersion::V1219 => JavaMinecraftVersion::V_1_21_9,
        lodatium::plugin::player::JavaMinecraftVersion::V12111 => JavaMinecraftVersion::V_1_21_11,
        lodatium::plugin::player::JavaMinecraftVersion::V261 => JavaMinecraftVersion::V_26_1,
        lodatium::plugin::player::JavaMinecraftVersion::V262 => JavaMinecraftVersion::V_26_2,
        lodatium::plugin::player::JavaMinecraftVersion::V263 => JavaMinecraftVersion::V_26_3,
        lodatium::plugin::player::JavaMinecraftVersion::V264 => JavaMinecraftVersion::V_26_4,
        lodatium::plugin::player::JavaMinecraftVersion::V2641 => JavaMinecraftVersion::V_26_4_1,
        lodatium::plugin::player::JavaMinecraftVersion::Unknown => JavaMinecraftVersion::Unknown,
    }
}

pub(crate) const fn to_wasm_bedrock_version(
    version: BedrockMinecraftVersion,
) -> lodatium::plugin::player::BedrockMinecraftVersion {
    match version {
        BedrockMinecraftVersion::V_1_21 => lodatium::plugin::player::BedrockMinecraftVersion::V121,
        BedrockMinecraftVersion::V_1_26_51 => {
            lodatium::plugin::player::BedrockMinecraftVersion::V12651
        }
        BedrockMinecraftVersion::V_1_26_60 => {
            lodatium::plugin::player::BedrockMinecraftVersion::V12660
        }
        BedrockMinecraftVersion::V_1_26_70 => {
            lodatium::plugin::player::BedrockMinecraftVersion::V12670
        }
        BedrockMinecraftVersion::Unknown => {
            lodatium::plugin::player::BedrockMinecraftVersion::Unknown
        }
    }
}

const fn to_wasm_chat_mode(
    mode: &lodatium_core::entity::player::ChatMode,
) -> lodatium::plugin::player::ChatMode {
    match mode {
        lodatium_core::entity::player::ChatMode::Enabled => {
            lodatium::plugin::player::ChatMode::Enabled
        }
        lodatium_core::entity::player::ChatMode::CommandsOnly => {
            lodatium::plugin::player::ChatMode::CommandsOnly
        }
        lodatium_core::entity::player::ChatMode::Hidden => {
            lodatium::plugin::player::ChatMode::Hidden
        }
    }
}

#[must_use]
pub const fn to_wit_statistic_category(
    category: lodatium_data::statistic::StatisticCategory,
) -> WitStatisticCategory {
    match category {
        lodatium_data::statistic::StatisticCategory::Mined => WitStatisticCategory::Mined,
        lodatium_data::statistic::StatisticCategory::Crafted => WitStatisticCategory::Crafted,
        lodatium_data::statistic::StatisticCategory::Used => WitStatisticCategory::Used,
        lodatium_data::statistic::StatisticCategory::Broken => WitStatisticCategory::Broken,
        lodatium_data::statistic::StatisticCategory::PickedUp => WitStatisticCategory::PickedUp,
        lodatium_data::statistic::StatisticCategory::Dropped => WitStatisticCategory::Dropped,
        lodatium_data::statistic::StatisticCategory::Killed => WitStatisticCategory::Killed,
        lodatium_data::statistic::StatisticCategory::KilledBy => WitStatisticCategory::KilledBy,
        lodatium_data::statistic::StatisticCategory::Custom => WitStatisticCategory::Custom,
    }
}

#[must_use]
pub const fn from_wit_statistic_category(
    wit: WitStatisticCategory,
) -> lodatium_data::statistic::StatisticCategory {
    match wit {
        WitStatisticCategory::Mined => lodatium_data::statistic::StatisticCategory::Mined,
        WitStatisticCategory::Crafted => lodatium_data::statistic::StatisticCategory::Crafted,
        WitStatisticCategory::Used => lodatium_data::statistic::StatisticCategory::Used,
        WitStatisticCategory::Broken => lodatium_data::statistic::StatisticCategory::Broken,
        WitStatisticCategory::PickedUp => lodatium_data::statistic::StatisticCategory::PickedUp,
        WitStatisticCategory::Dropped => lodatium_data::statistic::StatisticCategory::Dropped,
        WitStatisticCategory::Killed => lodatium_data::statistic::StatisticCategory::Killed,
        WitStatisticCategory::KilledBy => lodatium_data::statistic::StatisticCategory::KilledBy,
        WitStatisticCategory::Custom => lodatium_data::statistic::StatisticCategory::Custom,
    }
}

#[must_use]
pub const fn to_wit_custom_statistic(
    stat: lodatium_data::statistic::CustomStatistic,
) -> WitCustomStatistic {
    // SAFETY: WitCustomStatistic is generated in the same numerical order as CustomStatistic
    unsafe { std::mem::transmute(stat as u8) }
}

#[must_use]
pub fn from_wit_custom_statistic(
    wit: WitCustomStatistic,
) -> lodatium_data::statistic::CustomStatistic {
    lodatium_data::statistic::CustomStatistic::from_i32(wit as i32)
        .unwrap_or(lodatium_data::statistic::CustomStatistic::PlayTime)
}

const fn to_wasm_bedrock_device_os(os: i32) -> lodatium::plugin::player::BedrockDeviceOs {
    match os {
        1 => lodatium::plugin::player::BedrockDeviceOs::Android,
        2 => lodatium::plugin::player::BedrockDeviceOs::Ios,
        3 => lodatium::plugin::player::BedrockDeviceOs::Osx,
        4 => lodatium::plugin::player::BedrockDeviceOs::Amazon,
        5 => lodatium::plugin::player::BedrockDeviceOs::GearVr,
        6 => lodatium::plugin::player::BedrockDeviceOs::HoloLens,
        7 => lodatium::plugin::player::BedrockDeviceOs::Windows10,
        8 => lodatium::plugin::player::BedrockDeviceOs::Win32,
        9 => lodatium::plugin::player::BedrockDeviceOs::Dedicated,
        10 => lodatium::plugin::player::BedrockDeviceOs::TvOs,
        11 => lodatium::plugin::player::BedrockDeviceOs::Playstation,
        12 => lodatium::plugin::player::BedrockDeviceOs::Nintendo,
        13 => lodatium::plugin::player::BedrockDeviceOs::Xbox,
        14 => lodatium::plugin::player::BedrockDeviceOs::WindowsPhone,
        15 => lodatium::plugin::player::BedrockDeviceOs::Linux,
        _ => lodatium::plugin::player::BedrockDeviceOs::Unknown,
    }
}

const fn to_wasm_bedrock_input_mode(mode: i32) -> lodatium::plugin::player::BedrockInputMode {
    match mode {
        1 => lodatium::plugin::player::BedrockInputMode::Mouse,
        2 => lodatium::plugin::player::BedrockInputMode::Touch,
        3 => lodatium::plugin::player::BedrockInputMode::GamePad,
        4 => lodatium::plugin::player::BedrockInputMode::MotionController,
        _ => lodatium::plugin::player::BedrockInputMode::Unknown,
    }
}

const fn to_wasm_bedrock_ui_profile(profile: i32) -> lodatium::plugin::player::BedrockUiProfile {
    match profile {
        0 => lodatium::plugin::player::BedrockUiProfile::Classic,
        1 => lodatium::plugin::player::BedrockUiProfile::Pocket,
        _ => lodatium::plugin::player::BedrockUiProfile::Unknown,
    }
}

const fn to_wasm_bedrock_graphics_mode(mode: i32) -> lodatium::plugin::player::BedrockGraphicsMode {
    match mode {
        0 => lodatium::plugin::player::BedrockGraphicsMode::Simple,
        1 => lodatium::plugin::player::BedrockGraphicsMode::Fancy,
        2 => lodatium::plugin::player::BedrockGraphicsMode::RayTraced,
        _ => lodatium::plugin::player::BedrockGraphicsMode::Unknown,
    }
}

const fn from_wasm_bedrock_ability(
    ability: lodatium::plugin::player::BedrockAbility,
) -> lodatium_protocol::bedrock::client::update_abilities::Ability {
    match ability {
        lodatium::plugin::player::BedrockAbility::Build => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::Build
        }
        lodatium::plugin::player::BedrockAbility::Mine => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::Mine
        }
        lodatium::plugin::player::BedrockAbility::DoorsAndSwitches => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::DoorsAndSwitches
        }
        lodatium::plugin::player::BedrockAbility::OpenContainers => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::OpenContainers
        }
        lodatium::plugin::player::BedrockAbility::AttackPlayers => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::AttackPlayers
        }
        lodatium::plugin::player::BedrockAbility::AttackMobs => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::AttackMobs
        }
        lodatium::plugin::player::BedrockAbility::OperatorCommands => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::OperatorCommands
        }
        lodatium::plugin::player::BedrockAbility::Teleport => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::Teleport
        }
        lodatium::plugin::player::BedrockAbility::Invulnerable => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::Invulnerable
        }
        lodatium::plugin::player::BedrockAbility::Flying => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::Flying
        }
        lodatium::plugin::player::BedrockAbility::MayFly => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::MayFly
        }
        lodatium::plugin::player::BedrockAbility::Instabuild => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::Instabuild
        }
        lodatium::plugin::player::BedrockAbility::Lightning => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::Lightning
        }
        lodatium::plugin::player::BedrockAbility::FlySpeed => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::FlySpeed
        }
        lodatium::plugin::player::BedrockAbility::WalkSpeed => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::WalkSpeed
        }
        lodatium::plugin::player::BedrockAbility::Muted => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::Muted
        }
        lodatium::plugin::player::BedrockAbility::WorldBuilder => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::WorldBuilder
        }
        lodatium::plugin::player::BedrockAbility::NoClip => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::NoClip
        }
        lodatium::plugin::player::BedrockAbility::PrivilegedBuilder => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::PrivilegedBuilder
        }
        lodatium::plugin::player::BedrockAbility::VerticalFlySpeed => {
            lodatium_protocol::bedrock::client::update_abilities::Ability::VerticalFlySpeed
        }
    }
}

#[allow(clippy::too_many_lines)]
const fn from_wasm_bedrock_status_flag(flag: lodatium::plugin::player::BedrockStatusFlag) -> u32 {
    use lodatium_protocol::bedrock::client::set_actor_data::entity_data_flag;
    match flag {
        lodatium::plugin::player::BedrockStatusFlag::OnFire => entity_data_flag::ON_FIRE,
        lodatium::plugin::player::BedrockStatusFlag::Sneaking => entity_data_flag::SNEAKING,
        lodatium::plugin::player::BedrockStatusFlag::Riding => entity_data_flag::RIDING,
        lodatium::plugin::player::BedrockStatusFlag::Sprinting => entity_data_flag::SPRINTING,
        lodatium::plugin::player::BedrockStatusFlag::UsingItem => entity_data_flag::USING_ITEM,
        lodatium::plugin::player::BedrockStatusFlag::Invisible => entity_data_flag::INVISIBLE,
        lodatium::plugin::player::BedrockStatusFlag::Tempted => entity_data_flag::TEMPTED,
        lodatium::plugin::player::BedrockStatusFlag::InLove => entity_data_flag::IN_LOVE,
        lodatium::plugin::player::BedrockStatusFlag::Saddled => entity_data_flag::SADDLED,
        lodatium::plugin::player::BedrockStatusFlag::Powered => entity_data_flag::POWERED,
        lodatium::plugin::player::BedrockStatusFlag::Ignited => entity_data_flag::IGNITED,
        lodatium::plugin::player::BedrockStatusFlag::Baby => entity_data_flag::BABY,
        lodatium::plugin::player::BedrockStatusFlag::Converting => entity_data_flag::CONVERTING,
        lodatium::plugin::player::BedrockStatusFlag::Critical => entity_data_flag::CRITICAL,
        lodatium::plugin::player::BedrockStatusFlag::ShowName => entity_data_flag::SHOW_NAME,
        lodatium::plugin::player::BedrockStatusFlag::AlwaysShowName => {
            entity_data_flag::ALWAYS_SHOW_NAME
        }
        lodatium::plugin::player::BedrockStatusFlag::NoAi => entity_data_flag::NO_AI,
        lodatium::plugin::player::BedrockStatusFlag::Silent => entity_data_flag::SILENT,
        lodatium::plugin::player::BedrockStatusFlag::WallClimbing => {
            entity_data_flag::WALL_CLIMBING
        }
        lodatium::plugin::player::BedrockStatusFlag::Climb => entity_data_flag::CLIMB,
        lodatium::plugin::player::BedrockStatusFlag::Swim => entity_data_flag::SWIM,
        lodatium::plugin::player::BedrockStatusFlag::Fly => entity_data_flag::FLY,
        lodatium::plugin::player::BedrockStatusFlag::Walk => entity_data_flag::WALK,
        lodatium::plugin::player::BedrockStatusFlag::Resting => entity_data_flag::RESTING,
        lodatium::plugin::player::BedrockStatusFlag::Sitting => entity_data_flag::SITTING,
        lodatium::plugin::player::BedrockStatusFlag::Angry => entity_data_flag::ANGRY,
        lodatium::plugin::player::BedrockStatusFlag::Interested => entity_data_flag::INTERESTED,
        lodatium::plugin::player::BedrockStatusFlag::Charged => entity_data_flag::CHARGED,
        lodatium::plugin::player::BedrockStatusFlag::Tamed => entity_data_flag::TAMED,
        lodatium::plugin::player::BedrockStatusFlag::Orphaned => entity_data_flag::ORPHANED,
        lodatium::plugin::player::BedrockStatusFlag::Leashed => entity_data_flag::LEASHED,
        lodatium::plugin::player::BedrockStatusFlag::Sheared => entity_data_flag::SHEARED,
        lodatium::plugin::player::BedrockStatusFlag::Gliding => entity_data_flag::GLIDING,
        lodatium::plugin::player::BedrockStatusFlag::Elder => entity_data_flag::ELDER,
        lodatium::plugin::player::BedrockStatusFlag::Moving => entity_data_flag::MOVING,
        lodatium::plugin::player::BedrockStatusFlag::Breathing => entity_data_flag::BREATHING,
        lodatium::plugin::player::BedrockStatusFlag::Chested => entity_data_flag::CHESTED,
        lodatium::plugin::player::BedrockStatusFlag::Stackable => entity_data_flag::STACKABLE,
        lodatium::plugin::player::BedrockStatusFlag::ShowBottom => entity_data_flag::SHOW_BOTTOM,
        lodatium::plugin::player::BedrockStatusFlag::Standing => entity_data_flag::STANDING,
        lodatium::plugin::player::BedrockStatusFlag::Shaking => entity_data_flag::SHAKING,
        lodatium::plugin::player::BedrockStatusFlag::Idling => entity_data_flag::IDLING,
        lodatium::plugin::player::BedrockStatusFlag::Casting => entity_data_flag::CASTING,
        lodatium::plugin::player::BedrockStatusFlag::Charging => entity_data_flag::CHARGING,
        lodatium::plugin::player::BedrockStatusFlag::KeyboardControlled => {
            entity_data_flag::KEYBOARD_CONTROLLED
        }
        lodatium::plugin::player::BedrockStatusFlag::PowerJump => entity_data_flag::POWER_JUMP,
        lodatium::plugin::player::BedrockStatusFlag::Dash => entity_data_flag::DASH,
        lodatium::plugin::player::BedrockStatusFlag::Lingering => entity_data_flag::LINGERING,
        lodatium::plugin::player::BedrockStatusFlag::HasCollision => {
            entity_data_flag::HAS_COLLISION
        }
        lodatium::plugin::player::BedrockStatusFlag::HasGravity => entity_data_flag::HAS_GRAVITY,
        lodatium::plugin::player::BedrockStatusFlag::FireImmune => entity_data_flag::FIRE_IMMUNE,
        lodatium::plugin::player::BedrockStatusFlag::Dancing => entity_data_flag::DANCING,
        lodatium::plugin::player::BedrockStatusFlag::Enchanted => entity_data_flag::ENCHANTED,
        lodatium::plugin::player::BedrockStatusFlag::ReturnTrident => {
            entity_data_flag::RETURN_TRIDENT
        }
        lodatium::plugin::player::BedrockStatusFlag::ContainerPrivate => {
            entity_data_flag::CONTAINER_PRIVATE
        }
        lodatium::plugin::player::BedrockStatusFlag::Transforming => entity_data_flag::TRANSFORMING,
        lodatium::plugin::player::BedrockStatusFlag::DamageNearbyMobs => {
            entity_data_flag::DAMAGE_NEARBY_MOBS
        }
        lodatium::plugin::player::BedrockStatusFlag::Swimming => entity_data_flag::SWIMMING,
        lodatium::plugin::player::BedrockStatusFlag::Bribed => entity_data_flag::BRIBED,
        lodatium::plugin::player::BedrockStatusFlag::Pregnant => entity_data_flag::PREGNANT,
        lodatium::plugin::player::BedrockStatusFlag::LayingEgg => entity_data_flag::LAYING_EGG,
        lodatium::plugin::player::BedrockStatusFlag::PassengerCanPick => {
            entity_data_flag::PASSENGER_CAN_PICK
        }
        lodatium::plugin::player::BedrockStatusFlag::TransitionSitting => {
            entity_data_flag::TRANSITION_SITTING
        }
        lodatium::plugin::player::BedrockStatusFlag::Eating => entity_data_flag::EATING,
        lodatium::plugin::player::BedrockStatusFlag::LayingDown => entity_data_flag::LAYING_DOWN,
        lodatium::plugin::player::BedrockStatusFlag::Sneezing => entity_data_flag::SNEEZING,
        lodatium::plugin::player::BedrockStatusFlag::Trusting => entity_data_flag::TRUSTING,
        lodatium::plugin::player::BedrockStatusFlag::Rolling => entity_data_flag::ROLLING,
        lodatium::plugin::player::BedrockStatusFlag::Scared => entity_data_flag::SCARED,
        lodatium::plugin::player::BedrockStatusFlag::InScaffolding => {
            entity_data_flag::IN_SCAFFOLDING
        }
        lodatium::plugin::player::BedrockStatusFlag::OverScaffolding => {
            entity_data_flag::OVER_SCAFFOLDING
        }
        lodatium::plugin::player::BedrockStatusFlag::DescendThroughBlock => {
            entity_data_flag::DESCEND_THROUGH_BLOCK
        }
        lodatium::plugin::player::BedrockStatusFlag::Blocking => entity_data_flag::BLOCKING,
        lodatium::plugin::player::BedrockStatusFlag::TransitionBlocking => {
            entity_data_flag::TRANSITION_BLOCKING
        }
        lodatium::plugin::player::BedrockStatusFlag::BlockedUsingShield => {
            entity_data_flag::BLOCKED_USING_SHIELD
        }
        lodatium::plugin::player::BedrockStatusFlag::BlockedUsingDamagedShield => {
            entity_data_flag::BLOCKED_USING_DAMAGED_SHIELD
        }
        lodatium::plugin::player::BedrockStatusFlag::Sleeping => entity_data_flag::SLEEPING,
        lodatium::plugin::player::BedrockStatusFlag::WantsToWake => entity_data_flag::WANTS_TO_WAKE,
        lodatium::plugin::player::BedrockStatusFlag::TradeInterest => {
            entity_data_flag::TRADE_INTEREST
        }
        lodatium::plugin::player::BedrockStatusFlag::DoorBreaker => entity_data_flag::DOOR_BREAKER,
        lodatium::plugin::player::BedrockStatusFlag::BreakingObstruction => {
            entity_data_flag::BREAKING_OBSTRUCTION
        }
        lodatium::plugin::player::BedrockStatusFlag::DoorOpener => entity_data_flag::DOOR_OPENER,
        lodatium::plugin::player::BedrockStatusFlag::Captain => entity_data_flag::CAPTAIN,
        lodatium::plugin::player::BedrockStatusFlag::Stunned => entity_data_flag::STUNNED,
        lodatium::plugin::player::BedrockStatusFlag::Roaring => entity_data_flag::ROARING,
        lodatium::plugin::player::BedrockStatusFlag::DelayedAttack => {
            entity_data_flag::DELAYED_ATTACK
        }
        lodatium::plugin::player::BedrockStatusFlag::AvoidingMobs => {
            entity_data_flag::AVOIDING_MOBS
        }
        lodatium::plugin::player::BedrockStatusFlag::AvoidingBlock => {
            entity_data_flag::AVOIDING_BLOCK
        }
        lodatium::plugin::player::BedrockStatusFlag::FacingTargetToRangeAttack => {
            entity_data_flag::FACING_TARGET_TO_RANGE_ATTACK
        }
        lodatium::plugin::player::BedrockStatusFlag::HiddenWhenInvisible => {
            entity_data_flag::HIDDEN_WHEN_INVISIBLE
        }
        lodatium::plugin::player::BedrockStatusFlag::InUi => entity_data_flag::IN_UI,
        lodatium::plugin::player::BedrockStatusFlag::Stalking => entity_data_flag::STALKING,
        lodatium::plugin::player::BedrockStatusFlag::Emoting => entity_data_flag::EMOTING,
        lodatium::plugin::player::BedrockStatusFlag::Celebrating => entity_data_flag::CELEBRATING,
        lodatium::plugin::player::BedrockStatusFlag::Admiring => entity_data_flag::ADMIRING,
        lodatium::plugin::player::BedrockStatusFlag::CelebratingSpecial => {
            entity_data_flag::CELEBRATING_SPECIAL
        }
        lodatium::plugin::player::BedrockStatusFlag::OutOfControl => {
            entity_data_flag::OUT_OF_CONTROL
        }
        lodatium::plugin::player::BedrockStatusFlag::RamAttack => entity_data_flag::RAM_ATTACK,
        lodatium::plugin::player::BedrockStatusFlag::PlayingDead => entity_data_flag::PLAYING_DEAD,
        lodatium::plugin::player::BedrockStatusFlag::InAscendingBlock => {
            entity_data_flag::IN_ASCENDING_BLOCK
        }
        lodatium::plugin::player::BedrockStatusFlag::OverDescendingBlock => {
            entity_data_flag::OVER_DESCENDING_BLOCK
        }
        lodatium::plugin::player::BedrockStatusFlag::Croaking => entity_data_flag::CROAKING,
        lodatium::plugin::player::BedrockStatusFlag::DigestMob => entity_data_flag::DIGEST_MOB,
        lodatium::plugin::player::BedrockStatusFlag::JumpGoal => entity_data_flag::JUMP_GOAL,
        lodatium::plugin::player::BedrockStatusFlag::Emerging => entity_data_flag::EMERGING,
        lodatium::plugin::player::BedrockStatusFlag::Sniffing => entity_data_flag::SNIFFING,
        lodatium::plugin::player::BedrockStatusFlag::Digging => entity_data_flag::DIGGING,
        lodatium::plugin::player::BedrockStatusFlag::SonicBoom => entity_data_flag::SONIC_BOOM,
        lodatium::plugin::player::BedrockStatusFlag::HasDashTimeout => {
            entity_data_flag::HAS_DASH_TIMEOUT
        }
        lodatium::plugin::player::BedrockStatusFlag::PushTowardsClosestSpace => {
            entity_data_flag::PUSH_TOWARDS_CLOSEST_SPACE
        }
        lodatium::plugin::player::BedrockStatusFlag::Scenting => entity_data_flag::SCENTING,
        lodatium::plugin::player::BedrockStatusFlag::Rising => entity_data_flag::RISING,
        lodatium::plugin::player::BedrockStatusFlag::FeelingHappy => {
            entity_data_flag::FEELING_HAPPY
        }
        lodatium::plugin::player::BedrockStatusFlag::Searching => entity_data_flag::SEARCHING,
        lodatium::plugin::player::BedrockStatusFlag::Crawling => entity_data_flag::CRAWLING,
        lodatium::plugin::player::BedrockStatusFlag::BodyRotationBlocked => {
            entity_data_flag::BODY_ROTATION_BLOCKED
        }
        lodatium::plugin::player::BedrockStatusFlag::RenderWhenInvisible => {
            entity_data_flag::RENDER_WHEN_INVISIBLE
        }
        lodatium::plugin::player::BedrockStatusFlag::BodyRotationAxisAligned => {
            entity_data_flag::BODY_ROTATION_AXIS_ALIGNED
        }
        lodatium::plugin::player::BedrockStatusFlag::Collidable => entity_data_flag::COLLIDABLE,
        lodatium::plugin::player::BedrockStatusFlag::WasdAirControlled => {
            entity_data_flag::WASD_AIR_CONTROLLED
        }
        lodatium::plugin::player::BedrockStatusFlag::DoesServerAuthOnlyDismount => {
            entity_data_flag::DOES_SERVER_AUTH_ONLY_DISMOUNT
        }
        lodatium::plugin::player::BedrockStatusFlag::BodyRotationAlwaysFollowsHead => {
            entity_data_flag::BODY_ROTATION_ALWAYS_FOLLOWS_HEAD
        }
        lodatium::plugin::player::BedrockStatusFlag::CanUseVerticalMovementAction => {
            entity_data_flag::CAN_USE_VERTICAL_MOVEMENT_ACTION
        }
        lodatium::plugin::player::BedrockStatusFlag::RotationLockedToVehicle => {
            entity_data_flag::ROTATION_LOCKED_TO_VEHICLE
        }
    }
}

pub(crate) fn text_component_from_resource(
    state: &PluginHostState,
    text: &Resource<lodatium::plugin::text::TextComponent>,
) -> lodatium_util::text::TextComponent {
    state
        .get(text)
        .expect("invalid text-component resource handle")
        .clone()
}

pub(crate) const fn to_wit_permission_level(
    level: PermissionLvl,
) -> lodatium::plugin::permission::PermissionLevel {
    match level {
        PermissionLvl::Zero => lodatium::plugin::permission::PermissionLevel::Zero,
        PermissionLvl::One => lodatium::plugin::permission::PermissionLevel::One,
        PermissionLvl::Two => lodatium::plugin::permission::PermissionLevel::Two,
        PermissionLvl::Three => lodatium::plugin::permission::PermissionLevel::Three,
        PermissionLvl::Four => lodatium::plugin::permission::PermissionLevel::Four,
    }
}

pub(crate) const fn from_wit_permission_level(
    level: lodatium::plugin::permission::PermissionLevel,
) -> PermissionLvl {
    match level {
        lodatium::plugin::permission::PermissionLevel::Zero => PermissionLvl::Zero,
        lodatium::plugin::permission::PermissionLevel::One => PermissionLvl::One,
        lodatium::plugin::permission::PermissionLevel::Two => PermissionLvl::Two,
        lodatium::plugin::permission::PermissionLevel::Three => PermissionLvl::Three,
        lodatium::plugin::permission::PermissionLevel::Four => PermissionLvl::Four,
    }
}

pub(crate) fn parse_ban_expiry(
    expires_at_utc: Option<String>,
    duration_seconds: Option<u64>,
) -> Option<time::OffsetDateTime> {
    if let Some(dur) = duration_seconds {
        let seconds = i64::try_from(dur).unwrap_or(i64::MAX);
        return Some(time::OffsetDateTime::now_utc() + time::Duration::seconds(seconds));
    }
    if let Some(s) = expires_at_utc {
        if s.eq_ignore_ascii_case("forever") || s.is_empty() {
            return None;
        }
        if let Ok(parsed) =
            time::OffsetDateTime::parse(&s, &time::format_description::well_known::Rfc3339)
        {
            return Some(parsed);
        }
        if let Ok(parsed) = time::OffsetDateTime::parse(
            &s,
            time::macros::format_description!(
                "[year]-[month]-[day] [hour]:[minute]:[second][offset_hour sign:mandatory]:[offset_minute]"
            ),
        ) {
            return Some(parsed);
        }
    }
    None
}

#[allow(clippy::too_many_lines)]
const fn from_wasm_bedrock_disconnect_reason(
    reason: lodatium::plugin::player::BedrockDisconnectReason,
) -> DisconnectReason {
    match reason {
        lodatium::plugin::player::BedrockDisconnectReason::Unknown => DisconnectReason::Unknown,
        lodatium::plugin::player::BedrockDisconnectReason::CantConnectNoInternet => {
            DisconnectReason::CantConnectNoInternet
        }
        lodatium::plugin::player::BedrockDisconnectReason::NoPermissions => {
            DisconnectReason::NoPermissions
        }
        lodatium::plugin::player::BedrockDisconnectReason::UnrecoverableError => {
            DisconnectReason::UnrecoverableError
        }
        lodatium::plugin::player::BedrockDisconnectReason::ThirdPartyBlocked => {
            DisconnectReason::ThirdPartyBlocked
        }
        lodatium::plugin::player::BedrockDisconnectReason::ThirdPartyNoInternet => {
            DisconnectReason::ThirdPartyNoInternet
        }
        lodatium::plugin::player::BedrockDisconnectReason::ThirdPartyBadIp => {
            DisconnectReason::ThirdPartyBadIP
        }
        lodatium::plugin::player::BedrockDisconnectReason::ThirdPartyNoServerOrServerLocked => {
            DisconnectReason::ThirdPartyNoServerOrServerLocked
        }
        lodatium::plugin::player::BedrockDisconnectReason::VersionMismatch => {
            DisconnectReason::VersionMismatch
        }
        lodatium::plugin::player::BedrockDisconnectReason::SkinIssue => DisconnectReason::SkinIssue,
        lodatium::plugin::player::BedrockDisconnectReason::InviteSessionNotFound => {
            DisconnectReason::InviteSessionNotFound
        }
        lodatium::plugin::player::BedrockDisconnectReason::EduLevelSettingsMissing => {
            DisconnectReason::EduLevelSettingsMissing
        }
        lodatium::plugin::player::BedrockDisconnectReason::LocalServerNotFound => {
            DisconnectReason::LocalServerNotFound
        }
        lodatium::plugin::player::BedrockDisconnectReason::LegacyDisconnect => {
            DisconnectReason::LegacyDisconnect
        }
        lodatium::plugin::player::BedrockDisconnectReason::UserLeaveGameAttempted => {
            DisconnectReason::UserLeaveGameAttempted
        }
        lodatium::plugin::player::BedrockDisconnectReason::PlatformLockedSkinsError => {
            DisconnectReason::PlatformLockedSkinsError
        }
        lodatium::plugin::player::BedrockDisconnectReason::RealmsWorldUnassigned => {
            DisconnectReason::RealmsWorldUnassigned
        }
        lodatium::plugin::player::BedrockDisconnectReason::RealmsServerCantConnect => {
            DisconnectReason::RealmsServerCantConnect
        }
        lodatium::plugin::player::BedrockDisconnectReason::RealmsServerHidden => {
            DisconnectReason::RealmsServerHidden
        }
        lodatium::plugin::player::BedrockDisconnectReason::RealmsServerDisabledBeta => {
            DisconnectReason::RealmsServerDisabledBeta
        }
        lodatium::plugin::player::BedrockDisconnectReason::RealmsServerDisabled => {
            DisconnectReason::RealmsServerDisabled
        }
        lodatium::plugin::player::BedrockDisconnectReason::CrossPlatformDisabled => {
            DisconnectReason::CrossPlatformDisabled
        }
        lodatium::plugin::player::BedrockDisconnectReason::CantConnect => {
            DisconnectReason::CantConnect
        }
        lodatium::plugin::player::BedrockDisconnectReason::SessionNotFound => {
            DisconnectReason::SessionNotFound
        }
        lodatium::plugin::player::BedrockDisconnectReason::ClientSettingsIncompatibleWithServer => {
            DisconnectReason::ClientSettingsIncompatibleWithServer
        }
        lodatium::plugin::player::BedrockDisconnectReason::ServerFull => {
            DisconnectReason::ServerFull
        }
        lodatium::plugin::player::BedrockDisconnectReason::InvalidPlatformSkin => {
            DisconnectReason::InvalidPlatformSkin
        }
        lodatium::plugin::player::BedrockDisconnectReason::EditionVersionMismatch => {
            DisconnectReason::EditionVersionMismatch
        }
        lodatium::plugin::player::BedrockDisconnectReason::EditionMismatch => {
            DisconnectReason::EditionMismatch
        }
        lodatium::plugin::player::BedrockDisconnectReason::LevelNewerThanExeVersion => {
            DisconnectReason::LevelNewerThanExeVersion
        }
        lodatium::plugin::player::BedrockDisconnectReason::NoFailOccurred => {
            DisconnectReason::NoFailOccurred
        }
        lodatium::plugin::player::BedrockDisconnectReason::BannedSkin => {
            DisconnectReason::BannedSkin
        }
        lodatium::plugin::player::BedrockDisconnectReason::Timeout => DisconnectReason::Timeout,
        lodatium::plugin::player::BedrockDisconnectReason::ServerNotFound => {
            DisconnectReason::ServerNotFound
        }
        lodatium::plugin::player::BedrockDisconnectReason::OutdatedServer => {
            DisconnectReason::OutdatedServer
        }
        lodatium::plugin::player::BedrockDisconnectReason::OutdatedClient => {
            DisconnectReason::OutdatedClient
        }
        lodatium::plugin::player::BedrockDisconnectReason::NoPremiumPlatform => {
            DisconnectReason::NoPremiumPlatform
        }
        lodatium::plugin::player::BedrockDisconnectReason::MultiplayerDisabled => {
            DisconnectReason::MultiplayerDisabled
        }
        lodatium::plugin::player::BedrockDisconnectReason::NoWifi => DisconnectReason::NoWiFi,
        lodatium::plugin::player::BedrockDisconnectReason::WorldCorruption => {
            DisconnectReason::WorldCorruption
        }
        lodatium::plugin::player::BedrockDisconnectReason::NoReason => DisconnectReason::NoReason,
        lodatium::plugin::player::BedrockDisconnectReason::Disconnected => {
            DisconnectReason::Disconnected
        }
        lodatium::plugin::player::BedrockDisconnectReason::InvalidPlayer => {
            DisconnectReason::InvalidPlayer
        }
        lodatium::plugin::player::BedrockDisconnectReason::LoggedInOtherLocation => {
            DisconnectReason::LoggedInOtherLocation
        }
        lodatium::plugin::player::BedrockDisconnectReason::ServerIdConflict => {
            DisconnectReason::ServerIdConflict
        }
        lodatium::plugin::player::BedrockDisconnectReason::NotAllowed => {
            DisconnectReason::NotAllowed
        }
        lodatium::plugin::player::BedrockDisconnectReason::NotAuthenticated => {
            DisconnectReason::NotAuthenticated
        }
        lodatium::plugin::player::BedrockDisconnectReason::InvalidTenant => {
            DisconnectReason::InvalidTenant
        }
        lodatium::plugin::player::BedrockDisconnectReason::UnknownPacket => {
            DisconnectReason::UnknownPacket
        }
        lodatium::plugin::player::BedrockDisconnectReason::UnexpectedPacket => {
            DisconnectReason::UnexpectedPacket
        }
        lodatium::plugin::player::BedrockDisconnectReason::InvalidCommandRequestPacket => {
            DisconnectReason::InvalidCommandRequestPacket
        }
        lodatium::plugin::player::BedrockDisconnectReason::HostSuspended => {
            DisconnectReason::HostSuspended
        }
        lodatium::plugin::player::BedrockDisconnectReason::LoginPacketNoRequest => {
            DisconnectReason::LoginPacketNoRequest
        }
        lodatium::plugin::player::BedrockDisconnectReason::LoginPacketNoCert => {
            DisconnectReason::LoginPacketNoCert
        }
        lodatium::plugin::player::BedrockDisconnectReason::MissingClient => {
            DisconnectReason::MissingClient
        }
        lodatium::plugin::player::BedrockDisconnectReason::Kicked => DisconnectReason::Kicked,
        lodatium::plugin::player::BedrockDisconnectReason::KickedForExploit => {
            DisconnectReason::KickedForExploit
        }
        lodatium::plugin::player::BedrockDisconnectReason::KickedForIdle => {
            DisconnectReason::KickedForIdle
        }
        lodatium::plugin::player::BedrockDisconnectReason::ResourcePackProblem => {
            DisconnectReason::ResourcePackProblem
        }
        lodatium::plugin::player::BedrockDisconnectReason::IncompatiblePack => {
            DisconnectReason::IncompatiblePack
        }
        lodatium::plugin::player::BedrockDisconnectReason::OutOfStorage => {
            DisconnectReason::OutOfStorage
        }
        lodatium::plugin::player::BedrockDisconnectReason::InvalidLevel => {
            DisconnectReason::InvalidLevel
        }
        lodatium::plugin::player::BedrockDisconnectReason::DisconnectPacket => {
            DisconnectReason::DisconnectPacket
        }
        lodatium::plugin::player::BedrockDisconnectReason::BlockMismatch => {
            DisconnectReason::BlockMismatch
        }
        lodatium::plugin::player::BedrockDisconnectReason::InvalidHeights => {
            DisconnectReason::InvalidHeights
        }
        lodatium::plugin::player::BedrockDisconnectReason::InvalidWidths => {
            DisconnectReason::InvalidWidths
        }
        lodatium::plugin::player::BedrockDisconnectReason::ConnectionLost => {
            DisconnectReason::ConnectionLost
        }
        lodatium::plugin::player::BedrockDisconnectReason::ZombieConnection => {
            DisconnectReason::ZombieConnection
        }
        lodatium::plugin::player::BedrockDisconnectReason::Shutdown => DisconnectReason::Shutdown,
        lodatium::plugin::player::BedrockDisconnectReason::ReasonNotSet => {
            DisconnectReason::ReasonNotSet
        }
        lodatium::plugin::player::BedrockDisconnectReason::LoadingStateTimeout => {
            DisconnectReason::LoadingStateTimeout
        }
        lodatium::plugin::player::BedrockDisconnectReason::ResourcePackLoadingFailed => {
            DisconnectReason::ResourcePackLoadingFailed
        }
        lodatium::plugin::player::BedrockDisconnectReason::SearchingForSessionLoadingScreenFailed => {
            DisconnectReason::SearchingForSessionLoadingScreenFailed
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetProtocolVersion => {
            DisconnectReason::NetherNetProtocolVersion
        }
        lodatium::plugin::player::BedrockDisconnectReason::SubsystemStatusError => {
            DisconnectReason::SubsystemStatusError
        }
        lodatium::plugin::player::BedrockDisconnectReason::EmptyAuthFromDiscovery => {
            DisconnectReason::EmptyAuthFromDiscovery
        }
        lodatium::plugin::player::BedrockDisconnectReason::EmptyUrlFromDiscovery => {
            DisconnectReason::EmptyUrlFromDiscovery
        }
        lodatium::plugin::player::BedrockDisconnectReason::ExpiredAuthFromDiscovery => {
            DisconnectReason::ExpiredAuthFromDiscovery
        }
        lodatium::plugin::player::BedrockDisconnectReason::UnknownSignalServiceSignInFailure => {
            DisconnectReason::UnknownSignalServiceSignInFailure
        }
        lodatium::plugin::player::BedrockDisconnectReason::XblJoinLobbyFailure => {
            DisconnectReason::XBLJoinLobbyFailure
        }
        lodatium::plugin::player::BedrockDisconnectReason::UnspecifiedClientInstanceDisconnection => {
            DisconnectReason::UnspecifiedClientInstanceDisconnection
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetSessionNotFound => {
            DisconnectReason::NetherNetSessionNotFound
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetCreatePeerConnection => {
            DisconnectReason::NetherNetCreatePeerConnection
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetIce => {
            DisconnectReason::NetherNetICE
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetConnectRequest => {
            DisconnectReason::NetherNetConnectRequest
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetConnectResponse => {
            DisconnectReason::NetherNetConnectResponse
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetNegotiationTimeout => {
            DisconnectReason::NetherNetNegotiationTimeout
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetInactivityTimeout => {
            DisconnectReason::NetherNetInactivityTimeout
        }
        lodatium::plugin::player::BedrockDisconnectReason::StaleConnectionBeingReplaced => {
            DisconnectReason::StaleConnectionBeingReplaced
        }
        lodatium::plugin::player::BedrockDisconnectReason::RealmsSessionNotFound => {
            DisconnectReason::RealmsSessionNotFound
        }
        lodatium::plugin::player::BedrockDisconnectReason::BadPacket => DisconnectReason::BadPacket,
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetFailedToCreateOffer => {
            DisconnectReason::NetherNetFailedToCreateOffer
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetFailedToCreateAnswer => {
            DisconnectReason::NetherNetFailedToCreateAnswer
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetFailedToSetLocalDescription => {
            DisconnectReason::NetherNetFailedToSetLocalDescription
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetFailedToSetRemoteDescription => {
            DisconnectReason::NetherNetFailedToSetRemoteDescription
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetNegotiationTimeoutWaitingForResponse => {
            DisconnectReason::NetherNetNegotiationTimeoutWaitingForResponse
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetNegotiationTimeoutWaitingForAccept => {
            DisconnectReason::NetherNetNegotiationTimeoutWaitingForAccept
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetIncomingConnectionIgnored => {
            DisconnectReason::NetherNetIncomingConnectionIgnored
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetSignalingParsingFailure => {
            DisconnectReason::NetherNetSignalingParsingFailure
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetSignalingUnknownError => {
            DisconnectReason::NetherNetSignalingUnknownError
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetSignalingUnicastDeliveryFailed => {
            DisconnectReason::NetherNetSignalingUnicastDeliveryFailed
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetSignalingBroadcastDeliveryFailed => {
            DisconnectReason::NetherNetSignalingBroadcastDeliveryFailed
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetSignalingGenericDeliveryFailed => {
            DisconnectReason::NetherNetSignalingGenericDeliveryFailed
        }
        lodatium::plugin::player::BedrockDisconnectReason::EditorMismatchEditorWorld => {
            DisconnectReason::EditorMismatchEditorWorld
        }
        lodatium::plugin::player::BedrockDisconnectReason::EditorMismatchVanillaWorld => {
            DisconnectReason::EditorMismatchVanillaWorld
        }
        lodatium::plugin::player::BedrockDisconnectReason::WorldTransferNotPrimaryClient => {
            DisconnectReason::WorldTransferNotPrimaryClient
        }
        lodatium::plugin::player::BedrockDisconnectReason::RequestServerShutdown => {
            DisconnectReason::RequestServerShutdown
        }
        lodatium::plugin::player::BedrockDisconnectReason::ClientGameSetupCancelled => {
            DisconnectReason::ClientGameSetupCancelled
        }
        lodatium::plugin::player::BedrockDisconnectReason::ClientGameSetupFailed => {
            DisconnectReason::ClientGameSetupFailed
        }
        lodatium::plugin::player::BedrockDisconnectReason::NoVenue => DisconnectReason::NoVenue,
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetSignalingSigninFailed => {
            DisconnectReason::NetherNetSignalingSigninFailed
        }
        lodatium::plugin::player::BedrockDisconnectReason::SessionAccessDenied => {
            DisconnectReason::SessionAccessDenied
        }
        lodatium::plugin::player::BedrockDisconnectReason::ServiceSigninIssue => {
            DisconnectReason::ServiceSigninIssue
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetNoSignalingChannel => {
            DisconnectReason::NetherNetNoSignalingChannel
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetNotLoggedIn => {
            DisconnectReason::NetherNetNotLoggedIn
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetClientSignalingError => {
            DisconnectReason::NetherNetClientSignalingError
        }
        lodatium::plugin::player::BedrockDisconnectReason::SubClientLoginDisabled => {
            DisconnectReason::SubClientLoginDisabled
        }
        lodatium::plugin::player::BedrockDisconnectReason::DeepLinkTryingToOpenDemoWorldWhileSignedIn => {
            DisconnectReason::DeepLinkTryingToOpenDemoWorldWhileSignedIn
        }
        lodatium::plugin::player::BedrockDisconnectReason::AsyncJoinTaskDenied => {
            DisconnectReason::AsyncJoinTaskDenied
        }
        lodatium::plugin::player::BedrockDisconnectReason::RealmsTimelineRequired => {
            DisconnectReason::RealmsTimelineRequired
        }
        lodatium::plugin::player::BedrockDisconnectReason::GuestWithoutHost => {
            DisconnectReason::GuestWithoutHost
        }
        lodatium::plugin::player::BedrockDisconnectReason::FailedToJoinExperience => {
            DisconnectReason::FailedToJoinExperience
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetDataChannelClosed => {
            DisconnectReason::NetherNetDataChannelClosed
        }
        lodatium::plugin::player::BedrockDisconnectReason::DiscoveryEnvironmentMismatch => {
            DisconnectReason::DiscoveryEnvironmentMismatch
        }
        lodatium::plugin::player::BedrockDisconnectReason::HostWithoutKeys => {
            DisconnectReason::HostWithoutKeys
        }
        lodatium::plugin::player::BedrockDisconnectReason::HostSignedOut => {
            DisconnectReason::HostSignedOut
        }
        lodatium::plugin::player::BedrockDisconnectReason::ScriptWatchdogException => {
            DisconnectReason::ScriptWatchdogException
        }
        lodatium::plugin::player::BedrockDisconnectReason::ScriptMemoryLimitExceeded => {
            DisconnectReason::ScriptMemoryLimitExceeded
        }
        lodatium::plugin::player::BedrockDisconnectReason::StorageLowDuringGameplay => {
            DisconnectReason::StorageLowDuringGameplay
        }
        lodatium::plugin::player::BedrockDisconnectReason::StorageFullDuringGameplay => {
            DisconnectReason::StorageFullDuringGameplay
        }
        lodatium::plugin::player::BedrockDisconnectReason::LevelStorageCorruption => {
            DisconnectReason::LevelStorageCorruption
        }
        lodatium::plugin::player::BedrockDisconnectReason::EditionMismatchVanillaToEdu => {
            DisconnectReason::EditionMismatchVanillaToEdu
        }
        lodatium::plugin::player::BedrockDisconnectReason::EditionMismatchEduToVanilla => {
            DisconnectReason::EditionMismatchEduToVanilla
        }
        lodatium::plugin::player::BedrockDisconnectReason::EditorMismatchEditorToVanilla => {
            DisconnectReason::EditorMismatchEditorToVanilla
        }
        lodatium::plugin::player::BedrockDisconnectReason::EditorMismatchVanillaToEditor => {
            DisconnectReason::EditorMismatchVanillaToEditor
        }
        lodatium::plugin::player::BedrockDisconnectReason::DenyListed => {
            DisconnectReason::DenyListed
        }
        lodatium::plugin::player::BedrockDisconnectReason::NonceMissing => {
            DisconnectReason::NonceMissing
        }
        lodatium::plugin::player::BedrockDisconnectReason::NonceNotFound => {
            DisconnectReason::NonceNotFound
        }
        lodatium::plugin::player::BedrockDisconnectReason::NonceExpired => {
            DisconnectReason::NonceExpired
        }
        lodatium::plugin::player::BedrockDisconnectReason::NonceNotValid => {
            DisconnectReason::NonceNotValid
        }
        lodatium::plugin::player::BedrockDisconnectReason::HostDisconnected => {
            DisconnectReason::HostDisconnected
        }
        lodatium::plugin::player::BedrockDisconnectReason::EditorJoinIntentPolicyFailure => {
            DisconnectReason::EditorJoinIntentPolicyFailure
        }
        lodatium::plugin::player::BedrockDisconnectReason::NetherNetIdentityNotAllowed => {
            DisconnectReason::NetherNetIdentityNotAllowed
        }
        lodatium::plugin::player::BedrockDisconnectReason::InvalidName => {
            DisconnectReason::InvalidName
        }
        lodatium::plugin::player::BedrockDisconnectReason::ExpiredToken => {
            DisconnectReason::ExpiredToken
        }
        lodatium::plugin::player::BedrockDisconnectReason::HostAcceptsNoTypeOfAuth => {
            DisconnectReason::HostAcceptsNoTypeOfAuth
        }
        lodatium::plugin::player::BedrockDisconnectReason::NotAuthenticatedFastFail => {
            DisconnectReason::NotAuthenticatedFastFail
        }
        lodatium::plugin::player::BedrockDisconnectReason::EditorNotAllowed => {
            DisconnectReason::EditorNotAllowed
        }
    }
}

impl lodatium::plugin::player::Host for PluginHostState {
    fn get_nearby_players(
        &mut self,
        world: Resource<lodatium::plugin::world::World>,
        center: crate::lodatium::plugin::common::Position,
        radius: f64,
    ) -> wasmtime::Result<Vec<Resource<lodatium::plugin::player::Player>>> {
        let world = self.take(world)?;
        let radius = radius.clamp(0.0, MAX_SEARCH_RADIUS);

        world
            .get_nearby_players(from_wasm_position(center), radius)
            .into_iter()
            .map(|player| self.add(player))
            .collect()
    }

    fn get_tracking_players(
        &mut self,
        entity: Resource<crate::lodatium::plugin::world::Entity>,
    ) -> wasmtime::Result<Vec<Resource<lodatium::plugin::player::Player>>> {
        let entity = self.take(entity)?;
        let entity = entity.get_entity();
        let world = entity.world.load_full();
        let Some(tracked) = world.entity_tracker.get_tracked_entity(entity.entity_id) else {
            return Ok(Vec::new());
        };

        world
            .players
            .load()
            .iter()
            .filter(|player| tracked.is_seen_by(&player.gameprofile.id))
            .map(|player| self.add(player.clone()))
            .collect()
    }

    fn get_inventory_viewers(
        &mut self,
        inventory: Resource<crate::lodatium::plugin::inventory::Inventory>,
    ) -> wasmtime::Result<Vec<Resource<lodatium::plugin::player::Player>>> {
        let target: Arc<dyn Inventory> = match self.take(inventory)? {
            InventoryProvider::Generic(inventory) => inventory,
            InventoryProvider::PlayerEnderChest(owner) => owner.ender_chest_inventory().clone(),
            // Every screen shows its viewer's own slots, and nobody can open another player's.
            InventoryProvider::PlayerMain(_) => return Ok(Vec::new()),
        };

        let mut viewers = Vec::new();
        for player in self.require_server()?.get_all_players() {
            let handler = player.current_screen_handler.lock_ignore_poison().clone();
            let shows_target = handler
                .lock_ignore_poison()
                .get_behaviour()
                .slots
                .iter()
                .any(|slot| {
                    std::ptr::addr_eq(Arc::as_ptr(&slot.get_inventory()), Arc::as_ptr(&target))
                });
            if shows_target {
                viewers.push(player);
            }
        }

        viewers.into_iter().map(|player| self.add(player)).collect()
    }

    fn get_world_players(
        &mut self,
        world: Resource<lodatium::plugin::world::World>,
    ) -> wasmtime::Result<Vec<Resource<lodatium::plugin::player::Player>>> {
        let world = self.take(world)?;

        let mut players = Vec::new();
        for player in world.players.load().iter() {
            players.push(self.add(player.clone())?);
        }

        Ok(players)
    }
}
use crate::events::from_wasm_hand;
use lodatium_inventory::Clearable;
use lodatium_inventory::Inventory;
use lodatium_inventory::generic_container_screen_handler::GenericContainerScreenHandler;
use lodatium_inventory::player::ender_chest_inventory::EnderChestInventory;
use lodatium_protocol::codec::item_stack_seralizer::ItemStackSerializer;
use lodatium_protocol::java::client::play::CSetContainerSlot;

use crate::lodatium::plugin::item_stack::ItemStack as WitHostItemStack;

impl lodatium::plugin::player::HostPlayer for PluginHostState {
    fn get_inventory(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<Resource<crate::lodatium::plugin::inventory::PlayerInventory>> {
        self.add(self.get(&player)?.clone())
    }

    fn get_ender_chest(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<Resource<crate::lodatium::plugin::inventory::Inventory>> {
        self.add(crate::state::InventoryProvider::PlayerEnderChest(
            self.get(&player)?.clone(),
        ))
    }

    fn get_inventory_item(
        &mut self,
        player: Resource<Player>,
        slot: u8,
    ) -> wasmtime::Result<Option<Resource<WitHostItemStack>>> {
        let player = self.get(&player)?;
        let stack = player.inventory().get_stack(slot as usize);
        if stack.is_empty() {
            Ok(None)
        } else {
            Ok(Some(self.add(Arc::new(tokio::sync::Mutex::new(stack)))?))
        }
    }

    fn get_ender_chest_item(
        &mut self,
        player: Resource<Player>,
        slot: u8,
    ) -> wasmtime::Result<Option<Resource<WitHostItemStack>>> {
        let player = self.get(&player)?;
        let ec = player.ender_chest_inventory();
        let stack = ec.get_stack(slot as usize);
        if stack.is_empty() {
            Ok(None)
        } else {
            Ok(Some(self.add(Arc::new(tokio::sync::Mutex::new(stack)))?))
        }
    }

    fn get_item_in_hand(
        &mut self,
        player: Resource<Player>,
        hand: lodatium::plugin::common::Hand,
    ) -> wasmtime::Result<Option<Resource<WitHostItemStack>>> {
        let player = self.get(&player)?;
        let hand = from_wasm_hand(hand);
        let stack = player.inventory().get_stack_in_hand(hand);
        if stack.is_empty() {
            Ok(None)
        } else {
            Ok(Some(self.add(Arc::new(tokio::sync::Mutex::new(stack)))?))
        }
    }

    fn as_entity(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<Resource<lodatium::plugin::world::Entity>> {
        self.add(self.get(&player)?.clone() as _)
    }

    fn get_id(&mut self, player: Resource<Player>) -> wasmtime::Result<Uuid> {
        let player = self.get(&player)?;
        Ok(Uuid::to_wit(&player.gameprofile.id))
    }

    fn get_name(&mut self, player: Resource<Player>) -> wasmtime::Result<String> {
        let player = self.get(&player)?;
        Ok(player.gameprofile.name.clone())
    }

    fn get_position(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<lodatium::plugin::common::Position> {
        let player = self.get(&player)?;
        Ok(to_wasm_position(player.position()))
    }

    fn get_yaw(&mut self, player: Resource<Player>) -> wasmtime::Result<f32> {
        let player = self.get(&player)?;
        Ok(player.get_entity().yaw.load())
    }

    fn get_pitch(&mut self, player: Resource<Player>) -> wasmtime::Result<f32> {
        let player = self.get(&player)?;
        Ok(player.get_entity().pitch.load())
    }

    fn get_world(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<Resource<lodatium::plugin::world::World>> {
        let player = self.get(&player)?;
        let world = player.world();
        self.add(world)
            .map_err(|_| wasmtime::Error::msg("failed to add world resource"))
    }

    fn get_gamemode(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<lodatium::plugin::common::GameMode> {
        let player = self.get(&player)?;
        Ok(to_wasm_game_mode(player.gamemode.load()))
    }

    fn get_locale(&mut self, player: Resource<Player>) -> wasmtime::Result<String> {
        let player = self.get(&player)?;
        Ok(player.config.load().locale.clone())
    }

    fn get_ping(&mut self, player: Resource<Player>) -> wasmtime::Result<u32> {
        let player = self.get(&player)?;
        Ok(player.ping.load(Ordering::Relaxed))
    }

    fn get_permission_level(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<lodatium::plugin::permission::PermissionLevel> {
        let player = self.get(&player)?;
        Ok(to_wit_permission_level(player.permission_lvl.load()))
    }

    fn set_permission(
        &mut self,
        player: Resource<Player>,
        node: String,
        value: bool,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let server = self.require_server()?;

        server
            .permission_manager
            .set_permission(player.gameprofile.id, node, value);

        Ok(())
    }

    fn unset_permission(&mut self, player: Resource<Player>, node: String) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let server = self.require_server()?;

        server
            .permission_manager
            .unset_permission(&player.gameprofile.id, &node);

        Ok(())
    }

    fn has_permission_set(
        &mut self,
        player: Resource<Player>,
        node: String,
    ) -> wasmtime::Result<Option<bool>> {
        let player = self.get(&player)?;
        let server = self.require_server()?;

        Ok(server
            .permission_manager
            .has_permission_set(&player.gameprofile.id, &node))
    }

    fn get_display_name(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<Resource<lodatium::plugin::text::TextComponent>> {
        let player = self.get(&player)?;
        let display_name = player.get_display_name();
        self.add(display_name)
            .map_err(|_| wasmtime::Error::msg("failed to add text-component resource"))
    }

    fn set_display_name(
        &mut self,
        player: Resource<Player>,
        display_name: Resource<lodatium::plugin::text::TextComponent>,
    ) -> wasmtime::Result<()> {
        let display_name = self.take(display_name)?;
        let player = self.get(&player)?;
        player.set_display_name(Some(display_name));
        Ok(())
    }

    fn get_tab_list_name(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<Option<Resource<lodatium::plugin::text::TextComponent>>> {
        let player = self.get(&player)?;
        let tab_list_name = player.get_tab_list_name();
        tab_list_name.map_or_else(
            || Ok(None),
            |name| {
                self.add(name)
                    .map(Some)
                    .map_err(|_| wasmtime::Error::msg("failed to add text-component resource"))
            },
        )
    }

    fn set_tab_list_name(
        &mut self,
        player: Resource<Player>,
        name: Option<Resource<lodatium::plugin::text::TextComponent>>,
    ) -> wasmtime::Result<()> {
        let name = name.map(|n| self.take(n)).transpose()?;
        let player = self.get(&player)?;
        player.set_tab_list_name(name);
        Ok(())
    }

    fn send_system_message(
        &mut self,
        player: Resource<Player>,
        text: Resource<lodatium::plugin::text::TextComponent>,
        overlay: bool,
    ) -> wasmtime::Result<()> {
        let component = self.take(text)?;
        let player = self.get(&player)?;
        player.send_system_message_raw(&component, overlay);
        Ok(())
    }

    fn set_camera(
        &mut self,
        player: Resource<Player>,
        entity: Option<Resource<crate::lodatium::plugin::world::Entity>>,
    ) -> wasmtime::Result<()> {
        let entity = entity.map(|r| self.take(r)).transpose()?;
        let player = self.get(&player)?;
        if let Some(target) = entity {
            player.set_camera_entity_id(target.get_entity().entity_id);
        } else {
            player.reset_camera();
        }
        Ok(())
    }

    fn set_camera_entity_id(
        &mut self,
        player: Resource<Player>,
        entity_id: u32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_camera_entity_id(entity_id as i32);
        Ok(())
    }

    fn get_camera_entity_id(&mut self, player: Resource<Player>) -> wasmtime::Result<u32> {
        let player = self.get(&player)?;
        Ok(player.get_camera_entity_id() as u32)
    }

    fn reset_camera(&mut self, player: Resource<Player>) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.reset_camera();
        Ok(())
    }

    fn play_sound(
        &mut self,
        player: Resource<Player>,
        sound: lodatium::plugin::sounds::Sound,
        category: lodatium::plugin::sounds::SoundCategory,
        volume: f32,
        pitch: f32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let sound_data = super::world::from_wit_sound(sound)?;
        let internal_category = super::world::from_wit_sound_category(category);
        let pos = player.position();
        player.play_sound(
            sound_data as u16,
            internal_category,
            &pos,
            volume,
            pitch,
            rand::random::<i64>(),
        );
        Ok(())
    }

    fn play_sound_at(
        &mut self,
        player: Resource<Player>,
        pos: lodatium::plugin::common::Position,
        sound: lodatium::plugin::sounds::Sound,
        category: lodatium::plugin::sounds::SoundCategory,
        volume: f32,
        pitch: f32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let sound_data = super::world::from_wit_sound(sound)?;
        let internal_category = super::world::from_wit_sound_category(category);
        player.play_sound(
            sound_data as u16,
            internal_category,
            &lodatium_util::math::vector3::Vector3::new(pos.0, pos.1, pos.2),
            volume,
            pitch,
            rand::random::<i64>(),
        );
        Ok(())
    }

    fn stop_sound(
        &mut self,
        player: Resource<Player>,
        sound: Option<lodatium::plugin::sounds::Sound>,
        category: Option<lodatium::plugin::sounds::SoundCategory>,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let sound_rl = sound
            .map(super::world::from_wit_sound)
            .transpose()?
            .map(|s| s.to_name().into());
        let cat = category.map(super::world::from_wit_sound_category);
        player.stop_sound(sound_rl, cat);
        Ok(())
    }

    fn play_custom_sound(
        &mut self,
        player: Resource<Player>,
        sound_name: String,
        category: lodatium::plugin::sounds::SoundCategory,
        volume: f32,
        pitch: f32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let internal_category = super::world::from_wit_sound_category(category);
        let pos = player.position();
        player.play_custom_sound(&sound_name, internal_category, &pos, volume, pitch);
        Ok(())
    }

    fn play_custom_sound_at(
        &mut self,
        player: Resource<Player>,
        pos: lodatium::plugin::common::Position,
        sound_name: String,
        category: lodatium::plugin::sounds::SoundCategory,
        volume: f32,
        pitch: f32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let internal_category = super::world::from_wit_sound_category(category);
        player.play_custom_sound(
            &sound_name,
            internal_category,
            &lodatium_util::math::vector3::Vector3::new(pos.0, pos.1, pos.2),
            volume,
            pitch,
        );
        Ok(())
    }

    fn stop_custom_sound(
        &mut self,
        player: Resource<Player>,
        sound_name: Option<String>,
        category: Option<lodatium::plugin::sounds::SoundCategory>,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let sound_rl = sound_name
            .as_deref()
            .map(lodatium_util::resource_location::ResourceLocation::from);
        let cat = category.map(super::world::from_wit_sound_category);
        player.stop_sound(sound_rl, cat);
        Ok(())
    }

    fn stop_all_sounds(&mut self, player: Resource<Player>) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.stop_sound(None, None);
        Ok(())
    }

    fn spawn_particles(
        &mut self,
        player: Resource<Player>,
        particle: lodatium::plugin::particles::Particle,
        pos: lodatium::plugin::common::Position,
        count: u32,
        offset: lodatium::plugin::common::Position,
        max_speed: f32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let particle_data = lodatium_data::particle::Particle::from_id(particle as u16)
            .ok_or_else(|| {
                wasmtime::Error::msg(format!("Unknown particle ID: {}", particle as u16))
            })?;
        player.spawn_particles(
            particle_data,
            lodatium_util::math::vector3::Vector3::new(pos.0, pos.1, pos.2),
            count,
            lodatium_util::math::vector3::Vector3::new(
                offset.0 as f32,
                offset.1 as f32,
                offset.2 as f32,
            ),
            max_speed,
        );
        Ok(())
    }

    fn send_block_change(
        &mut self,
        player: Resource<Player>,
        pos: lodatium::plugin::common::BlockPos,
        block_id: u16,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.send_block_change(
            lodatium_util::math::position::BlockPos(lodatium_util::math::vector3::Vector3::new(
                pos.x, pos.y, pos.z,
            )),
            block_id,
        );
        Ok(())
    }

    fn reset_block_change(
        &mut self,
        player: Resource<Player>,
        pos: lodatium::plugin::common::BlockPos,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.reset_block_change(lodatium_util::math::position::BlockPos(
            lodatium_util::math::vector3::Vector3::new(pos.x, pos.y, pos.z),
        ));
        Ok(())
    }

    fn send_hurt_animation(&mut self, player: Resource<Player>, yaw: f32) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.send_hurt_animation(yaw);
        Ok(())
    }

    fn send_block_damage(
        &mut self,
        player: Resource<Player>,
        pos: lodatium::plugin::common::BlockPos,
        progress: f32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let stage = if (0.0..=1.0).contains(&progress) {
            (progress * 10.0).floor().clamp(0.0, 9.0) as i8
        } else {
            -1
        };
        let block_pos = lodatium_util::math::position::BlockPos(
            lodatium_util::math::vector3::Vector3::new(pos.x, pos.y, pos.z),
        );
        let packet = lodatium_protocol::java::client::play::CSetBlockDestroyStage::new(
            player.entity_id().into(),
            block_pos,
            stage,
        );
        player.try_send_client_packet(&packet);
        Ok(())
    }

    fn look_at(
        &mut self,
        player: Resource<Player>,
        target: lodatium::plugin::common::Position,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let target_vec = from_wasm_position(target);
        let packet = lodatium_protocol::java::client::play::CPlayerLookAt::at_position(
            lodatium_protocol::codec::var_int::VarInt(1),
            target_vec.x,
            target_vec.y,
            target_vec.z,
        );
        player.try_send_client_packet(&packet);
        Ok(())
    }

    fn add_custom_chat_completions(
        &mut self,
        player: Resource<Player>,
        completions: Vec<String>,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let str_refs: Vec<&str> = completions.iter().map(String::as_str).collect();
        let packet = lodatium_protocol::java::client::play::CCustomChatCompletions::new(
            lodatium_protocol::codec::var_int::VarInt(0),
            &str_refs,
        );
        player.try_send_client_packet(&packet);
        Ok(())
    }

    fn remove_custom_chat_completions(
        &mut self,
        player: Resource<Player>,
        completions: Vec<String>,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let str_refs: Vec<&str> = completions.iter().map(String::as_str).collect();
        let packet = lodatium_protocol::java::client::play::CCustomChatCompletions::new(
            lodatium_protocol::codec::var_int::VarInt(1),
            &str_refs,
        );
        player.try_send_client_packet(&packet);
        Ok(())
    }

    fn set_custom_chat_completions(
        &mut self,
        player: Resource<Player>,
        completions: Vec<String>,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let str_refs: Vec<&str> = completions.iter().map(String::as_str).collect();
        let packet = lodatium_protocol::java::client::play::CCustomChatCompletions::new(
            lodatium_protocol::codec::var_int::VarInt(2),
            &str_refs,
        );
        player.try_send_client_packet(&packet);
        Ok(())
    }

    fn open_book(
        &mut self,
        player: Resource<Player>,
        hand: lodatium::plugin::common::Hand,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let hand = match hand {
            lodatium::plugin::common::Hand::Right => lodatium_util::Hand::Right,
            lodatium::plugin::common::Hand::Left => lodatium_util::Hand::Left,
        };
        player.open_book(hand);
        Ok(())
    }

    fn open_sign_editor(
        &mut self,
        player: Resource<Player>,
        pos: lodatium::plugin::common::BlockPos,
        is_front_text: bool,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.open_sign_editor(
            lodatium_util::math::position::BlockPos(lodatium_util::math::vector3::Vector3::new(
                pos.x, pos.y, pos.z,
            )),
            is_front_text,
        );
        Ok(())
    }

    fn set_velocity(
        &mut self,
        player: Resource<Player>,
        velocity: lodatium::plugin::common::Position,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_velocity(lodatium_util::math::vector3::Vector3::new(
            velocity.0, velocity.1, velocity.2,
        ));
        Ok(())
    }

    fn apply_knockback(
        &mut self,
        player: Resource<Player>,
        strength: f64,
        x: f64,
        z: f64,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.apply_knockback(strength, x, z);
        Ok(())
    }

    fn is_sneaking(&mut self, player: Resource<Player>) -> wasmtime::Result<bool> {
        let player = self.get(&player)?;
        Ok(player.living_entity.entity.is_sneaking())
    }

    fn set_sneaking(&mut self, player: Resource<Player>, sneaking: bool) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.living_entity.entity.set_sneaking(sneaking);
        Ok(())
    }

    fn is_sprinting(&mut self, player: Resource<Player>) -> wasmtime::Result<bool> {
        let player = self.get(&player)?;
        Ok(player.living_entity.entity.is_sprinting())
    }

    fn set_sprinting(&mut self, player: Resource<Player>, sprinting: bool) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_sprinting(sprinting);
        Ok(())
    }

    fn is_on_ground(&mut self, player: Resource<Player>) -> wasmtime::Result<bool> {
        let player = self.get(&player)?;
        Ok(player
            .living_entity
            .entity
            .on_ground
            .load(Ordering::Relaxed))
    }

    fn is_sleeping(&mut self, player: Resource<Player>) -> wasmtime::Result<bool> {
        let player = self.get(&player)?;
        Ok(player.is_sleeping())
    }

    fn is_sleeping_ignored(&mut self, player: Resource<Player>) -> wasmtime::Result<bool> {
        let player = self.get(&player)?;
        Ok(player.sleeping_ignored.load(Ordering::Relaxed))
    }

    fn set_sleeping_ignored(
        &mut self,
        player: Resource<Player>,
        ignored: bool,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.sleeping_ignored.store(ignored, Ordering::Relaxed);
        player.world().update_sleeping_player_list();
        Ok(())
    }

    fn set_movement_locked(
        &mut self,
        player: Resource<Player>,
        locked: bool,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_movement_locked(locked);
        Ok(())
    }

    fn is_movement_locked(&mut self, player: Resource<Player>) -> wasmtime::Result<bool> {
        let player = self.get(&player)?;
        Ok(player.is_movement_locked())
    }

    fn set_freeze_ticks(&mut self, player: Resource<Player>, ticks: i32) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_freeze_ticks(ticks);
        Ok(())
    }

    fn get_freeze_ticks(&mut self, player: Resource<Player>) -> wasmtime::Result<i32> {
        let player = self.get(&player)?;
        Ok(player.get_freeze_ticks())
    }

    fn set_server_links(
        &mut self,
        player: Resource<Player>,
        links: Vec<lodatium::plugin::player::ServerLink>,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?.clone();
        let mut converted = Vec::new();
        for link in links {
            converted.push(from_wit_server_link(self, link)?);
        }
        let protocol_links: Vec<lodatium_protocol::Link<'_>> = converted
            .iter()
            .map(|(label, url)| lodatium_protocol::Link::new(label.clone(), url))
            .collect();
        player.set_server_links(&protocol_links);
        Ok(())
    }

    fn remove_effect(
        &mut self,
        player: Resource<Player>,
        effect: lodatium::plugin::status_effect::StatusEffectType,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let effect_type = super::status_effect::from_wasm_status_effect_type(effect);
        if let Some(status_effect) =
            lodatium_data::effect::StatusEffect::from_name(effect_type.to_name())
        {
            player.remove_effect(status_effect);
        }
        Ok(())
    }

    fn clear_effects(&mut self, player: Resource<Player>) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.remove_all_effects();
        Ok(())
    }

    fn has_effect(
        &mut self,
        player: Resource<Player>,
        effect: lodatium::plugin::status_effect::StatusEffectType,
    ) -> wasmtime::Result<bool> {
        let player = self.get(&player)?;
        let effect_type = super::status_effect::from_wasm_status_effect_type(effect);
        Ok(
            lodatium_data::effect::StatusEffect::from_name(effect_type.to_name())
                .is_some_and(|status_effect| player.has_effect(status_effect)),
        )
    }

    fn get_effect(
        &mut self,
        player: Resource<Player>,
        effect: lodatium::plugin::status_effect::StatusEffectType,
    ) -> wasmtime::Result<Option<lodatium::plugin::status_effect::StatusEffectInstance>> {
        let player = self.get(&player)?;
        let effect_type = super::status_effect::from_wasm_status_effect_type(effect);
        if let Some(status_effect) =
            lodatium_data::effect::StatusEffect::from_name(effect_type.to_name())
            && let Some(eff) = player.get_effect(status_effect)
        {
            return Ok(super::status_effect::to_wasm_status_effect_instance(&eff));
        }
        Ok(None)
    }

    fn get_active_effects(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<Vec<lodatium::plugin::status_effect::StatusEffectInstance>> {
        let player = self.get(&player)?;
        let effects = player.get_active_effects();
        let mut list = Vec::with_capacity(effects.len());
        for eff in &effects {
            if let Some(instance) = super::status_effect::to_wasm_status_effect_instance(eff) {
                list.push(instance);
            }
        }
        Ok(list)
    }

    fn get_post_effects(&mut self, player: Resource<Player>) -> wasmtime::Result<Vec<String>> {
        let player = self.get(&player)?;
        Ok(player.get_post_effects())
    }

    fn has_post_effect(
        &mut self,
        player: Resource<Player>,
        effect: String,
    ) -> wasmtime::Result<bool> {
        let player = self.get(&player)?;
        Ok(player.has_post_effect(&effect))
    }

    fn get_statistic(
        &mut self,
        player: Resource<Player>,
        category: WitStatisticCategory,
        stat_id: i32,
    ) -> wasmtime::Result<i32> {
        let player = self.get(&player)?;
        Ok(player.get_stat(from_wit_statistic_category(category), stat_id))
    }

    fn set_statistic(
        &mut self,
        player: Resource<Player>,
        category: WitStatisticCategory,
        stat_id: i32,
        value: i32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_stat(from_wit_statistic_category(category), stat_id, value);
        Ok(())
    }

    fn increment_statistic(
        &mut self,
        player: Resource<Player>,
        category: WitStatisticCategory,
        stat_id: i32,
        amount: i32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.increment_stat(from_wit_statistic_category(category), stat_id, amount);
        Ok(())
    }

    fn get_custom_statistic(
        &mut self,
        player: Resource<Player>,
        stat: WitCustomStatistic,
    ) -> wasmtime::Result<i32> {
        let player = self.get(&player)?;
        Ok(player.get_custom_stat(from_wit_custom_statistic(stat)))
    }

    fn set_custom_statistic(
        &mut self,
        player: Resource<Player>,
        stat: WitCustomStatistic,
        value: i32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_custom_stat(from_wit_custom_statistic(stat), value);
        Ok(())
    }

    fn increment_custom_statistic(
        &mut self,
        player: Resource<Player>,
        stat: WitCustomStatistic,
        amount: i32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.increment_custom_stat(from_wit_custom_statistic(stat), amount);
        Ok(())
    }

    fn send_stats(&mut self, player: Resource<Player>) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.send_stats();
        Ok(())
    }

    fn get_team(&mut self, player: Resource<Player>) -> wasmtime::Result<Option<String>> {
        let player = self.get(&player)?;
        let team = player.get_team();
        Ok(team.map(|t| t.name))
    }

    fn start_cooldown(
        &mut self,
        player: Resource<Player>,
        group: String,
        duration_ticks: i32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.start_cooldown(group, duration_ticks);
        Ok(())
    }

    fn get_cooldown(&mut self, player: Resource<Player>, group: String) -> wasmtime::Result<f32> {
        let player = self.get(&player)?;
        Ok(player.get_cooldown(&group))
    }

    fn is_on_cooldown(
        &mut self,
        player: Resource<Player>,
        group: String,
    ) -> wasmtime::Result<bool> {
        let player = self.get(&player)?;
        Ok(player.is_on_cooldown(&group))
    }

    fn set_allow_flight(
        &mut self,
        player: Resource<Player>,
        allowed: bool,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_allow_flight(allowed);
        Ok(())
    }

    fn set_fly_speed(&mut self, player: Resource<Player>, speed: f32) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_fly_speed(speed);
        Ok(())
    }

    fn set_walk_speed(&mut self, player: Resource<Player>, speed: f32) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_walk_speed(speed);
        Ok(())
    }

    fn set_invulnerable(
        &mut self,
        player: Resource<Player>,
        invulnerable: bool,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_invulnerable(invulnerable);
        Ok(())
    }

    fn set_player_time(
        &mut self,
        player: Resource<Player>,
        time: u64,
        relative: bool,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_player_time(time, relative);
        Ok(())
    }

    fn reset_player_time(&mut self, player: Resource<Player>) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.reset_player_time();
        Ok(())
    }

    fn get_player_time(&mut self, player: Resource<Player>) -> wasmtime::Result<Option<u64>> {
        let player = self.get(&player)?;
        Ok(player.get_player_time())
    }

    fn is_player_time_relative(&mut self, player: Resource<Player>) -> wasmtime::Result<bool> {
        let player = self.get(&player)?;
        Ok(player.is_player_time_relative())
    }

    fn set_player_weather(
        &mut self,
        player: Resource<Player>,
        weather: crate::lodatium::plugin::player::PlayerWeather,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let w = match weather {
            crate::lodatium::plugin::player::PlayerWeather::Clear => {
                lodatium_core::entity::player::PlayerWeather::Clear
            }
            crate::lodatium::plugin::player::PlayerWeather::Downfall => {
                lodatium_core::entity::player::PlayerWeather::Downfall
            }
        };
        player.set_player_weather(w);
        Ok(())
    }

    fn reset_player_weather(&mut self, player: Resource<Player>) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.reset_player_weather();
        Ok(())
    }

    fn get_player_weather(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<Option<crate::lodatium::plugin::player::PlayerWeather>> {
        let player = self.get(&player)?;
        Ok(player.get_player_weather().map(|w| match w {
            lodatium_core::entity::player::PlayerWeather::Clear => {
                crate::lodatium::plugin::player::PlayerWeather::Clear
            }
            lodatium_core::entity::player::PlayerWeather::Downfall => {
                crate::lodatium::plugin::player::PlayerWeather::Downfall
            }
        }))
    }

    fn set_compass_target(
        &mut self,
        player: Resource<Player>,
        pos: crate::lodatium::plugin::common::Position,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let pos_vec = from_wasm_position(pos);
        let block_pos = lodatium_util::math::position::BlockPos::new(
            pos_vec.x as i32,
            pos_vec.y as i32,
            pos_vec.z as i32,
        );
        player.set_compass_target(block_pos);
        Ok(())
    }

    fn get_compass_target(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<crate::lodatium::plugin::common::Position> {
        let player = self.get(&player)?;
        let target = player
            .get_compass_target()
            .unwrap_or(lodatium_util::math::position::BlockPos::new(0, 0, 0));
        let vec3 = lodatium_util::math::vector3::Vector3::new(
            f64::from(target.0.x),
            f64::from(target.0.y),
            f64::from(target.0.z),
        );
        Ok(to_wasm_position(vec3))
    }

    fn set_respawn_location(
        &mut self,
        player: Resource<Player>,
        pos: crate::lodatium::plugin::common::Position,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let pos_vec = from_wasm_position(pos);
        let block_pos = lodatium_util::math::position::BlockPos::new(
            pos_vec.x as i32,
            pos_vec.y as i32,
            pos_vec.z as i32,
        );
        player.set_respawn_location(block_pos);
        Ok(())
    }

    fn get_respawn_location(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<Option<crate::lodatium::plugin::common::Position>> {
        let player = self.get(&player)?;
        Ok(player.get_respawn_location().map(|p| {
            let vec3 = lodatium_util::math::vector3::Vector3::new(
                f64::from(p.0.x),
                f64::from(p.0.y),
                f64::from(p.0.z),
            );
            to_wasm_position(vec3)
        }))
    }

    fn get_last_death_location(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<Option<(String, lodatium::plugin::common::BlockPos)>> {
        let player = self.get(&player)?;
        let guard = player.last_death_location.lock_ignore_poison();
        Ok(guard.as_ref().map(|(dim, pos)| {
            (
                dim.clone(),
                lodatium::plugin::common::BlockPos {
                    x: pos.0.x,
                    y: pos.0.y,
                    z: pos.0.z,
                },
            )
        }))
    }

    fn get_client_view_distance(&mut self, player: Resource<Player>) -> wasmtime::Result<u8> {
        let player = self.get(&player)?;
        Ok(player.config.load().view_distance.get())
    }

    fn can_see(
        &mut self,
        player: Resource<Player>,
        other: Resource<Player>,
    ) -> wasmtime::Result<bool> {
        let other = self.take(other)?;
        let player = self.get(&player)?;
        Ok(player.can_see(&other.gameprofile.id))
    }

    fn can_see_player(
        &mut self,
        player: Resource<Player>,
        other: Resource<Player>,
    ) -> wasmtime::Result<bool> {
        let other = self.take(other)?;
        let player = self.get(&player)?;
        Ok(player.can_see(&other.gameprofile.id))
    }

    fn set_tab_list_ping(
        &mut self,
        player: Resource<Player>,
        latency_ms: i32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_tab_list_ping(latency_ms);
        Ok(())
    }

    fn set_item_cooldown(
        &mut self,
        player: Resource<Player>,
        item_id: String,
        ticks: i32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_item_cooldown(&item_id, ticks);
        Ok(())
    }

    fn get_item_cooldown(
        &mut self,
        player: Resource<Player>,
        item_id: String,
    ) -> wasmtime::Result<Option<i32>> {
        let player = self.get(&player)?;
        Ok(player.get_item_cooldown(&item_id))
    }

    fn has_item_cooldown(
        &mut self,
        player: Resource<Player>,
        item_id: String,
    ) -> wasmtime::Result<bool> {
        let player = self.get(&player)?;
        Ok(player.has_item_cooldown(&item_id))
    }

    fn ray_trace_block(
        &mut self,
        player: Resource<Player>,
        max_distance: f64,
        include_fluids: bool,
    ) -> wasmtime::Result<Option<lodatium::plugin::world::RayTraceBlockResult>> {
        let player = self.get(&player)?;
        let start = player.living_entity.entity.get_eye_pos();
        let direction = player.living_entity.entity.get_looking_vector();
        let end = start + direction * max_distance;
        let world = player.living_entity.entity.world.load_full();

        let hit = world.ray_trace_block(start, end, include_fluids);

        Ok(hit.map(
            |(pos, face, hit_pos)| lodatium::plugin::world::RayTraceBlockResult {
                pos: lodatium::plugin::world::BlockPos {
                    x: pos.0.x,
                    y: pos.0.y,
                    z: pos.0.z,
                },
                face: crate::world::to_wasm_block_direction(face),
                hit_pos: to_wasm_position(hit_pos),
            },
        ))
    }

    fn ray_trace_entity(
        &mut self,
        player: Resource<Player>,
        max_distance: f64,
    ) -> wasmtime::Result<Option<lodatium::plugin::world::RayTraceEntityResult>> {
        let player = self.get(&player)?;
        let start = player.living_entity.entity.get_eye_pos();
        let direction = player.living_entity.entity.get_looking_vector();
        let end = start + direction * max_distance;
        let world = player.living_entity.entity.world.load_full();
        let self_id = player.living_entity.entity.entity_id;

        let hits = world.ray_trace_entities(start, end);
        for (hit_entity, hit_pos, distance) in hits {
            if hit_entity.get_entity().entity_id != self_id {
                let entity_res = self
                    .add(hit_entity)
                    .map_err(|_| wasmtime::Error::msg("failed to add entity resource"))?;
                return Ok(Some(lodatium::plugin::world::RayTraceEntityResult {
                    entity: entity_res,
                    hit_pos: to_wasm_position(hit_pos),
                    distance,
                }));
            }
        }

        Ok(None)
    }

    fn get_target_entity(
        &mut self,
        player: Resource<Player>,
        max_distance: f64,
    ) -> wasmtime::Result<Option<Resource<lodatium::plugin::world::Entity>>> {
        let res = self.ray_trace_entity(player, max_distance)?;
        Ok(res.map(|r| r.entity))
    }

    fn get_target_block(
        &mut self,
        player: Resource<Player>,
        max_distance: u32,
    ) -> wasmtime::Result<Option<crate::lodatium::plugin::common::Position>> {
        let player = self.get(&player)?;
        let res = player.get_target_block(
            &player.living_entity.entity.world.load_full(),
            f64::from(max_distance),
        );
        Ok(res.map(|p| {
            let vec3 = lodatium_util::math::vector3::Vector3::new(
                f64::from(p.0.x),
                f64::from(p.0.y),
                f64::from(p.0.z),
            );
            to_wasm_position(vec3)
        }))
    }

    fn get_target_block_exact(
        &mut self,
        player: Resource<Player>,
        max_distance: f64,
        include_fluids: bool,
    ) -> wasmtime::Result<Option<lodatium::plugin::world::RayTraceBlockResult>> {
        self.ray_trace_block(player, max_distance, include_fluids)
    }

    fn launch_projectile(
        &mut self,
        _player: Resource<Player>,
        _type_: crate::lodatium::plugin::player::ProjectileType,
    ) -> wasmtime::Result<Option<Resource<crate::lodatium::plugin::world::Entity>>> {
        Ok(None)
    }

    fn set_tab_list_header_footer(
        &mut self,
        player: Resource<Player>,
        header: Resource<lodatium::plugin::text::TextComponent>,
        footer: Resource<lodatium::plugin::text::TextComponent>,
    ) -> wasmtime::Result<()> {
        let header = self.take(header)?;
        let footer = self.take(footer)?;
        let player = self.get(&player)?;
        player.set_tab_list_header_footer(&header, &footer);
        Ok(())
    }

    fn set_tab_list_order(&mut self, player: Resource<Player>, order: i32) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_tab_list_order(order);
        Ok(())
    }

    fn set_tab_list_latency(
        &mut self,
        player: Resource<Player>,
        latency: i32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_tab_list_latency(latency);
        Ok(())
    }

    fn set_tab_list_listed(
        &mut self,
        player: Resource<Player>,
        listed: bool,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_tab_list_listed(listed);
        Ok(())
    }

    fn show_title(
        &mut self,
        player: Resource<Player>,
        text: Resource<lodatium::plugin::text::TextComponent>,
    ) -> wasmtime::Result<()> {
        let component = self.take(text)?;
        let player = self.get(&player)?;
        player.show_title(&component, &TitleMode::Title);
        Ok(())
    }

    fn show_subtitle(
        &mut self,
        player: Resource<Player>,
        text: Resource<lodatium::plugin::text::TextComponent>,
    ) -> wasmtime::Result<()> {
        let component = self.take(text)?;
        let player = self.get(&player)?;
        player.show_title(&component, &TitleMode::SubTitle);
        Ok(())
    }

    fn show_actionbar(
        &mut self,
        player: Resource<Player>,
        text: Resource<lodatium::plugin::text::TextComponent>,
    ) -> wasmtime::Result<()> {
        let component = self.take(text)?;
        let player = self.get(&player)?;
        player.show_title(&component, &TitleMode::ActionBar);
        Ok(())
    }

    fn send_title_animation(
        &mut self,
        player: Resource<Player>,
        fade_in: i32,
        stay: i32,
        fade_out: i32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.send_title_animation(fade_in, stay, fade_out);
        Ok(())
    }

    fn get_selected_slot(&mut self, player: Resource<Player>) -> wasmtime::Result<u8> {
        let player = self.get(&player)?;
        Ok(player.inventory.get_selected_slot())
    }

    fn has_open_inventory(&mut self, player: Resource<Player>) -> wasmtime::Result<bool> {
        let player = self.get(&player)?;
        let current = player.current_screen_handler.lock_ignore_poison().clone();
        let player_screen_handler: Arc<
            std::sync::Mutex<dyn lodatium_inventory::screen_handler::ScreenHandler>,
        > = player.player_screen_handler.clone();
        Ok(!Arc::ptr_eq(&current, &player_screen_handler))
    }

    fn get_health(&mut self, player: Resource<Player>) -> wasmtime::Result<f32> {
        let player = self.get(&player)?;
        Ok(player.living_entity.health.load())
    }

    fn set_health(&mut self, player: Resource<Player>, health: f32) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_health(health);
        Ok(())
    }

    fn get_max_health(&mut self, player: Resource<Player>) -> wasmtime::Result<f32> {
        let player = self.get(&player)?;
        Ok(player.living_entity.get_max_health())
    }

    fn set_max_health(
        &mut self,
        player: Resource<Player>,
        max_health: f32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_max_health(max_health);
        Ok(())
    }

    fn get_food_level(&mut self, player: Resource<Player>) -> wasmtime::Result<u8> {
        let player = self.get(&player)?;
        Ok(player.hunger_manager.level.load())
    }

    fn get_saturation(&mut self, player: Resource<Player>) -> wasmtime::Result<f32> {
        let player = self.get(&player)?;
        Ok(player.hunger_manager.saturation.load())
    }

    fn set_saturation(
        &mut self,
        player: Resource<Player>,
        saturation: f32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_saturation(saturation);
        Ok(())
    }

    fn get_exhaustion(&mut self, player: Resource<Player>) -> wasmtime::Result<f32> {
        let player = self.get(&player)?;
        Ok(player.get_exhaustion())
    }

    fn set_exhaustion(
        &mut self,
        player: Resource<Player>,
        exhaustion: f32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_exhaustion(exhaustion);
        Ok(())
    }

    fn get_absorption(&mut self, player: Resource<Player>) -> wasmtime::Result<f32> {
        let player = self.get(&player)?;
        Ok(player.get_absorption())
    }

    fn set_absorption(
        &mut self,
        player: Resource<Player>,
        absorption: f32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_absorption(absorption);
        Ok(())
    }

    fn get_total_experience(&mut self, player: Resource<Player>) -> wasmtime::Result<i32> {
        let player = self.get(&player)?;
        Ok(player.experience_total())
    }

    fn set_total_experience(
        &mut self,
        player: Resource<Player>,
        total: i32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_experience_total(total);
        Ok(())
    }

    fn get_attack_cooldown(&mut self, player: Resource<Player>) -> wasmtime::Result<f32> {
        let tps = f64::from(self.require_server()?.basic_config.tps);
        let player = self.get(&player)?;
        Ok(player.attack_cooldown(tps) as f32)
    }

    fn reset_attack_cooldown(&mut self, player: Resource<Player>) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.last_attacked_ticks.store(0, Ordering::Relaxed);
        Ok(())
    }

    fn get_current_input(&mut self, player: Resource<Player>) -> wasmtime::Result<PlayerInput> {
        let bits = self.get(&player)?.last_input.load(Ordering::Relaxed);
        let mut input = PlayerInput::empty();
        for (bit, flag) in [
            (SPlayerInput::FORWARD, PlayerInput::FORWARD),
            (SPlayerInput::BACKWARD, PlayerInput::BACKWARD),
            (SPlayerInput::LEFT, PlayerInput::LEFT),
            (SPlayerInput::RIGHT, PlayerInput::RIGHT),
            (SPlayerInput::JUMP, PlayerInput::JUMP),
            (SPlayerInput::SNEAK, PlayerInput::SNEAK),
            (SPlayerInput::SPRINT, PlayerInput::SPRINT),
        ] {
            if bits & bit != 0 {
                input |= flag;
            }
        }
        Ok(input)
    }

    fn get_experience_cooldown(&mut self, player: Resource<Player>) -> wasmtime::Result<u32> {
        let player = self.get(&player)?;
        Ok(*player.experience_pick_up_delay.lock_ignore_poison())
    }

    fn set_experience_cooldown(
        &mut self,
        player: Resource<Player>,
        ticks: u32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        *player.experience_pick_up_delay.lock_ignore_poison() = ticks;
        Ok(())
    }

    fn get_idle_duration(&mut self, player: Resource<Player>) -> wasmtime::Result<u64> {
        let player = self.get(&player)?;
        let idle = player.last_action_time.load().elapsed().as_millis();
        Ok(u64::try_from(idle).unwrap_or(u64::MAX))
    }

    fn get_experience_level(&mut self, player: Resource<Player>) -> wasmtime::Result<i32> {
        let player = self.get(&player)?;
        Ok(player.experience_level.load(Ordering::Relaxed))
    }

    fn get_experience_progress(&mut self, player: Resource<Player>) -> wasmtime::Result<f32> {
        let player = self.get(&player)?;
        Ok(player.experience_progress.load())
    }

    fn get_experience_points(&mut self, player: Resource<Player>) -> wasmtime::Result<i32> {
        let player = self.get(&player)?;
        Ok(player.experience_points.load(Ordering::Relaxed))
    }

    fn get_exp_to_level(&mut self, player: Resource<Player>) -> wasmtime::Result<i32> {
        let player = self.get(&player)?;
        let level = player.experience_level.load(Ordering::Relaxed);
        Ok(lodatium_util::math::experience::points_in_level(level))
    }

    fn is_flying(&mut self, player: Resource<Player>) -> wasmtime::Result<bool> {
        let player = self.get(&player)?;
        Ok(player.is_flying())
    }

    fn set_flying(&mut self, player: Resource<Player>, flying: bool) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        {
            let mut abilities = player.abilities.lock_ignore_poison();
            abilities.flying = flying;
        };
        player.send_abilities_update();
        Ok(())
    }

    fn get_abilities(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<lodatium::plugin::player::PlayerAbilities> {
        let player = self.get(&player)?;
        let abilities = player.abilities.lock_ignore_poison();
        Ok(lodatium::plugin::player::PlayerAbilities {
            invulnerable: abilities.invulnerable,
            flying: abilities.flying,
            allow_flying: abilities.allow_flying,
            creative: abilities.creative,
            allow_modify_world: abilities.allow_modify_world,
            fly_speed: abilities.fly_speed,
            walk_speed: abilities.walk_speed,
        })
    }

    fn set_abilities(
        &mut self,
        player: Resource<Player>,
        abilities: lodatium::plugin::player::PlayerAbilities,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        {
            let mut a = player.abilities.lock_ignore_poison();
            a.invulnerable = abilities.invulnerable;
            a.flying = abilities.flying;
            a.allow_flying = abilities.allow_flying;
            a.creative = abilities.creative;
            a.allow_modify_world = abilities.allow_modify_world;
            a.fly_speed = abilities.fly_speed;
            a.walk_speed = abilities.walk_speed;
        };
        player.send_abilities_update();
        Ok(())
    }

    fn get_ip(&mut self, player: Resource<Player>) -> wasmtime::Result<String> {
        let player = self.get(&player)?;
        Ok(player.get_ip())
    }

    fn get_skin(&mut self, player: Resource<Player>) -> wasmtime::Result<Option<PlayerSkin>> {
        let player = self.get(&player)?;
        Ok(player
            .gameprofile
            .properties
            .load()
            .iter()
            .find(|p| p.name.as_ref() == "textures")
            .map(|p| PlayerSkin {
                value: p.value.to_string(),
                signature: p.signature.as_ref().map(std::string::ToString::to_string),
            }))
    }

    fn set_skin(&mut self, player: Resource<Player>, skin: PlayerSkin) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let mut properties = (**player.gameprofile.properties.load()).clone();

        properties.retain(|p| p.name.as_ref() != "textures");
        properties.push(Property {
            name: "textures".into(),
            value: skin.value.into(),
            signature: skin.signature.map(std::convert::Into::into),
        });

        player.gameprofile.properties.store(Arc::new(properties));

        Ok(())
    }

    fn get_skin_parts(&mut self, player: Resource<Player>) -> wasmtime::Result<SkinParts> {
        let player = self.get(&player)?;
        let mask = player.config.load().skin_parts;
        let mut parts = SkinParts::empty();
        if mask & 0x01 != 0 {
            parts |= SkinParts::CAPE;
        }
        if mask & 0x02 != 0 {
            parts |= SkinParts::JACKET;
        }
        if mask & 0x04 != 0 {
            parts |= SkinParts::LEFT_SLEEVE;
        }
        if mask & 0x08 != 0 {
            parts |= SkinParts::RIGHT_SLEEVE;
        }
        if mask & 0x10 != 0 {
            parts |= SkinParts::LEFT_PANTS_LEG;
        }
        if mask & 0x20 != 0 {
            parts |= SkinParts::RIGHT_PANTS_LEG;
        }
        if mask & 0x40 != 0 {
            parts |= SkinParts::HAT;
        }
        Ok(parts)
    }

    fn set_skin_parts(
        &mut self,
        player: Resource<Player>,
        parts: SkinParts,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let mut mask = 0u8;
        if parts.contains(SkinParts::CAPE) {
            mask |= 0x01;
        }
        if parts.contains(SkinParts::JACKET) {
            mask |= 0x02;
        }
        if parts.contains(SkinParts::LEFT_SLEEVE) {
            mask |= 0x04;
        }
        if parts.contains(SkinParts::RIGHT_SLEEVE) {
            mask |= 0x08;
        }
        if parts.contains(SkinParts::LEFT_PANTS_LEG) {
            mask |= 0x10;
        }
        if parts.contains(SkinParts::RIGHT_PANTS_LEG) {
            mask |= 0x20;
        }
        if parts.contains(SkinParts::HAT) {
            mask |= 0x40;
        }

        {
            let mut config = (**player.config.load()).clone();
            config.skin_parts = mask;
            player.config.store(Arc::new(config));
        };
        player.send_client_information();
        Ok(())
    }

    fn get_advancement_progress(
        &mut self,
        player: Resource<Player>,
        advancement_id: String,
    ) -> wasmtime::Result<Option<lodatium::plugin::advancement::AdvancementProgress>> {
        let player = self.get(&player)?;
        let guard = player.advancements.lock_ignore_poison();
        let Some(advancement) = guard.manager.get_advancement_by_str(&advancement_id) else {
            return Ok(None);
        };
        let progress = guard.progress.map.get(&advancement.id).map_or_else(
            || lodatium::plugin::advancement::AdvancementProgress {
                advancement_id: advancement.id.to_string(),
                done: false,
                awarded_criteria: Vec::new(),
                remaining_criteria: advancement
                    .criteria
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
            },
            |progress| lodatium::plugin::advancement::AdvancementProgress {
                advancement_id: advancement.id.to_string(),
                done: progress.is_done(),
                awarded_criteria: progress
                    .get_completed_criteria()
                    .map(|s| s.to_string())
                    .collect(),
                remaining_criteria: progress
                    .get_remaining_criteria()
                    .map(|s| s.to_string())
                    .collect(),
            },
        );
        Ok(Some(progress))
    }

    fn revoke_advancement_criterion(
        &mut self,
        player: Resource<Player>,
        advancement_id: String,
        criterion: String,
    ) -> wasmtime::Result<bool> {
        let player = self.get(&player)?;
        let mut guard = player.advancements.lock_ignore_poison();
        let Some(advancement) = guard.manager.get_advancement_by_str(&advancement_id) else {
            return Ok(false);
        };
        let revoked = guard.revoke(&advancement, &criterion);
        if revoked {
            guard.flush_dirty(player, true);
        }
        Ok(revoked)
    }

    fn revoke_advancement(
        &mut self,
        player: Resource<Player>,
        advancement_id: String,
    ) -> wasmtime::Result<bool> {
        let player = self.get(&player)?;
        let mut guard = player.advancements.lock_ignore_poison();
        let Some(advancement) = guard.manager.get_advancement_by_str(&advancement_id) else {
            return Ok(false);
        };
        let progress = guard.progress.get_mut_or_start_progress(&advancement);
        if !progress.has_progress() {
            return Ok(false);
        }
        let completed: Vec<Arc<str>> = progress.get_completed_criteria().collect();
        let mut any_revoked = false;
        for criterion in completed {
            if guard.revoke(&advancement, &criterion) {
                any_revoked = true;
            }
        }
        if any_revoked {
            guard.flush_dirty(player, true);
        }
        Ok(any_revoked)
    }

    fn has_advancement(
        &mut self,
        player: Resource<Player>,
        advancement_id: String,
    ) -> wasmtime::Result<bool> {
        let player = self.get(&player)?;
        let guard = player.advancements.lock_ignore_poison();
        let Some(advancement) = guard.manager.get_advancement_by_str(&advancement_id) else {
            return Ok(false);
        };
        let done =
            guard.progress.map.get(&advancement.id).is_some_and(
                lodatium_core::entity::player::advancement::AdvancementProgress::is_done,
            );
        Ok(done)
    }

    fn get_completed_advancements(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<Vec<String>> {
        let player = self.get(&player)?;
        let guard = player.advancements.lock_ignore_poison();
        let list = guard
            .progress
            .map
            .iter()
            .filter(|(_, p)| p.is_done())
            .map(|(id, _)| id.to_string())
            .collect();
        Ok(list)
    }

    fn get_selected_advancement_tab(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<Option<String>> {
        let player = self.get(&player)?;
        let guard = player.advancements.lock_ignore_poison();
        Ok(guard.last_selected_tab.as_ref().map(ToString::to_string))
    }

    fn set_selected_advancement_tab(
        &mut self,
        player: Resource<Player>,
        tab_id: Option<String>,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let mut guard = player.advancements.lock_ignore_poison();
        let target_adv = tab_id
            .as_deref()
            .and_then(|id| guard.manager.get_advancement_by_str(id));
        guard.set_selected_tab(target_adv.as_deref());
        Ok(())
    }

    fn as_java(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<Option<Resource<lodatium::plugin::player::JavaPlayer>>> {
        let player = self.get(&player)?.clone();
        if let lodatium_core::net::ClientPlatform::Java(_) = player.client.as_ref() {
            Ok(Some(self.add(player)?))
        } else {
            Ok(None)
        }
    }

    fn as_bedrock(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<Option<Resource<lodatium::plugin::player::BedrockPlayer>>> {
        let player = self.get(&player)?.clone();
        if let lodatium_core::net::ClientPlatform::Bedrock(_) = player.client.as_ref() {
            Ok(Some(self.add(player)?))
        } else {
            Ok(None)
        }
    }

    fn can_harvest_block(
        &mut self,
        player: Resource<Player>,
        pos: lodatium::plugin::world::BlockPos,
    ) -> wasmtime::Result<bool> {
        let player = self.get(&player)?;
        let internal_pos = lodatium_util::math::position::BlockPos::new(pos.x, pos.y, pos.z);
        let (block, state) = player.world().get_block_and_state(&internal_pos);
        Ok(player.can_harvest(state, block))
    }

    fn get_mining_speed(
        &mut self,
        player: Resource<Player>,
        pos: lodatium::plugin::world::BlockPos,
    ) -> wasmtime::Result<f32> {
        let player = self.get(&player)?;
        let internal_pos = lodatium_util::math::position::BlockPos::new(pos.x, pos.y, pos.z);
        let block = player.world().get_block(&internal_pos);
        Ok(player.get_mining_speed(block))
    }

    fn get_port(&mut self, player: Resource<Player>) -> wasmtime::Result<u16> {
        let player = self.get(&player)?;
        Ok(player.client.address().port())
    }

    fn clear_display_name(&mut self, player: Resource<Player>) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.set_display_name(None);
        Ok(())
    }

    fn send_health(&mut self, player: Resource<Player>) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.send_health();
        Ok(())
    }

    fn reset_title(&mut self, player: Resource<Player>) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.try_enqueue_packet_editioned(
            &lodatium_protocol::java::client::play::CClearTitle::new(true),
            &lodatium_protocol::bedrock::client::set_title::CSetTitle::new(
                lodatium_protocol::bedrock::client::TitleType::Reset,
                String::new(),
                0,
                0,
                0,
            ),
        );
        Ok(())
    }

    fn sleep(
        &mut self,
        player: Resource<Player>,
        pos: lodatium::plugin::world::BlockPos,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        player.sleep(lodatium_util::math::position::BlockPos::new(
            pos.x, pos.y, pos.z,
        ));
        Ok(())
    }

    fn clear_respawn_location(&mut self, player: Resource<Player>) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        *player.respawn_point.lock_ignore_poison() = None;
        player.respawn_location.store(None);
        Ok(())
    }

    fn get_respawn_location_full(
        &mut self,
        player: Resource<Player>,
    ) -> wasmtime::Result<Option<(String, lodatium::plugin::world::BlockPos, f32, f32)>> {
        let player = self.get(&player)?;
        let guard = player.respawn_point.lock_ignore_poison();
        Ok(guard.as_ref().map(|pt| {
            (
                pt.dimension.minecraft_name.to_string(),
                lodatium::plugin::world::BlockPos {
                    x: pt.position.0.x,
                    y: pt.position.0.y,
                    z: pt.position.0.z,
                },
                pt.yaw,
                pt.pitch,
            )
        }))
    }

    fn play_sound_at_with_seed(
        &mut self,
        player: Resource<Player>,
        pos: lodatium::plugin::common::Position,
        sound: lodatium::plugin::sounds::Sound,
        category: lodatium::plugin::sounds::SoundCategory,
        volume: f32,
        pitch: f32,
        seed: i64,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let sound_data = super::world::from_wit_sound(sound)?;
        let internal_category = super::world::from_wit_sound_category(category);
        player.play_sound(
            sound_data as u16,
            internal_category,
            &lodatium_util::math::vector3::Vector3::new(pos.0, pos.1, pos.2),
            volume,
            pitch,
            seed,
        );
        Ok(())
    }

    fn play_entity_sound(
        &mut self,
        player: Resource<Player>,
        entity_id: i32,
        sound: lodatium::plugin::sounds::Sound,
        category: lodatium::plugin::sounds::SoundCategory,
        volume: f32,
        pitch: f32,
        seed: i64,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let sound_data = super::world::from_wit_sound(sound)?;
        let internal_category = super::world::from_wit_sound_category(category);
        if let Some(client) = player.client.java() {
            let packet = lodatium_protocol::java::client::play::CEntitySoundEffect::new(
                lodatium_protocol::IdOr::Id(sound_data as u16),
                internal_category,
                entity_id.into(),
                volume,
                pitch,
                seed,
            );
            client.try_send_packet(&packet);
        }
        Ok(())
    }

    fn spawn_particle_raw(
        &mut self,
        player: Resource<Player>,
        particle: lodatium::plugin::particles::Particle,
        force: bool,
        pos: lodatium::plugin::common::Position,
        offset: lodatium::plugin::common::Position,
        max_speed: f32,
        count: i32,
        data: Vec<u8>,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?;
        let particle_data = lodatium_data::particle::Particle::from_id(particle as u16)
            .ok_or_else(|| {
                wasmtime::Error::msg(format!("Unknown particle ID: {}", particle as u16))
            })?;
        if let Some(client) = player.client.java() {
            let packet = lodatium_protocol::java::client::play::CParticle::new(
                force,
                false,
                lodatium_util::math::vector3::Vector3::new(pos.0, pos.1, pos.2),
                lodatium_util::math::vector3::Vector3::new(
                    offset.0 as f32,
                    offset.1 as f32,
                    offset.2 as f32,
                ),
                max_speed,
                count,
                lodatium_protocol::codec::var_int::VarInt(particle_data as i32),
                &data,
            );
            client.try_send_packet(&packet);
        }
        Ok(())
    }

    fn send_bossbar_raw(
        &mut self,
        player: Resource<Player>,
        id: Uuid,
        action: u8,
        title: Option<Resource<lodatium::plugin::text::TextComponent>>,
        health: f32,
        color: u8,
        division: u8,
        flags: u8,
    ) -> wasmtime::Result<()> {
        use lodatium_core::world::bossbar::{
            Bossbar, BossbarColor, BossbarDivisions, BossbarFlags,
        };
        let title_comp = title.map(|t| self.take(t)).transpose()?;
        let player = self.get(&player)?;
        let bossbar_uuid = Uuid::from_wit(&id);
        let color = match color {
            0 => BossbarColor::Pink,
            1 => BossbarColor::Blue,
            2 => BossbarColor::Red,
            3 => BossbarColor::Green,
            4 => BossbarColor::Yellow,
            5 => BossbarColor::Purple,
            _ => BossbarColor::White,
        };
        let division = match division {
            1 => BossbarDivisions::Notches6,
            2 => BossbarDivisions::Notches10,
            3 => BossbarDivisions::Notches12,
            4 => BossbarDivisions::Notches20,
            _ => BossbarDivisions::NoDivision,
        };
        let flags = BossbarFlags::from_bits_truncate(flags);
        match action {
            0 => {
                let bar = Bossbar {
                    uuid: bossbar_uuid,
                    title: title_comp
                        .unwrap_or_else(|| lodatium_util::text::TextComponent::text("")),
                    health: health.clamp(0.0, 1.0),
                    color,
                    division,
                    flags,
                };
                player.send_bossbar(&bar);
            }
            1 => player.remove_bossbar(bossbar_uuid),
            2 => player.update_bossbar_health(&bossbar_uuid, health.clamp(0.0, 1.0)),
            3 => {
                if let Some(title) = title_comp {
                    player.update_bossbar_title(&bossbar_uuid, title);
                }
            }
            4 => player.update_bossbar_style(&bossbar_uuid, color, division),
            5 => player.update_bossbar_flags(&bossbar_uuid, flags),
            _ => {}
        }
        Ok(())
    }

    fn drop(&mut self, rep: Resource<Player>) -> wasmtime::Result<()> {
        self.drop(rep)
    }
}

impl lodatium::plugin::player::HostPlayerWithStore<PluginHostState> for HasSelf<PluginHostState> {
    async fn wake_up(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;
        run_blocking(accessor, move || player.stop_sleep_in_bed(false, true)).await
    }

    async fn set_respawn_location_full(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        world: Resource<World>,
        pos: lodatium::plugin::world::BlockPos,
        yaw: f32,
        pitch: f32,
        force: bool,
    ) -> wasmtime::Result<()> {
        let (player, world) = accessor.with(|mut host| -> wasmtime::Result<_> {
            let state = host.get();
            Ok((state.get(&player)?.clone(), state.take(world)?))
        })?;
        run_blocking(accessor, move || {
            player.set_respawn_point(
                world.dimension.clone(),
                lodatium_util::math::position::BlockPos::new(pos.x, pos.y, pos.z),
                yaw,
                pitch,
                force,
            );
        })
        .await
    }

    async fn perform_command(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        command: String,
    ) -> wasmtime::Result<bool> {
        let (player, server) = accessor.with(|mut host| -> wasmtime::Result<_> {
            let state = host.get();
            Ok((
                state.get(&player)?.clone(),
                state.require_server().cloned()?,
            ))
        })?;

        let command_str = command.strip_prefix('/').unwrap_or(&command);
        let dispatcher = server.command_dispatcher.load();
        let source = player.get_command_source(&server);
        dispatcher.handle_command(&source, command_str);
        Ok(true)
    }

    async fn chat(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        message: String,
    ) -> wasmtime::Result<()> {
        let (player, server) = accessor.with(|mut host| -> wasmtime::Result<_> {
            let state = host.get();
            Ok((
                state.get(&player)?.clone(),
                state.require_server().cloned()?,
            ))
        })?;

        if let Some(command) = message.strip_prefix('/') {
            let dispatcher = server.command_dispatcher.load();
            let source = player.get_command_source(&server);
            dispatcher.handle_command(&source, command);
        } else {
            let config = &server.advanced_config;
            let decorated = lodatium_util::text::TextComponent::chat_decorated(
                &config.chat.format,
                &player.gameprofile.name,
                &message,
            );
            server.broadcast_message(
                &decorated,
                &lodatium_util::text::TextComponent::text(player.gameprofile.name.clone()),
                0,
                None,
            );
        }
        Ok(())
    }

    async fn send_equipment_change(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        entity_id: u32,
        slot: lodatium::plugin::world::EquipmentSlot,
        item: Option<Resource<WitHostItemStack>>,
    ) -> wasmtime::Result<()> {
        let stack = if let Some(stack_res) = item {
            accessor.take_res(stack_res)?.lock().await.clone()
        } else {
            lodatium_data::item_stack::ItemStack::EMPTY.clone()
        };
        let player = accessor.get_res(&player)?;
        let slot = crate::living_entity::from_wit_equipment_slot(slot);
        let equipment = vec![(
            slot.discriminant(),
            lodatium_protocol::codec::item_stack_seralizer::ItemStackSerializer::from(stack),
        )];
        let packet = lodatium_protocol::java::client::play::CSetEquipment::new(
            lodatium_protocol::codec::var_int::VarInt(entity_id as i32),
            equipment,
        );
        player.try_send_client_packet(&packet);
        Ok(())
    }
    async fn set_item_in_hand(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        hand: lodatium::plugin::common::Hand,
        stack: Option<Resource<WitHostItemStack>>,
    ) -> wasmtime::Result<()> {
        let stack = if let Some(stack_res) = stack {
            accessor.take_res(stack_res)?.lock().await.clone()
        } else {
            lodatium_data::item_stack::ItemStack::EMPTY.clone()
        };
        let player = accessor.get_res(&player)?;

        let hand = from_wasm_hand(hand);
        let slot = match hand {
            lodatium_util::Hand::Right => player.inventory().get_selected_slot() as usize,
            lodatium_util::Hand::Left => PlayerInventory::OFF_HAND_SLOT,
        };

        player.inventory().set_stack(slot, stack.clone());
        player.sync_hand_slot(slot, stack);

        Ok(())
    }

    async fn set_inventory_item(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        slot: u8,
        stack: Option<Resource<WitHostItemStack>>,
    ) -> wasmtime::Result<()> {
        let stack = if let Some(stack_res) = stack {
            accessor.take_res(stack_res)?.lock().await.clone()
        } else {
            lodatium_data::item_stack::ItemStack::EMPTY.clone()
        };
        let player = accessor.get_res(&player)?;

        player.inventory().set_stack(slot as usize, stack.clone());

        player.sync_hand_slot(slot as usize, stack);

        Ok(())
    }

    async fn damage_item_in_slot(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        slot: lodatium::plugin::world::EquipmentSlot,
        amount: i32,
    ) -> wasmtime::Result<bool> {
        let player = accessor.get_res(&player)?;
        let internal_slot = crate::living_entity::from_wit_equipment_slot(slot);
        run_blocking(accessor, move || {
            let Some(slot_index) = player.inventory().equipment_slot_index(&internal_slot) else {
                return false;
            };
            let was_empty = player.inventory().get_slot(slot_index).is_empty();
            if was_empty {
                return false;
            }
            player.damage_item_in_slot(&internal_slot, amount);
            player.inventory().get_slot(slot_index).is_empty()
        })
        .await
    }

    async fn damage_held_item(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        amount: i32,
    ) -> wasmtime::Result<bool> {
        let player = accessor.get_res(&player)?;
        run_blocking(accessor, move || {
            let slot_index = player.inventory().get_selected_slot() as usize;
            if player.inventory().get_slot(slot_index).is_empty() {
                return false;
            }
            player.damage_held_item(amount);
            player.inventory().get_slot(slot_index).is_empty()
        })
        .await
    }

    async fn damage_item_stack(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        item: Resource<WitHostItemStack>,
        amount: i32,
    ) -> wasmtime::Result<bool> {
        let stack_arc = accessor.get_res(&item)?;
        let mut stack_clone = stack_arc.lock().await.clone();
        let player = accessor.get_res(&player)?;
        let (result, updated_stack) = run_blocking(accessor, move || {
            let res = player.damage_item_stack(&mut stack_clone, amount);
            (res, stack_clone)
        })
        .await?;
        if result != lodatium_data::item_stack::DamageResult::Untouched {
            *stack_arc.lock().await = updated_stack;
        }
        Ok(result == lodatium_data::item_stack::DamageResult::Broken)
    }

    async fn break_block(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        pos: lodatium::plugin::world::BlockPos,
    ) -> wasmtime::Result<bool> {
        let player = accessor.get_res(&player)?;
        let internal_pos = lodatium_util::math::position::BlockPos::new(pos.x, pos.y, pos.z);
        run_blocking(accessor, move || {
            player.break_block(&player.world(), &internal_pos)
        })
        .await
    }

    async fn swing_hand(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        hand: lodatium::plugin::common::Hand,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;
        let internal_hand = from_wasm_hand(hand);
        run_blocking(accessor, move || {
            player.swing_hand(internal_hand, true);
        })
        .await
    }

    async fn set_ender_chest_item(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        slot: u8,
        stack: Option<Resource<WitHostItemStack>>,
    ) -> wasmtime::Result<()> {
        let stack = if let Some(stack_res) = stack {
            accessor.take_res(stack_res)?.lock().await.clone()
        } else {
            lodatium_data::item_stack::ItemStack::EMPTY.clone()
        };
        let player = accessor.get_res(&player)?;

        let ec = player.ender_chest_inventory();
        ec.set_stack(slot as usize, stack.clone());

        // If the player currently has their ender chest screen open, sync slot
        let sync_id = {
            let screen_handler_arc = player.current_screen_handler.lock_ignore_poison().clone();
            let handler = screen_handler_arc.lock_ignore_poison();
            if let Some(generic) = handler
                .as_any()
                .downcast_ref::<GenericContainerScreenHandler>()
                && generic.inventory.as_any().is::<EnderChestInventory>()
            {
                Some(handler.sync_id())
            } else {
                None
            }
        };
        if let Some(sync_id) = sync_id {
            let stack_serializer = ItemStackSerializer::from(stack);
            let packet = CSetContainerSlot::new(sync_id as i8, 0, slot as i16, &stack_serializer);
            player.send_client_packet(&packet).await;
        }

        Ok(())
    }

    async fn clear_ender_chest(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;
        let ec = player.ender_chest_inventory();
        ec.clear();

        // If the player currently has their ender chest screen open, sync all slots
        let sync_id = {
            let screen_handler_arc = player.current_screen_handler.lock_ignore_poison().clone();
            let handler = screen_handler_arc.lock_ignore_poison();
            if let Some(generic) = handler
                .as_any()
                .downcast_ref::<GenericContainerScreenHandler>()
                && generic.inventory.as_any().is::<EnderChestInventory>()
            {
                Some(handler.sync_id())
            } else {
                None
            }
        };
        if let Some(sync_id) = sync_id {
            let empty_serializer =
                ItemStackSerializer::from(lodatium_data::item_stack::ItemStack::EMPTY.clone());
            for slot in 0..27 {
                let packet =
                    CSetContainerSlot::new(sync_id as i8, 0, slot as i16, &empty_serializer);
                player.send_client_packet(&packet).await;
            }
        }

        Ok(())
    }

    async fn delete_message_by_signature(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        signature: Vec<u8>,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;
        if let Some(client) = player.client.java() {
            let packet =
                lodatium_protocol::java::client::play::CDeleteChat::from_signature(&signature);
            client.try_send_packet(&packet);
        }
        Ok(())
    }

    async fn delete_message_by_id(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        signature_id: i32,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;
        if let Some(client) = player.client.java() {
            let packet =
                lodatium_protocol::java::client::play::CDeleteChat::from_cache_id(signature_id);
            client.try_send_packet(&packet);
        }
        Ok(())
    }

    async fn transfer(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        host: String,
        port: u16,
    ) -> wasmtime::Result<bool> {
        let player = accessor.get_res(&player)?;
        run_blocking(accessor, move || player.transfer(&host, port).is_some()).await
    }

    async fn update_commands(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;
        let server = accessor.server()?;

        run_blocking(accessor, move || {
            let dispatcher = server.command_dispatcher.load();
            if matches!(
                player.client.as_ref(),
                lodatium_core::net::ClientPlatform::Bedrock(_)
            ) {
                client_suggestions::send_bedrock_commands_packet(&player, &server, &dispatcher);
            } else {
                client_suggestions::send_c_commands_packet(&player, &server, &dispatcher);
            }
        })
        .await
    }

    async fn save_data(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
    ) -> wasmtime::Result<Result<(), String>> {
        let player = accessor.get_res(&player)?;
        let server = accessor.server()?;

        run_blocking(accessor, move || {
            // A handle kept from an earlier session would overwrite newer data.
            if !server
                .get_player_by_uuid(player.gameprofile.id)
                .is_some_and(|online| Arc::ptr_eq(&online, &player))
            {
                return Err("The player is not online".to_string());
            }
            server
                .player_data_storage
                .extract_data_and_save_player(&player)
                .map_err(|error| error.to_string())
        })
        .await
    }

    async fn open_inventory(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        inventory: Resource<crate::lodatium::plugin::inventory::Inventory>,
        title: Resource<crate::lodatium::plugin::text::TextComponent>,
    ) -> wasmtime::Result<bool> {
        let (player, inventory, title) = accessor.with(|mut host| -> wasmtime::Result<_> {
            let state = host.get();
            let inventory = state.take(inventory)?;
            let title = state.take(title)?;
            Ok((state.get(&player)?.clone(), inventory, title))
        })?;

        let inventory: Arc<dyn Inventory> = match inventory {
            InventoryProvider::Generic(inventory) => inventory,
            InventoryProvider::PlayerEnderChest(owner) => owner.ender_chest_inventory().clone(),
            InventoryProvider::PlayerMain(_) => return Ok(false),
        };
        let create_screen = match inventory.size() {
            5 => create_hopper,
            9 => create_generic_3x3,
            27 => create_generic_9x3,
            54 => create_generic_9x6,
            _ => return Ok(false),
        };

        run_blocking(accessor, move || {
            player.increment_screen_handler_sync_id();
            let sync_id = player.screen_handler_sync_id.load(Ordering::Relaxed);
            let screen_handler = create_screen(sync_id, player.inventory(), inventory, &*player);
            player.open_handled_screen_direct(
                Arc::new(std::sync::Mutex::new(screen_handler)),
                &title,
            );
            true
        })
        .await
    }

    async fn open_ender_chest(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;

        run_blocking(accessor, move || {
            player.open_ender_chest();
        })
        .await
    }

    async fn hide_player(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        other: Resource<Player>,
    ) -> wasmtime::Result<()> {
        let other = accessor.take_res(other)?;
        let player = accessor.get_res(&player)?;

        run_blocking(accessor, move || player.hide_player(other.gameprofile.id)).await
    }

    async fn show_player(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        other: Resource<Player>,
    ) -> wasmtime::Result<()> {
        let other = accessor.take_res(other)?;
        let player = accessor.get_res(&player)?;

        run_blocking(accessor, move || player.show_player(other.gameprofile.id)).await
    }

    async fn set_gamemode(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        mode: lodatium::plugin::common::GameMode,
    ) -> wasmtime::Result<bool> {
        let player = accessor.get_res(&player)?;
        let mode = from_wasm_game_mode(mode);

        run_blocking(accessor, move || player.set_gamemode(mode)).await
    }

    async fn set_permission_level(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        level: lodatium::plugin::permission::PermissionLevel,
    ) -> wasmtime::Result<()> {
        let (player, server) = accessor.with(|mut host| -> wasmtime::Result<_> {
            let state = host.get();
            Ok((
                state.get(&player)?.clone(),
                state.require_server().cloned()?,
            ))
        })?;
        let level = from_wit_permission_level(level);

        run_blocking(accessor, move || {
            let command_dispatcher = server.command_dispatcher.load();
            player.set_permission_lvl(&server, level, &command_dispatcher);
        })
        .await
    }

    async fn has_permission(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        node: String,
    ) -> wasmtime::Result<bool> {
        let (player, server) = accessor.with(|mut host| -> wasmtime::Result<_> {
            let state = host.get();
            Ok((
                state.get(&player)?.clone(),
                state.require_server().cloned()?,
            ))
        })?;

        run_blocking(accessor, move || player.has_permission(&server, &node)).await
    }

    async fn add_effect(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        effect: lodatium::plugin::status_effect::StatusEffectInstance,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;
        let effect_type = super::status_effect::from_wasm_status_effect_type(effect.effect_type);
        let Some(status_effect) =
            lodatium_data::effect::StatusEffect::from_name(effect_type.to_name())
        else {
            return Ok(());
        };
        let effect = lodatium_data::potion::Effect {
            effect_type: status_effect,
            duration: effect.duration as i32,
            amplifier: effect.amplifier,
            ambient: effect.ambient,
            show_particles: effect.show_particles,
            show_icon: effect.show_icon,
            blend: false,
        };

        run_blocking(accessor, move || {
            player.add_effect(effect);
        })
        .await
    }

    async fn add_post_effect(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        effect: String,
    ) -> wasmtime::Result<bool> {
        let player = accessor.get_res(&player)?;
        Ok(player.add_post_effect(effect))
    }

    async fn remove_post_effect(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        effect: String,
    ) -> wasmtime::Result<bool> {
        let player = accessor.get_res(&player)?;
        Ok(player.remove_post_effect(&effect))
    }

    async fn clear_post_effects(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
    ) -> wasmtime::Result<u32> {
        let player = accessor.get_res(&player)?;
        Ok(player.clear_post_effects() as u32)
    }

    async fn send_post_effects(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;
        player.send_post_effects();
        Ok(())
    }

    async fn heal(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        amount: f32,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;

        run_blocking(accessor, move || player.heal(amount)).await
    }

    async fn damage(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        amount: f32,
        damage_type: WitDamageType,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;
        let damage_type = from_wit_damage_type(damage_type);

        run_blocking(accessor, move || {
            player.damage(&*player, amount, damage_type);
        })
        .await
    }

    async fn kill(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;

        run_blocking(accessor, move || player.kill()).await
    }

    async fn teleport(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        position: lodatium::plugin::common::Position,
        yaw: Option<f32>,
        pitch: Option<f32>,
        world: Resource<World>,
    ) -> wasmtime::Result<()> {
        let (player, world) = accessor.with(|mut host| -> wasmtime::Result<_> {
            let state = host.get();
            Ok((state.get(&player)?.clone(), state.take(world)?))
        })?;
        let position = from_wasm_position(position);

        // TODO: relative teleport flags and taking passengers along.
        run_blocking(accessor, move || {
            player.teleport_with_cause(
                position,
                yaw,
                pitch,
                world,
                lodatium_core::plugin::player::player_teleport::TeleportCause::Plugin,
            );
        })
        .await
    }

    async fn teleport_world(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        world: Resource<World>,
        position: lodatium::plugin::common::Position,
        yaw: Option<f32>,
        pitch: Option<f32>,
    ) -> wasmtime::Result<()> {
        let (player, world) = accessor.with(|mut host| -> wasmtime::Result<_> {
            let state = host.get();
            Ok((state.get(&player)?.clone(), state.take(world)?))
        })?;
        let position = from_wasm_position(position);
        let runtime = tokio::runtime::Handle::current();
        let level_info = world.level_info.load();
        let yaw = yaw.unwrap_or(level_info.spawn_yaw);
        let pitch = pitch.unwrap_or(level_info.spawn_pitch);
        drop(level_info);

        run_blocking(accessor, move || {
            runtime.block_on(player.teleport_world_with_cause(
                world,
                position,
                Some(yaw),
                Some(pitch),
                lodatium_core::plugin::player::player_teleport::TeleportCause::Plugin,
            ));
        })
        .await
    }

    async fn respawn(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;
        let runtime = tokio::runtime::Handle::current();

        run_blocking(accessor, move || runtime.block_on(player.respawn())).await
    }

    async fn open_gui(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        gui: Resource<lodatium::plugin::gui::Gui>,
    ) -> wasmtime::Result<()> {
        let (player, gui) = accessor.with(|mut host| -> wasmtime::Result<_> {
            let state = host.get();
            let gui = state.take(gui)?;
            Ok((state.get(&player)?.clone(), gui))
        })?;

        let (window_type, inventory, allow_grab_items, allow_put_items, title) = (async move {
            let gui = gui.lock().await;
            (
                gui.window_type,
                gui.inventory.clone(),
                gui.allow_grab_items,
                gui.allow_put_items,
                gui.title.clone(),
            )
        })
        .await;

        run_blocking(accessor, move || {
            player.increment_screen_handler_sync_id();
            let sync_id = player.screen_handler_sync_id.load(Ordering::Relaxed);
            let screen_handler: Arc<
                std::sync::Mutex<dyn lodatium_inventory::screen_handler::ScreenHandler>,
            > = Arc::new(std::sync::Mutex::new(PluginScreenHandler::new(
                sync_id,
                window_type,
                player.inventory(),
                &inventory,
                allow_grab_items,
                allow_put_items,
            )));
            player.open_handled_screen_direct(screen_handler, &title);
        })
        .await
    }

    async fn close_inventory(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;
        run_blocking(accessor, move || {
            player.close_handled_screen();
        })
        .await
    }

    async fn drop_held_item(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        drop_all: bool,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;
        run_blocking(accessor, move || {
            player.drop_held_item(drop_all);
        })
        .await
    }

    async fn drop_item(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        item: Resource<WitHostItemStack>,
    ) -> wasmtime::Result<()> {
        let stack = accessor.take_res(item)?.lock().await.clone();
        if stack.is_empty() {
            return Ok(());
        }
        let player = accessor.get_res(&player)?;
        run_blocking(accessor, move || {
            player.drop_item(stack);
        })
        .await
    }

    async fn ban(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        options: lodatium::plugin::player::BanPlayerOptions,
    ) -> wasmtime::Result<()> {
        let lodatium::plugin::player::BanPlayerOptions {
            reason,
            source,
            expires_at_utc,
            duration_seconds,
            kick_if_online,
            log_to_console,
        } = options;
        let (player, server, reason) = accessor.with(|mut host| -> wasmtime::Result<_> {
            let state = host.get();
            Ok((
                state.get(&player)?.clone(),
                state.require_server().cloned()?,
                reason.map(|t| state.take(t)).transpose()?,
            ))
        })?;
        let expires = parse_ban_expiry(expires_at_utc, duration_seconds);

        run_blocking(accessor, move || {
            player.ban_explicit(
                &server,
                reason,
                source,
                expires,
                kick_if_online,
                log_to_console,
            );
        })
        .await
    }

    async fn ban_ip(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        options: lodatium::plugin::player::BanIpOptions,
    ) -> wasmtime::Result<()> {
        let lodatium::plugin::player::BanIpOptions {
            reason,
            source,
            expires_at_utc,
            duration_seconds,
            kick_matching_players,
            log_to_console,
        } = options;
        let (player, server, reason) = accessor.with(|mut host| -> wasmtime::Result<_> {
            let state = host.get();
            Ok((
                state.get(&player)?.clone(),
                state.require_server().cloned()?,
                reason.map(|t| state.take(t)).transpose()?,
            ))
        })?;
        let expires = parse_ban_expiry(expires_at_utc, duration_seconds);

        run_blocking(accessor, move || {
            player.ban_ip_explicit(
                &server,
                reason,
                source,
                expires,
                kick_matching_players,
                log_to_console,
            );
        })
        .await
    }

    async fn set_food_level(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        level: u8,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;

        run_blocking(accessor, move || player.set_food_level(level)).await
    }

    async fn set_experience_level(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        level: i32,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;

        run_blocking(accessor, move || player.set_experience_level(level, true)).await
    }

    async fn set_experience_progress(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        progress: f32,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;

        run_blocking(accessor, move || {
            player.set_experience(
                player.experience_level.load(Ordering::Relaxed),
                progress,
                player.experience_points.load(Ordering::Relaxed),
            );
        })
        .await
    }

    async fn set_experience_points(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        points: i32,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;

        run_blocking(accessor, move || {
            player.set_experience(
                player.experience_level.load(Ordering::Relaxed),
                player.experience_progress.load(),
                points,
            );
        })
        .await
    }

    async fn add_experience_levels(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        levels: i32,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;

        run_blocking(accessor, move || player.add_experience_levels(levels)).await
    }

    async fn add_experience_points(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        points: i32,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;

        run_blocking(accessor, move || player.add_experience_points(points)).await
    }

    async fn award_advancement_criterion(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        advancement_id: String,
        criterion: String,
    ) -> wasmtime::Result<bool> {
        let player = accessor.get_res(&player)?;

        run_blocking(accessor, move || {
            let (advancement, result) = {
                let mut guard = player.advancements.lock_ignore_poison();
                let Some(advancement) = guard.manager.get_advancement_by_str(&advancement_id)
                else {
                    return false;
                };
                let result = guard.award(&advancement, &criterion);
                (advancement, result)
            };

            PlayerAdvancement::finish_award(&player, &advancement, result);
            if result.awarded() {
                let mut guard = player.advancements.lock_ignore_poison();
                guard.flush_dirty(&player, true);
            }
            result.awarded()
        })
        .await
    }

    async fn award_advancement(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<Player>,
        advancement_id: String,
    ) -> wasmtime::Result<bool> {
        let player = accessor.get_res(&player)?;

        run_blocking(accessor, move || {
            let (advancement, result) = {
                let mut guard = player.advancements.lock_ignore_poison();
                let Some(advancement) = guard.manager.get_advancement_by_str(&advancement_id)
                else {
                    return false;
                };
                let progress = guard.progress.get_mut_or_start_progress(&advancement);
                if progress.is_done() {
                    return false;
                }
                let remaining: Vec<Arc<str>> = progress.get_remaining_criteria().collect();
                let mut result = AdvancementAward::default();
                for criterion in remaining {
                    result = result.combine(guard.award(&advancement, &criterion));
                }
                (advancement, result)
            };

            PlayerAdvancement::finish_award(&player, &advancement, result);
            if result.awarded() {
                let mut guard = player.advancements.lock_ignore_poison();
                guard.flush_dirty(&player, true);
            }
            result.awarded()
        })
        .await
    }
}

impl lodatium::plugin::player::HostJavaPlayer for PluginHostState {
    fn get_version(
        &mut self,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
    ) -> wasmtime::Result<lodatium::plugin::player::JavaMinecraftVersion> {
        let player = self.get(&player)?.clone();

        let client = player
            .client
            .java()
            .ok_or_else(|| wasmtime::Error::msg("Not a java player"))?;
        Ok(to_wasm_java_version(client.version.load()))
    }

    fn get_connection_id(
        &mut self,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
    ) -> wasmtime::Result<u64> {
        let player = self.get(&player)?.clone();

        let client = player
            .client
            .java()
            .ok_or_else(|| wasmtime::Error::msg("Not a java player"))?;
        Ok(client.id)
    }

    fn send_raw_packet(
        &mut self,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
        packet_id: i32,
        payload: Vec<u8>,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?.clone();

        let client = player
            .client
            .java()
            .ok_or_else(|| wasmtime::Error::msg("Not a java player"))?;
        client.try_enqueue_raw_packet_direct(packet_id, &payload);
        Ok(())
    }

    fn get_brand(
        &mut self,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
    ) -> wasmtime::Result<String> {
        let player = self.get(&player)?.clone();

        let client = player
            .client
            .java()
            .ok_or_else(|| wasmtime::Error::msg("Not a java player"))?;
        Ok(client.brand.load().as_ref().clone().unwrap_or_default())
    }

    fn get_server_address(
        &mut self,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
    ) -> wasmtime::Result<String> {
        let player = self.get(&player)?.clone();

        let client = player
            .client
            .java()
            .ok_or_else(|| wasmtime::Error::msg("Not a java player"))?;
        Ok(client.server_address.clone())
    }

    fn get_settings(
        &mut self,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
    ) -> wasmtime::Result<lodatium::plugin::player::JavaPlayerSettings> {
        let player = self.get(&player)?.clone();

        let config = player.config.load();
        let mask = config.skin_parts;
        let mut parts = SkinParts::empty();
        if mask & 0x01 != 0 {
            parts |= SkinParts::CAPE;
        }
        if mask & 0x02 != 0 {
            parts |= SkinParts::JACKET;
        }
        if mask & 0x04 != 0 {
            parts |= SkinParts::LEFT_SLEEVE;
        }
        if mask & 0x08 != 0 {
            parts |= SkinParts::RIGHT_SLEEVE;
        }
        if mask & 0x10 != 0 {
            parts |= SkinParts::LEFT_PANTS_LEG;
        }
        if mask & 0x20 != 0 {
            parts |= SkinParts::RIGHT_PANTS_LEG;
        }
        if mask & 0x40 != 0 {
            parts |= SkinParts::HAT;
        }

        Ok(lodatium::plugin::player::JavaPlayerSettings {
            locale: config.locale.clone(),
            view_distance: config.view_distance.get(),
            chat_mode: to_wasm_chat_mode(&config.chat_mode),
            chat_colors: config.chat_colors,
            skin_parts: parts,
            main_hand: match config.main_hand {
                lodatium_util::Hand::Left => lodatium::plugin::common::Hand::Left,
                lodatium_util::Hand::Right => lodatium::plugin::common::Hand::Right,
            },
            text_filtering: config.text_filtering,
            server_listing: config.server_listing,
        })
    }

    fn get_scoreboard(
        &mut self,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
    ) -> wasmtime::Result<Resource<lodatium::plugin::scoreboard::Scoreboard>> {
        let player = self.get(&player)?.clone();
        self.add(crate::state::ScoreboardProvider::Player(player))
    }

    fn reset_scoreboard(
        &mut self,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?.clone();
        player.reset_scoreboard();
        Ok(())
    }

    fn send_game_event(
        &mut self,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
        event: lodatium::plugin::player::ClientGameEvent,
        value: f32,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?.clone();

        let internal_event = from_wit_client_game_event(event);
        player.send_game_event(internal_event, value);
        Ok(())
    }

    fn send_entity_status(
        &mut self,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
        entity_id: i32,
        status: lodatium::plugin::entity_statuses::EntityStatus,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?.clone();

        // SAFETY: The WIT enum variants and discriminants are 1:1 generated from entity_statuses.json
        let internal_status: lodatium_data::entity_status::EntityStatus =
            unsafe { std::mem::transmute(status as u8) };
        let packet = lodatium_protocol::java::client::play::CEntityStatus::new(
            entity_id,
            internal_status as u8 as i8,
        );
        player.try_send_client_packet(&packet);
        Ok(())
    }

    fn send_raw_packet_data_unobserved(
        &mut self,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
        data: Vec<u8>,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?.clone();
        let client = player
            .client
            .java()
            .ok_or_else(|| wasmtime::Error::msg("Not a java player"))?;
        client.try_enqueue_packet_data_unobserved(bytes::Bytes::from(data));
        Ok(())
    }

    fn drop(
        &mut self,
        rep: Resource<lodatium::plugin::player::JavaPlayer>,
    ) -> wasmtime::Result<()> {
        self.drop(rep)
    }
}

impl lodatium::plugin::player::HostJavaPlayerWithStore<PluginHostState>
    for HasSelf<PluginHostState>
{
    async fn send_packet(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
        packet: lodatium::plugin::java_packets::ClientboundPacket,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;

        let client = player
            .client
            .java()
            .ok_or_else(|| wasmtime::Error::msg("Not a java player"))?;
        if let Some(bytes) = crate::generated_packets::serialize_java_packet(
            &packet,
            lodatium_data::packet::CURRENT_MC_VERSION,
        ) {
            client.try_enqueue_packet_data(bytes);
        }
        Ok(())
    }

    async fn send_custom_payload(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
        channel: String,
        data: Vec<u8>,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?.clone();

        if let lodatium_core::net::ClientPlatform::Java(_) = player.client.as_ref() {
            player
                .send_client_packet(&lodatium_protocol::java::client::play::CCustomPayload::new(
                    &channel, &data,
                ))
                .await;
        }
        Ok(())
    }

    async fn send_resource_pack(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
        pack: lodatium::plugin::player::JavaResourcePack,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;

        let uuid = Uuid::from_wit(&pack.id);
        let prompt_message = pack
            .prompt_message
            .map(|t| accessor.take_res(t))
            .transpose()?;

        if let lodatium_core::net::ClientPlatform::Java(client) = player.client.as_ref() {
            client.try_send_packet(
                &lodatium_protocol::java::client::play::CAddResourcePack::new(
                    &uuid,
                    &pack.url,
                    &pack.hash,
                    pack.forced,
                    prompt_message,
                ),
            );
        }
        Ok(())
    }

    async fn remove_resource_pack(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
        id: lodatium::plugin::uuid::Uuid,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;

        let uuid = Uuid::from_wit(&id);

        if let lodatium_core::net::ClientPlatform::Java(client) = player.client.as_ref() {
            client.try_send_packet(
                &lodatium_protocol::java::client::play::CRemoveResourcePack::new(Some(&uuid)),
            );
        }
        Ok(())
    }

    async fn clear_resource_packs(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?;

        if let lodatium_core::net::ClientPlatform::Java(client) = player.client.as_ref() {
            client.try_send_packet(
                &lodatium_protocol::java::client::play::CRemoveResourcePack::new(None),
            );
        }
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    async fn show_dialog(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
        dialog: Dialog,
    ) -> wasmtime::Result<()> {
        let (player, protocol_dialog) = accessor.with(|mut host| -> wasmtime::Result<_> {
            let state = host.get();
            let player = state.get(&player)?.clone();
            let protocol_dialog = super::events::dialog::protocol_dialog_from_wasm(state, &dialog);
            Ok((player, protocol_dialog))
        })?;

        let operation = async move {
            let mut protocol_dialog = protocol_dialog;
            if let Some(server) = player.world().server.upgrade() {
                let mut event =
                    lodatium_core::plugin::api::events::dialog::dialog_show::DialogShowEvent::new(
                        player.clone(),
                        protocol_dialog,
                    );
                event = server.plugin_manager.fire(&server, event).await;
                if event.cancelled {
                    return Ok(());
                }
                protocol_dialog = event.dialog;
            }

            if let lodatium_core::net::ClientPlatform::Java(client) = player.client.as_ref() {
                match client.connection_state.load() {
                    lodatium_protocol::ConnectionState::Config => {
                        client.try_send_packet(
                            &lodatium_protocol::java::client::config::CConfigShowDialog::new(
                                lodatium_protocol::IdOr::Value(DialogNBT::from_dialog(
                                    &protocol_dialog,
                                )),
                            ),
                        );
                    }
                    lodatium_protocol::ConnectionState::Play => {
                        client.try_send_packet(
                            &lodatium_protocol::java::client::play::CPlayShowDialog::new(
                                lodatium_protocol::IdOr::Value(DialogNBT::from_dialog(
                                    &protocol_dialog,
                                )),
                            ),
                        );
                    }
                    _ => {}
                }
            }

            Ok(())
        };

        in_active_context(accessor, operation).await?
    }

    async fn clear_dialog(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
    ) -> wasmtime::Result<()> {
        let player = accessor.with(|mut host| -> wasmtime::Result<_> {
            let state = host.get();
            let player = state.get(&player)?.clone();
            Ok(player)
        })?;

        let operation = async move {
            if let Some(server) = player.world().server.upgrade() {
                let mut event =
                    lodatium_core::plugin::api::events::dialog::dialog_clear::DialogClearEvent::new(
                        player.clone(),
                    );
                event = server.plugin_manager.fire(&server, event).await;
                if event.cancelled {
                    return Ok(());
                }
            }

            if let lodatium_core::net::ClientPlatform::Java(client) = player.client.as_ref() {
                match client.connection_state.load() {
                    lodatium_protocol::ConnectionState::Config => {
                        client.try_send_packet(
                            &lodatium_protocol::java::client::config::CConfigClearDialog::new(),
                        );
                    }
                    lodatium_protocol::ConnectionState::Play => {
                        client.try_send_packet(
                            &lodatium_protocol::java::client::play::CPlayClearDialog::new(),
                        );
                    }
                    _ => {}
                }
            }

            Ok(())
        };

        in_active_context(accessor, operation).await?
    }

    async fn kick(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<lodatium::plugin::player::JavaPlayer>,
        options: lodatium::plugin::player::JavaKickOptions,
    ) -> wasmtime::Result<()> {
        let (player, reason) = accessor.with(|mut host| -> wasmtime::Result<_> {
            let state = host.get();
            let player = state.get(&player)?.clone();
            let reason = state.take(options.reason)?;
            Ok((player, reason))
        })?;

        if options.log_to_console {
            tracing::info!(
                "Kicking Java player {} ({}): {}",
                player.gameprofile.name,
                player.gameprofile.id,
                reason.clone().to_pretty_console()
            );
        }

        let operation = async move {
            if let Some(server) = player.world().server.upgrade()
                && let Some(player_arc) = player.world().get_player_by_uuid(player.gameprofile.id)
            {
                let mut event =
                    lodatium_core::plugin::api::events::player::player_kick::PlayerKickEvent::new(
                        player_arc,
                        reason.clone().to_pretty_console(),
                    );
                event = server.plugin_manager.fire(&server, event).await;
                if event.cancelled {
                    return Ok(());
                }
            }

            let send_packet = options.teardown_policy
                != lodatium::plugin::player::SocketTeardownPolicy::DropConnection;
            if let lodatium_core::net::ClientPlatform::Java(java) = player.client.as_ref() {
                java.kick_explicit(&reason, send_packet).await;
            }

            Ok(())
        };

        in_active_context(accessor, operation).await?
    }
}

impl lodatium::plugin::player::HostBedrockPlayer for PluginHostState {
    fn get_version(
        &mut self,
        player: Resource<lodatium::plugin::player::BedrockPlayer>,
    ) -> wasmtime::Result<lodatium::plugin::player::BedrockMinecraftVersion> {
        let player = self.get(&player)?;

        if let lodatium_core::net::ClientPlatform::Bedrock(client) = player.client.as_ref() {
            Ok(to_wasm_bedrock_version(client.version.load()))
        } else {
            Ok(lodatium::plugin::player::BedrockMinecraftVersion::Unknown)
        }
    }

    fn get_protocol_version(
        &mut self,
        player: Resource<lodatium::plugin::player::BedrockPlayer>,
    ) -> wasmtime::Result<u32> {
        let player = self.get(&player)?;

        if let lodatium_core::net::ClientPlatform::Bedrock(client) = player.client.as_ref() {
            Ok(client.protocol_version.load(Ordering::Relaxed))
        } else {
            Ok(0)
        }
    }

    fn get_connection_id(
        &mut self,
        player: Resource<lodatium::plugin::player::BedrockPlayer>,
    ) -> wasmtime::Result<u64> {
        let player = self.get(&player)?;

        if let lodatium_core::net::ClientPlatform::Bedrock(client) = player.client.as_ref() {
            Ok(client.id)
        } else {
            Ok(0)
        }
    }

    fn send_raw_packet(
        &mut self,
        player: Resource<lodatium::plugin::player::BedrockPlayer>,
        packet_id: u16,
        payload: Vec<u8>,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?.clone();

        if let lodatium_core::net::ClientPlatform::Bedrock(client) = player.client.as_ref() {
            client.try_enqueue_raw_packet_direct(packet_id, &payload);
        }
        Ok(())
    }

    fn get_ability(
        &mut self,
        player: Resource<lodatium::plugin::player::BedrockPlayer>,
        ability: lodatium::plugin::player::BedrockAbility,
    ) -> wasmtime::Result<bool> {
        let player = self.get(&player)?.clone();

        let ability = from_wasm_bedrock_ability(ability);
        let abilities = player.abilities.lock_ignore_poison();

        match ability {
            lodatium_protocol::bedrock::client::update_abilities::Ability::Build
            | lodatium_protocol::bedrock::client::update_abilities::Ability::Mine => {
                Ok(abilities.allow_modify_world)
            }
            lodatium_protocol::bedrock::client::update_abilities::Ability::Invulnerable => {
                Ok(abilities.invulnerable)
            }
            lodatium_protocol::bedrock::client::update_abilities::Ability::Flying => {
                Ok(abilities.flying)
            }
            lodatium_protocol::bedrock::client::update_abilities::Ability::MayFly => {
                Ok(abilities.allow_flying)
            }
            lodatium_protocol::bedrock::client::update_abilities::Ability::Instabuild => {
                Ok(abilities.creative)
            }
            _ => Ok(false), // Most Bedrock-specific abilities aren't tracked in generic Abilities struct yet
        }
    }

    fn set_ability(
        &mut self,
        player: Resource<lodatium::plugin::player::BedrockPlayer>,
        ability: lodatium::plugin::player::BedrockAbility,
        value: bool,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?.clone();

        let ability = from_wasm_bedrock_ability(ability);
        {
            let mut abilities = player.abilities.lock_ignore_poison();
            match ability {
                lodatium_protocol::bedrock::client::update_abilities::Ability::Build
                | lodatium_protocol::bedrock::client::update_abilities::Ability::Mine => {
                    abilities.allow_modify_world = value;
                }
                lodatium_protocol::bedrock::client::update_abilities::Ability::Invulnerable => {
                    abilities.invulnerable = value;
                }
                lodatium_protocol::bedrock::client::update_abilities::Ability::Flying => {
                    abilities.flying = value;
                }
                lodatium_protocol::bedrock::client::update_abilities::Ability::MayFly => {
                    abilities.allow_flying = value;
                }
                lodatium_protocol::bedrock::client::update_abilities::Ability::Instabuild => {
                    abilities.creative = value;
                }
                _ => {} // Not supported yet
            }
        };
        player.send_abilities_update();
        Ok(())
    }

    fn get_status_flag(
        &mut self,
        player: Resource<lodatium::plugin::player::BedrockPlayer>,
        flag: lodatium::plugin::player::BedrockStatusFlag,
    ) -> wasmtime::Result<bool> {
        let player = self.get(&player)?.clone();

        let flag_index = from_wasm_bedrock_status_flag(flag);
        if flag_index < 64 {
            let flags = player
                .living_entity
                .entity
                .bedrock_flags
                .load(Ordering::Relaxed);
            Ok((flags & (1 << flag_index)) != 0)
        } else {
            let flags = player
                .living_entity
                .entity
                .bedrock_flags_two
                .load(Ordering::Relaxed);
            Ok((flags & (1 << (flag_index - 64))) != 0)
        }
    }

    fn get_settings(
        &mut self,
        player: Resource<lodatium::plugin::player::BedrockPlayer>,
    ) -> wasmtime::Result<lodatium::plugin::player::BedrockPlayerSettings> {
        let player = self.get(&player)?.clone();

        if let lodatium_core::net::ClientPlatform::Bedrock(client) = player.client.as_ref() {
            let data = client.client_data.load();
            (**data).as_ref().map_or_else(
                || Err(wasmtime::Error::msg("client data not available")),
                |data| {
                    Ok(lodatium::plugin::player::BedrockPlayerSettings {
                        game_version: data.game_version.clone(),
                        device_os: to_wasm_bedrock_device_os(data.device_os),
                        device_id: data.device_id.clone(),
                        device_model: data.device_model.clone(),
                        language_code: data.language_code.clone(),
                        current_input_mode: to_wasm_bedrock_input_mode(data.current_input_mode),
                        default_input_mode: to_wasm_bedrock_input_mode(data.default_input_mode),
                        ui_profile: to_wasm_bedrock_ui_profile(data.ui_profile),
                        gui_scale: data.gui_scale,
                        is_editor_mode: data.client_is_editor_capable,
                        max_view_distance: data.max_view_distance,
                        memory_tier: data.memory_tier,
                        graphics_mode: to_wasm_bedrock_graphics_mode(data.graphics_mode),
                        playfab_id: data.play_fab_id.clone(),
                        client_random_id: data.client_random_id,
                        platform_offline_id: data.platform_offline_id.clone(),
                        platform_online_id: data.platform_online_id.clone(),
                        skin_id: data.skin_id.clone(),
                        arm_size: data.arm_size.clone(),
                        is_persona_skin: data.persona_skin,
                        is_premium_skin: data.premium_skin,
                        is_trusted_skin: data.trusted_skin,
                    })
                },
            )
        } else {
            Err(wasmtime::Error::msg("not a bedrock player"))
        }
    }

    fn get_scoreboard(
        &mut self,
        player: Resource<lodatium::plugin::player::BedrockPlayer>,
    ) -> wasmtime::Result<Resource<lodatium::plugin::scoreboard::BedrockScoreboard>> {
        let player = self.get(&player)?.clone();
        self.add(player)
    }

    fn reset_scoreboard(
        &mut self,
        player: Resource<lodatium::plugin::player::BedrockPlayer>,
    ) -> wasmtime::Result<()> {
        let player = self.get(&player)?.clone();
        player.reset_scoreboard();
        Ok(())
    }

    fn drop(
        &mut self,
        rep: Resource<lodatium::plugin::player::BedrockPlayer>,
    ) -> wasmtime::Result<()> {
        self.drop(rep)
    }
}

impl lodatium::plugin::player::HostBedrockPlayerWithStore<PluginHostState>
    for HasSelf<PluginHostState>
{
    async fn set_status_flag(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<lodatium::plugin::player::BedrockPlayer>,
        flag: lodatium::plugin::player::BedrockStatusFlag,
        value: bool,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?.clone();

        let flag_index = from_wasm_bedrock_status_flag(flag);
        if flag_index < 64 {
            let mut flags = player
                .living_entity
                .entity
                .bedrock_flags
                .load(Ordering::Relaxed);
            if value {
                flags |= 1 << flag_index;
            } else {
                flags &= !(1 << flag_index);
            }
            player
                .living_entity
                .entity
                .bedrock_flags
                .store(flags, Ordering::Relaxed);
        } else {
            let mut flags = player
                .living_entity
                .entity
                .bedrock_flags_two
                .load(Ordering::Relaxed);
            if value {
                flags |= 1 << (flag_index - 64);
            } else {
                flags &= !(1 << (flag_index - 64));
            }
            player
                .living_entity
                .entity
                .bedrock_flags_two
                .store(flags, Ordering::Relaxed);
        }

        let mut metadata = SyncedActorDataList(std::collections::HashMap::new());
        metadata.set(
            entity_data_key::FLAGS,
            MetadataValue::Int64(
                player
                    .living_entity
                    .entity
                    .bedrock_flags
                    .load(Ordering::Relaxed),
            ),
        );
        metadata.set(
            entity_data_key::FLAGS_TWO,
            MetadataValue::Int64(
                player
                    .living_entity
                    .entity
                    .bedrock_flags_two
                    .load(Ordering::Relaxed),
            ),
        );

        let packet = CSetActorData {
            target_runtime_id: VarULong(player.get_entity().entity_id as u64),
            actor_data: metadata,
            synced_properties: PropertySyncData {
                int_entries_list: std::collections::HashMap::new(),
                float_entries_list: std::collections::HashMap::new(),
            },
            tick: VarULong(0),
        };

        if let lodatium_core::net::ClientPlatform::Bedrock(client) = player.client.as_ref() {
            in_active_context(accessor, client.send_packet(&packet)).await?;
        }

        Ok(())
    }

    async fn send_packet(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<lodatium::plugin::player::BedrockPlayer>,
        packet: lodatium::plugin::bedrock_packets::ClientboundPacket,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?.clone();

        if let Some(bytes) = crate::generated_packets::serialize_bedrock_packet(&packet) {
            in_active_context(accessor, player.client.send_packet_now_data(bytes)).await?;
        }
        Ok(())
    }

    async fn open_form(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<lodatium::plugin::player::BedrockPlayer>,
        form: Form,
    ) -> wasmtime::Result<u32> {
        let player = accessor.get_res(&player)?.clone();

        if let lodatium_core::net::ClientPlatform::Bedrock(client) = player.client.as_ref() {
            let form_id = client.next_form_id.fetch_add(1, Ordering::Relaxed);

            let locale_str = player.config.load().locale.clone();
            let locale = Locale::from_str(&locale_str).unwrap_or(Locale::EnUs);

            let form_json = match form {
                Form::Simple(simple) => {
                    accessor.with(|mut host| host.get().serialize_simple_form(simple, locale))
                }
                Form::Modal(modal) => {
                    accessor.with(|mut host| host.get().serialize_modal_form(modal, locale))
                }
                Form::Custom(custom) => {
                    accessor.with(|mut host| host.get().serialize_custom_form(custom, locale))
                }
            };

            let packet = CModalFormRequest {
                form_id: lodatium_protocol::codec::var_uint::VarUInt(form_id),
                form_ui_json: form_json.to_string(),
            };
            in_active_context(accessor, client.send_packet(&packet)).await?;

            Ok(form_id)
        } else {
            Ok(0)
        }
    }

    async fn send_resource_packs_info(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<lodatium::plugin::player::BedrockPlayer>,
        info: lodatium::plugin::player::BedrockResourcePacksInfo,
    ) -> wasmtime::Result<()> {
        let player = accessor.get_res(&player)?.clone();

        if let lodatium_core::net::ClientPlatform::Bedrock(client) = player.client.as_ref() {
            let entries = info
                .packs
                .into_iter()
                .map(
                    |p| lodatium_protocol::bedrock::client::resource_packs_info::PackInfoData {
                        pack_id_version: PackIdVersion::new(Uuid::from_wit(&p.id), p.version),
                        pack_size: p.size,
                        cdn_url: p.download_url,
                        content_key: p.content_key.unwrap_or_default(),
                        subpack_name: p.sub_pack_name.unwrap_or_default(),
                        content_identity: p.content_id.unwrap_or_default(),
                        has_scripts: p.has_scripts,
                        is_addon_pack: p.addon_pack,
                        is_ray_tracing_capable: p.rtx_enabled,
                    },
                )
                .collect();

            let world_template_id = info
                .world_template_id
                .map_or_else(uuid::Uuid::nil, |id| Uuid::from_wit(&id));

            let packs_info =
                lodatium_protocol::bedrock::client::resource_packs_info::CResourcePacksInfo {
                    resource_pack_required: info.required,
                    has_addon_packs: info.has_addon_packs,
                    has_scripts: info.has_scripts,
                    force_disable_vibrant_visuals: info.is_vibrant_visuals_force_disabled,
                    world_template_id_and_version: PackIdVersion::new(
                        world_template_id,
                        info.world_template_version.unwrap_or_default(),
                    ),
                    resource_packs: entries,
                };

            in_active_context(accessor, client.send_packet(&packs_info)).await?;
        }
        Ok(())
    }
    async fn kick(
        accessor: &Accessor<PluginHostState, Self>,
        player: Resource<lodatium::plugin::player::BedrockPlayer>,
        options: lodatium::plugin::player::BedrockKickOptions,
    ) -> wasmtime::Result<()> {
        let player = accessor.with(|mut host| -> wasmtime::Result<_> {
            let state = host.get();
            let player = state.get(&player)?.clone();
            Ok(player)
        })?;

        let disconnect_reason = from_wasm_bedrock_disconnect_reason(options.reason);
        if options.log_to_console {
            tracing::info!(
                "Kicking Bedrock player {} ({}) [Reason: {:?}]: {}",
                player.gameprofile.name,
                player.gameprofile.id,
                disconnect_reason,
                options.message
            );
        }

        let operation = async move {
            if let Some(server) = player.world().server.upgrade()
                && let Some(player_arc) = player.world().get_player_by_uuid(player.gameprofile.id)
            {
                let mut event =
                    lodatium_core::plugin::api::events::player::player_kick::PlayerKickEvent::new(
                        player_arc,
                        options.message.clone(),
                    );
                event = server.plugin_manager.fire(&server, event).await;
                if event.cancelled {
                    return Ok(());
                }
            }

            let send_packet = options.teardown_policy
                != lodatium::plugin::player::SocketTeardownPolicy::DropConnection;
            if let lodatium_core::net::ClientPlatform::Bedrock(bedrock) = player.client.as_ref() {
                bedrock
                    .kick_explicit(
                        disconnect_reason,
                        options.message,
                        options.skip_message,
                        options.filtered_message,
                        send_packet,
                    )
                    .await;
            }

            Ok(())
        };

        in_active_context(accessor, operation).await?
    }
}
