use std::sync::Arc;

use lodatium_core::data::datapack::advancement_loader::DynamicAdvancement;
use lodatium_core::server::Server;
use lodatium_data::advancement_data::FrameType;

use crate::lodatium::plugin::advancement::{
    AdvancementDisplay as WitAdvancementDisplay, AdvancementInfo as WitAdvancementInfo,
    FrameType as WitFrameType,
};
use crate::state::PluginHostState;

#[must_use]
pub fn find_advancement(server: &Server, id: &str) -> Option<Arc<DynamicAdvancement>> {
    server.advancement_manager.get_advancement_by_str(id)
}

#[must_use]
pub const fn to_wasm_frame_type(frame: FrameType) -> WitFrameType {
    match frame {
        FrameType::Task => WitFrameType::Task,
        FrameType::Challenge => WitFrameType::Challenge,
        FrameType::Goal => WitFrameType::Goal,
    }
}

pub fn to_wasm_advancement_info(
    state: &mut PluginHostState,
    advancement: &DynamicAdvancement,
) -> wasmtime::Result<WitAdvancementInfo> {
    let display = if let Some(ref disp) = advancement.display {
        let title = state.add(disp.title.clone())?;
        let description = state.add(disp.description.clone())?;
        Some(WitAdvancementDisplay {
            title,
            description,
            frame: to_wasm_frame_type(disp.frame_type),
            show_toast: disp.show_toast,
            hidden: disp.hidden,
            announce_to_chat: disp.announce_to_chat,
            background: disp.background_texture.clone(),
            x: disp.x,
            y: disp.y,
        })
    } else {
        None
    };

    Ok(WitAdvancementInfo {
        id: advancement.id.to_string(),
        parent_id: advancement.parent.as_ref().map(ToString::to_string),
        criteria: advancement
            .criteria
            .iter()
            .map(ToString::to_string)
            .collect(),
        display,
    })
}
