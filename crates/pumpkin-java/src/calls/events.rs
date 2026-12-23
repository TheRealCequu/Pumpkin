//! Tells the server which events the plugins want.

use crate::{
    events,
    host::ffi::CallResult,
    proto::patchbukkit::{
        common,
        events::{GetConnectedEventsResponse, RegisterEventRequest},
    },
};

pub fn register_event(request: RegisterEventRequest) -> CallResult<()> {
    events::listen_to(&request.event_type, &request.plugin_name);
    Ok(())
}

pub fn get_connected_events(_: &common::EmptyRequest) -> CallResult<GetConnectedEventsResponse> {
    Ok(GetConnectedEventsResponse {
        event_types: events::connected(),
    })
}
