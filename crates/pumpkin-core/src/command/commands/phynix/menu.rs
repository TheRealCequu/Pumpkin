//! The clicks in the menu of `/phynix`.
//!
//! A click comes back as a packet with whatever the client puts into it, so nothing in it is
//! trusted: [`access::may`](super::access::may) decides again, here and in the command it runs.

use std::io::Cursor;
use std::sync::Arc;

use pumpkin_nbt::{Nbt, compound::NbtCompound, deserializer::NbtReadHelperJava};
use pumpkin_protocol::java::client::play::CPlayClearDialog;

use super::access::{Need, may};
use super::config;
use crate::command::context::command_source::Origin;
use crate::entity::player::Player;
use crate::server::Server;

/// The id of the clicks.
pub const ACTION: &str = "phynix:menu";
/// The field whose text becomes the end of the command.
pub const ARGUMENT: &str = "argument";
/// The fields of a form: for each key the name and the value it was shown with.
pub const FIELDS: &str = "fields";
pub const NAME: &str = "name";
pub const VALUE: &str = "value";
const COMMAND: &str = "command";
const TOKEN: &str = "token";

/// What a button sends.
pub fn payload(player: &Player, command: &str) -> NbtCompound {
    let mut payload = NbtCompound::new();
    payload.put_string(COMMAND, command.to_string());
    payload.put_string(TOKEN, player.menu_token.to_string());
    payload
}

/// Runs what a button is for. Without the token of the player it comes from a book, a sign or a
/// dialog that somebody else has made, and nothing happens.
pub fn clicked(server: &Arc<Server>, player: &Arc<Player>, payload: Option<&[u8]>) {
    let Some(payload) = payload.and_then(read) else {
        return;
    };
    if payload.get_string(TOKEN) != Some(player.menu_token.to_string().as_str()) {
        return;
    }
    let source = player.get_command_source(server).with_origin(Origin::Menu);
    if !may(&source, "", Need::Look) {
        player.try_send_client_packet(&CPlayClearDialog::new());
        return;
    }
    let Some(command) = payload.get_string(COMMAND) else {
        return;
    };
    let command = command.to_string();
    let server = server.clone();
    server.clone().spawn_task(async move {
        if let Some(section) = command.strip_prefix(config::SAVE) {
            config::save_form(&Arc::new(source), section, &payload);
            return;
        }
        let argument = payload.get_string(ARGUMENT).unwrap_or_default().trim();
        let line = format!("phynix {command} {argument}");
        server
            .command_dispatcher
            .load()
            .handle_command(&source, line.trim_end());
    });
}

fn read(payload: &[u8]) -> Option<NbtCompound> {
    let mut reader = NbtReadHelperJava::from_network(Cursor::new(payload));
    Nbt::read_unnamed(&mut reader).ok().map(|nbt| nbt.root_tag)
}
