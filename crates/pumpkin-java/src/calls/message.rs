//! Messages to players.

use pumpkin_util::text::TextComponent;

use crate::{
    calls,
    host::{
        access::{Access, claim_player},
        ffi::CallResult,
    },
    proto::patchbukkit::message::SendMessageRequest,
};

pub fn send_message(request: SendMessageRequest) -> CallResult<()> {
    let text = text(&request.message)?;
    claim_player(calls::id(request.uuid.as_ref())?, Access::Read)?.send_system_message(&text);
    Ok(())
}

/// Reads a text that Java wrote as JSON.
pub fn text(json: &str) -> CallResult<TextComponent> {
    serde_json::from_str(json).map_err(|error| format!("{json} is no text: {error}").into())
}
