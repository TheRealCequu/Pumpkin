//! The commands of the plugins.

use crate::{
    commands, host::ffi::CallResult, proto::patchbukkit::command::RegisterCommandsRequest,
};

pub fn register_commands(request: RegisterCommandsRequest) -> CallResult<()> {
    commands::replace(crate::server()?, &request.commands);
    Ok(())
}
