//! The commands of the plugins, and the plugins that run a command of the server.

use std::sync::{Arc, Mutex};

use pumpkin_core::{
    command::CommandSender,
    entity::{EntityBase, player::Player},
};
use pumpkin_data::packet::CURRENT_MC_VERSION;
use pumpkin_util::{PermissionLvl, text::TextComponent};
use tracing::info;

use crate::{
    calls, commands,
    host::{
        access::{Access, claim_player, claim_world},
        ffi::CallResult,
        lock,
    },
    proto::patchbukkit::{
        command::{
            CommandRequest, CommandResult, RegisterCommandsRequest, RegisterCommandsResponse,
            SuggestionList, command_sender::Kind,
        },
        common,
    },
};

pub fn register_commands(request: RegisterCommandsRequest) -> CallResult<RegisterCommandsResponse> {
    Ok(RegisterCommandsResponse {
        refused: commands::replace(crate::server()?, &request.commands),
    })
}

pub fn run_command(request: CommandRequest) -> CallResult<CommandResult> {
    let server = crate::server()?;
    let from = request.sender.ok_or("a command needs a sender")?;
    // `None` once the command has ended. Some commands answer later, when nobody waits here.
    let messages = Arc::new(Mutex::new(Some(Vec::new())));
    let line = request.line.trim_start_matches('/');
    // The command changes things as long as it runs, so the claims stay until it ends.
    let mut claimed_player = None;
    let mut claimed_world = None;
    let sender = if let Some(Kind::Player(id)) = from.kind {
        let player = claim_player(calls::id(Some(&id))?, Access::Write)?;
        let sender = CommandSender::Player(Arc::clone(&*player));
        claimed_player = Some(player);
        sender
    } else {
        // A command that no player runs can change anything anywhere.
        let main = server.worlds.load().first().map(|world| world.uuid);
        claimed_world = main
            .map(|main| claim_world(main, Access::Write))
            .transpose()?;
        let messages = Arc::clone(&messages);
        let name = from.name.clone();
        CommandSender::Plugin(
            level(from.permission_level),
            Arc::new(move |text: TextComponent| {
                if let Some(messages) = &mut *lock(&messages) {
                    messages.push(text.to_json_for_version(&CURRENT_MC_VERSION));
                } else {
                    info!("Answer to {name}: {}", text.to_pretty_console());
                }
            }),
        )
    };
    let is_player = matches!(sender, CommandSender::Player(_));
    let mut source = sender.into_source(server);
    if !is_player {
        source.display_name = TextComponent::text(from.name.clone());
        source.name = from.name;
    }
    if let Some(executor) = &from.executor {
        let executor = claim_player(calls::id(Some(executor))?, Access::Write)?;
        source.name.clone_from(&executor.gameprofile.name);
        source.display_name = executor.get_display_name();
        source.entity = Some(Arc::<Player>::clone(&*executor));
        claimed_player = Some(executor);
    }
    if let Some(location) = from.location {
        let world = calls::id(location.world.and_then(|world| world.uuid).as_ref())?;
        let world = claim_world(world, Access::Write)?;
        source.world = Some(Arc::clone(&*world));
        claimed_world = Some(world);
        if let Some(position) = location.position {
            source.position.x = position.x;
            source.position.y = position.y;
            source.position.z = position.z;
        }
    }
    let dispatcher = server.command_dispatcher.load();
    let name = line.split_whitespace().next().unwrap_or_default();
    let known = dispatcher.has_command(name) && !dispatcher.is_disabled(name);
    if known {
        dispatcher.handle_command(&source, line);
    }
    drop((claimed_player, claimed_world));
    let messages = lock(&messages).take().unwrap_or_default();
    Ok(CommandResult {
        known,
        messages,
        ..CommandResult::default()
    })
}

const fn level(level: i32) -> PermissionLvl {
    match level {
        ..=0 => PermissionLvl::Zero,
        1 => PermissionLvl::One,
        2 => PermissionLvl::Two,
        3 => PermissionLvl::Three,
        4.. => PermissionLvl::Four,
    }
}

pub fn finish_suggestions(request: SuggestionList) -> CallResult<()> {
    commands::finish_suggestions(request);
    Ok(())
}

pub fn send_commands(player: common::Uuid) -> CallResult<()> {
    let id = calls::id(Some(&player))?;
    // Plugins also ask for players who just left.
    if crate::server()?.get_player_by_uuid(id).is_none() {
        return Ok(());
    }
    let player = claim_player(id, Access::Read)?;
    commands::send_commands(crate::server()?, &player);
    Ok(())
}
