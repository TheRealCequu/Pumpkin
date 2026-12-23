//! The settings of the bridge.

use crate::{
    host::ffi::CallResult,
    proto::patchbukkit::{common, config::GetPatchBukkitConfigResponse},
};

pub fn get_patch_bukkit_config(
    _: common::EmptyRequest,
) -> CallResult<GetPatchBukkitConfigResponse> {
    let level = tracing::level_filters::LevelFilter::current();
    Ok(GetPatchBukkitConfigResponse {
        log_level: level.to_string().to_lowercase(),
        ..Default::default()
    })
}
