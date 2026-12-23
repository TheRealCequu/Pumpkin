//! Tells the server which events the plugins want.

use crate::{events, host::ffi::CallResult, proto::patchbukkit::events::RegisterEventRequest};

pub fn register_event(request: RegisterEventRequest) -> CallResult<()> {
    events::listen_to(&request.event_type, &request.plugin_name);
    Ok(())
}
