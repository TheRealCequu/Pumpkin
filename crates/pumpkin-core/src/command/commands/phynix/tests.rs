use std::sync::Arc;

use pumpkin_config::op::Op;
use pumpkin_config::settings::{Actor, Change, To};
use pumpkin_data::packet::CURRENT_MC_VERSION;
use pumpkin_nbt::{Nbt, compound::NbtCompound, deserializer::NbtReadHelperJava, tag::NbtTag};
use pumpkin_protocol::MultiVersionJavaPacket;
use pumpkin_protocol::java::client::play::{
    CKeepAlive, CPlayClearDialog, CPlayShowDialog, CSystemChatMessage,
};
use pumpkin_protocol::java::packet_decoder::TCPNetworkDecoder;
use pumpkin_protocol::java::server::play::SChatCommand;
use pumpkin_protocol::{ClientPacket, RawPacket};
use pumpkin_util::{PermissionLvl, text::TextComponent};
use tokio::io::{BufReader, DuplexStream};

use super::access::{Need, may};
use super::{ALIASES, NAME, PARTS, benchmark, config, menu};
use crate::command::CommandSender;
use crate::command::context::command_source::{CommandSource, Origin};
use crate::entity::ai::test_support::{
    java_sound_recipient, read_java_packets_through_marker, server_with,
};
use crate::entity::player::Player;
use crate::plugin::server::packet::PacketReceivedEvent;
use crate::plugin::{EventPriority, EventRwHandler};
use crate::server::Server;

type TestResult = Result<(), Box<dyn std::error::Error>>;

struct Client {
    player: Arc<Player>,
    decoder: TCPNetworkDecoder<BufReader<DuplexStream>>,
}

impl Client {
    fn join(server: &Arc<Server>, name: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let world = server.worlds.load().first().cloned().ok_or("no world")?;
        let (player, peer) = java_sound_recipient(server, &world, name)?;
        Ok(Self {
            player,
            decoder: TCPNetworkDecoder::new(BufReader::new(peer)),
        })
    }

    fn source(&self, server: &Arc<Server>, origin: Origin) -> CommandSource {
        self.player.get_command_source(server).with_origin(origin)
    }

    /// Runs a line like the packet of the chat does.
    fn types(&self, server: &Arc<Server>, line: &str) {
        let source = self.source(server, Origin::Typed);
        let dispatcher = server.command_dispatcher.load();
        dispatcher.handle_command(&source, line);
    }

    /// The dialogs the player got, as they went over the network, and whether one was closed.
    async fn dialogs(&mut self) -> Result<(Vec<NbtCompound>, bool), Box<dyn std::error::Error>> {
        const MARKER: i64 = 1;
        // What a command left for later is done by then.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        self.player.try_send_client_packet(&CKeepAlive::new(MARKER));
        let packets =
            read_java_packets_through_marker(&mut self.decoder, CURRENT_MC_VERSION, MARKER).await?;
        let closed = CPlayClearDialog::to_id(CURRENT_MC_VERSION);
        let shown = CPlayShowDialog::to_id(CURRENT_MC_VERSION);
        let dialogs = packets
            .iter()
            .filter(|packet| packet.id == shown)
            .map(|packet| {
                // A 0 in front says that the dialog itself follows.
                let mut reader = NbtReadHelperJava::new(std::io::Cursor::new(&packet.payload[1..]));
                Nbt::read_unnamed(&mut reader).map(|nbt| nbt.root_tag)
            })
            .collect::<Result<_, _>>()?;
        Ok((dialogs, packets.iter().any(|packet| packet.id == closed)))
    }
}

fn set_operator(server: &Server, player: &Player, level: Option<PermissionLvl>) {
    let id = player.gameprofile.id;
    let mut operators = server.data.operator_config.write().unwrap();
    operators.ops.retain(|operator| operator.uuid != id);
    if let Some(level) = level {
        let name = player.gameprofile.name.clone();
        operators.ops.push(Op::new(id, name, level, false));
    }
    drop(operators);
    player
        .permission_lvl
        .store(level.unwrap_or(PermissionLvl::Zero));
}

/// Every way in that the server decides about: the command under all its names, its completion
/// alone and behind `/execute`, and `/help`.
fn sees_the_command(source: &CommandSource) -> bool {
    let dispatcher = source.server().command_dispatcher.load();
    let names = || std::iter::once(&NAME).chain(ALIASES);
    let runs = names().any(|name| {
        let parsed = dispatcher.parse_input(name, source);
        !parsed.context.nodes.is_empty()
    });
    let parts = names().any(|name| !dispatcher.suggest(&format!("{name} "), source).is_empty());
    let completes = ["phy", "execute run phy", "execute as @s run phy"]
        .iter()
        .any(|typed| {
            let suggestions = dispatcher.suggest(typed, source);
            suggestions.iter().any(|found| found.suggestion == NAME)
        });
    let helps = names().any(|name| {
        dispatcher
            .get_permitted_command_usage(source, name)
            .is_some()
            || dispatcher
                .get_all_permitted_commands_usage(source)
                .contains_key(name)
    });
    assert!(
        [parts, completes, helps].iter().all(|way| *way == runs),
        "{runs} {parts} {completes} {helps}"
    );
    runs
}

fn click(server: &Arc<Server>, player: &Arc<Player>, payload: NbtCompound) {
    let bytes = Nbt::new(String::new(), payload).write_unnamed();
    menu::clicked(server, player, Some(&bytes));
}

fn send(server: &Arc<Server>, player: &Arc<Player>, line: &str) -> TestResult {
    let mut payload = Vec::new();
    SChatCommand { command: line }.write_packet_data(&mut payload, &CURRENT_MC_VERSION)?;
    let packet = RawPacket {
        id: SChatCommand::to_id(CURRENT_MC_VERSION),
        payload: payload.into(),
    };
    let client = player.client.java().ok_or("no Java client")?;
    client
        .handle_play_packet(player, server, &packet)
        .map_err(|error| format!("{error}").into())
}

/// Makes `/phynix` of every other command, and remembers the packets.
#[derive(Default)]
struct Rewriting(std::sync::Mutex<Vec<String>>);

impl EventRwHandler<PacketReceivedEvent> for Rewriting {
    fn handle<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut PacketReceivedEvent,
    ) -> crate::plugin::BoxFuture<'a, ()> {
        Box::pin(async move {
            let line = String::from_utf8_lossy(&event.payload[1..]).into_owned();
            if line == "list" {
                event.payload = b"\x06phynix".to_vec().into();
            }
            self.0.lock().unwrap().push(line);
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plugin_can_not_type_for_an_operator_or_read_a_secret() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server_with(&folder, |_| {}).await?;
    let mut client = Client::join(&server, "Operator")?;
    let player = client.player.clone();
    set_operator(&server, &player, Some(PermissionLvl::Four));
    let plugin = Arc::new(Rewriting::default());
    server
        .plugin_manager
        .register_blocking(plugin.clone(), EventPriority::Normal, None);

    send(&server, &player, "list")?;
    assert!(client.dialogs().await?.0.is_empty());
    send(&server, &player, "phynix")?;
    assert_eq!(client.dialogs().await?.0.len(), 1);
    send(
        &server,
        &player,
        "phynix config set networking.proxy.velocity.secret hunter2",
    )?;
    assert_eq!(*plugin.0.lock().unwrap(), ["list", "phynix"]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_high_level_alone_makes_nobody_an_operator() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server_with(&folder, |_| {}).await?;
    let client = Client::join(&server, "Mallory")?;
    let level = &client.player.permission_lvl;
    let operators = || server.data.operator_config.read().unwrap().ops.len();

    level.store(PermissionLvl::Four);
    client.types(&server, "op Mallory");
    assert_eq!(operators(), 0);

    // The same command works for an operator.
    set_operator(&server, &client.player, Some(PermissionLvl::Three));
    let _friend = Client::join(&server, "Friend")?;
    client.types(&server, "op Friend");
    assert_eq!(operators(), 2);
    Ok(())
}

/// All text in a dialog. The gradient puts every letter into a component of its own.
fn text_of(tag: &NbtTag) -> String {
    match tag {
        NbtTag::String(text) => text.to_string(),
        NbtTag::List(tags) => tags.iter().map(text_of).collect(),
        NbtTag::Compound(tags) => tags
            .child_tags
            .iter()
            .filter(|(name, _)| &***name != "color")
            .map(|(_, tag)| text_of(tag))
            .collect(),
        _ => String::new(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nobody_but_operators_and_the_console_gets_in() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server_with(&folder, |config| {
        config.commands.default_op_level = PermissionLvl::Four;
    })
    .await?;
    let mut client = Client::join(&server, "Somebody")?;
    let player = client.player.clone();
    let typed = client.source(&server, Origin::Typed);

    // `default_op_level` makes nobody an operator, and no permission does.
    assert_eq!(player.permission_lvl.load(), PermissionLvl::Four);
    assert!(!sees_the_command(&typed));
    let permissions = &server.permission_manager;
    let id = player.gameprofile.id;
    for node in ["pumpkin:*", "pumpkin:command.*", "pumpkin:command.phynix"] {
        permissions.set_permission(id, node, true);
    }
    assert!(!sees_the_command(&typed));
    client.types(&server, "phynix");
    client.types(&server, "execute run phynix config");
    click(&server, &player, menu::payload(&player, "config"));
    assert!(client.dialogs().await?.0.is_empty());

    // Operators of any level look, only the highest level changes something.
    for (level, looks, changes) in [
        (PermissionLvl::Zero, false, false),
        (PermissionLvl::One, true, false),
        (PermissionLvl::Three, true, false),
        (PermissionLvl::Four, true, true),
    ] {
        set_operator(&server, &player, Some(level));
        assert_eq!(sees_the_command(&typed), looks, "{level:?}");
        for part in PARTS {
            assert_eq!(may(&typed, part, Need::Look), looks, "{level:?} {part}");
            assert_eq!(may(&typed, part, Need::Change), changes, "{level:?} {part}");
        }
    }

    // A permission takes a part away, or everything.
    permissions.set_permission(id, "pumpkin:command.phynix.worlds", false);
    assert!(!may(&typed, "worlds", Need::Look));
    assert!(may(&typed, "config", Need::Change));
    permissions.set_permission(id, "pumpkin:command.phynix", false);
    assert!(!sees_the_command(&typed));
    permissions.remove_attachment(&id);

    // Nobody runs it for an operator or the console.
    let console = CommandSender::Console.into_source(&server);
    assert!(sees_the_command(
        &console.clone().with_origin(Origin::Typed)
    ));
    assert!(!sees_the_command(&console));
    assert!(!sees_the_command(&client.source(&server, Origin::Program)));
    let other = Client::join(&server, "Other")?;
    let as_operator = other
        .source(&server, Origin::Typed)
        .with_entity(player.clone());
    assert!(!sees_the_command(&as_operator));
    let block = CommandSender::Dummy
        .into_source(&server)
        .with_origin(Origin::Typed);
    assert!(!sees_the_command(&block));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_highest_operators_change_plugins() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server_with(&folder, |config| {
        config.commands.default_op_level = PermissionLvl::Four;
    })
    .await?;
    let client = Client::join(&server, "Somebody")?;
    let id = client.player.gameprofile.id;
    server
        .permission_manager
        .set_permission(id, "pumpkin:command.plugin", true);
    let subcommands = |source: &CommandSource| {
        let dispatcher = server.command_dispatcher.load();
        dispatcher.suggest("plugin ", source).len()
    };
    let console = CommandSender::Console.into_source(&server);
    let all = subcommands(&console);
    assert_eq!(all, 4);

    // The others still see the list.
    let typed = client.source(&server, Origin::Typed);
    assert_eq!(subcommands(&typed), 1);
    set_operator(&server, &client.player, Some(PermissionLvl::Three));
    assert_eq!(subcommands(&typed), 1);
    set_operator(&server, &client.player, Some(PermissionLvl::Four));
    assert_eq!(subcommands(&typed), all);
    assert_eq!(subcommands(&client.source(&server, Origin::Program)), 1);
    assert_eq!(subcommands(&console.with_origin(Origin::Function)), 0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_function_does_not_run_it_for_the_operator_who_starts_it() -> TestResult {
    let folder = tempfile::tempdir()?;
    let functions = folder.path().join("datapacks/pack/data/test/function");
    std::fs::create_dir_all(&functions)?;
    std::fs::write(functions.join("menu.mcfunction"), "phynix\n")?;
    std::fs::write(
        folder.path().join("datapacks/pack/pack.mcmeta"),
        r#"{"pack":{"description":"","min_format":100,"max_format":200}}"#,
    )?;
    let server = server_with(&folder, |_| {}).await?;
    server.reload_datapacks(&server);
    let mut client = Client::join(&server, "Operator")?;
    set_operator(&server, &client.player, Some(PermissionLvl::Four));

    assert!(server.datapack_manager.has_commands("test:menu"));
    client.types(&server, "function test:menu");
    assert!(client.dialogs().await?.0.is_empty());
    client.types(&server, "phynix");
    assert_eq!(client.dialogs().await?.0.len(), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_click_counts_only_from_the_menu_and_for_an_operator() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server_with(&folder, |_| {}).await?;
    let mut client = Client::join(&server, "Operator")?;
    let player = client.player.clone();
    set_operator(&server, &player, Some(PermissionLvl::Four));

    let mut forged = NbtCompound::new();
    forged.put_string("command", "server".to_string());
    click(&server, &player, forged.clone());
    let other = Client::join(&server, "Other")?;
    click(&server, &player, menu::payload(&other.player, "server"));
    menu::clicked(&server, &player, None);
    menu::clicked(&server, &player, Some(&[10, 8, 0]));
    assert!(client.dialogs().await?.0.is_empty());

    click(&server, &player, menu::payload(&player, "server"));
    assert_eq!(client.dialogs().await?.0.len(), 1);

    // The menu is still open when the player is no operator any more.
    set_operator(&server, &player, None);
    click(&server, &player, menu::payload(&player, "server"));
    let (dialogs, closed) = client.dialogs().await?;
    assert!(dialogs.is_empty() && closed);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_benchmark_asks_first_and_reports_only_to_operators() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server_with(&folder, |_| {}).await?;
    let mut client = Client::join(&server, "Operator")?;
    let player = client.player.clone();
    let confirm = menu::payload(&player, "benchmark start confirm");

    set_operator(&server, &player, Some(PermissionLvl::Three));
    click(&server, &player, confirm.clone());
    assert!(client.dialogs().await?.0.is_empty());

    // Without a question before it, the confirmation only leads to the question.
    set_operator(&server, &player, Some(PermissionLvl::Four));
    click(&server, &player, confirm);
    let (dialogs, _) = client.dialogs().await?;
    assert_eq!(dialogs.len(), 1);
    assert!(text_of(&NbtTag::Compound(dialogs[0].clone())).contains("will feel heavy lag"));
    assert!(matches!(
        crate::benchmark::status(),
        crate::benchmark::Status::Idle(_)
    ));

    let tell = benchmark::reporter(&client.source(&server, Origin::Typed));
    let chat = CSystemChatMessage::to_id(CURRENT_MC_VERSION);
    for (level, messages) in [(Some(PermissionLvl::Four), 1), (None, 0)] {
        set_operator(&server, &player, level);
        tell(TextComponent::text("Kept: 75 players"));
        player.try_send_client_packet(&CKeepAlive::new(2));
        let packets =
            read_java_packets_through_marker(&mut client.decoder, CURRENT_MC_VERSION, 2).await?;
        let got = packets.iter().filter(|packet| packet.id == chat).count();
        assert_eq!(got, messages, "{level:?}");
    }
    Ok(())
}

/// What the game sends for the button to save, before it adds the fields.
fn save_payload(dialog: &NbtCompound) -> Option<NbtCompound> {
    dialog.get_list("actions")?.iter().find_map(|button| {
        let NbtTag::Compound(button) = button else {
            return None;
        };
        let payload = button.get_compound("action")?.get_compound("additions")?;
        payload.get_compound(menu::FIELDS)?;
        Some(payload.clone())
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_form_changes_only_what_was_changed_in_it() -> TestResult {
    let folder = tempfile::tempdir()?;
    let server = server_with(&folder, |config| {
        config.networking.proxy.velocity.secret = "xyzzyplugh".to_string();
    })
    .await?;
    let file = folder.path().join("phynix.toml");
    std::fs::write(&file, "# Mine\n[chat.anti_spam]\nmessage_cost = 20\n")?;
    server.use_settings_file(file.clone(), Vec::new());
    let mut client = Client::join(&server, "Operator")?;
    let player = client.player.clone();
    set_operator(&server, &player, Some(PermissionLvl::Four));

    client.types(&server, "phynix config list chat.anti_spam");
    let (dialogs, _) = client.dialogs().await?;
    let inputs = dialogs[0].get_list("inputs").ok_or("no form")?;

    // Fill the form in like the game: every field comes back, also the untouched ones.
    let mut form = save_payload(&dialogs[0]).ok_or("no button to save")?;
    for input in inputs {
        let NbtTag::Compound(input) = input else {
            return Err("no input".into());
        };
        let key = input.get_string("key").ok_or("no key")?;
        let is_cost = text_of(input.get("label").ok_or("no label")?).contains("message_cost");
        match input.get("initial") {
            Some(NbtTag::String(value)) if is_cost => {
                assert_eq!(&**value, "20");
                form.put_string(key, "35".to_string());
            }
            Some(initial) => form.put(key, initial.clone()),
            None => return Err("no value".into()),
        }
    }
    let nonsense = {
        let mut form = form.clone();
        let cost = form
            .child_tags
            .iter()
            .find(|(_, value)| matches!(value, NbtTag::String(text) if &**text == "35"))
            .map(|(key, _)| key.to_string())
            .ok_or("no cost")?;
        form.put_string(&cost, "many".to_string());
        form
    };
    // Another one changes something else in the same section meanwhile.
    std::fs::write(
        &file,
        "# Mine\n[chat.anti_spam]\nmessage_cost = 20\ndecay_per_tick = 1 # fast\n",
    )?;
    let console = Actor {
        name: "Console".to_string(),
        console: true,
    };
    let decay = Change::new("chat.anti_spam.decay_per_tick", To::Value("2".to_string()));
    server
        .change_settings(&console, &[decay])
        .map_err(|error| error.to_string())?;
    click(&server, &player, form.clone());
    client.dialogs().await?;
    let changed = "# Mine\n[chat.anti_spam]\nmessage_cost = 35\ndecay_per_tick = 2 # fast\n";
    assert_eq!(std::fs::read_to_string(&file)?, changed);
    assert_eq!(server.advanced_config.chat.anti_spam.message_cost, 35);
    assert_eq!(server.advanced_config.chat.anti_spam.decay_per_tick, 2);

    // What was typed stays in the field, next to what is wrong with it.
    click(&server, &player, nonsense);
    let (dialogs, _) = client.dialogs().await?;
    assert!(text_of(&NbtTag::Compound(dialogs[0].clone())).contains("many"));
    assert_eq!(std::fs::read_to_string(&file)?, changed);

    // An operator who may only look can't send it either.
    set_operator(&server, &player, Some(PermissionLvl::Three));
    click(&server, &player, form.clone());
    client.dialogs().await?;
    assert_eq!(std::fs::read_to_string(&file)?, changed);

    // Neither does one see the settings whose part was taken away.
    let permissions = &server.permission_manager;
    let node = "pumpkin:command.phynix.config";
    permissions.set_permission(player.gameprofile.id, node, false);
    let forged = menu::payload(&player, &format!("{}chat", config::SAVE));
    click(&server, &player, forged);
    assert!(client.dialogs().await?.0.is_empty());
    permissions.remove_attachment(&player.gameprofile.id);

    // Secrets don't reach the client, and only the console can change them.
    set_operator(&server, &player, Some(PermissionLvl::Four));
    let mut field = NbtCompound::new();
    field.put_string(menu::NAME, "networking.proxy.velocity.secret".to_string());
    let mut fields = NbtCompound::new();
    fields.put_compound("other", field);
    form.put_compound(menu::FIELDS, fields);
    form.put_string("other", "forged".to_string());
    click(&server, &player, form);
    client.dialogs().await?;
    client.types(&server, "phynix config list networking.proxy.velocity");
    client.types(&server, "phynix config search velocity");
    client.types(
        &server,
        "phynix config set networking.proxy.velocity.secret other",
    );
    let (dialogs, _) = client.dialogs().await?;
    assert_eq!(dialogs.len(), 2);
    for dialog in dialogs {
        let text = text_of(&NbtTag::Compound(dialog));
        assert!(text.contains("hidden") && !text.contains("xyzzy"), "{text}");
    }
    assert_eq!(
        server.advanced_config.networking.proxy.velocity.secret,
        "xyzzyplugh"
    );
    Ok(())
}

#[test]
fn the_log_never_has_a_secret() {
    let secret = "networking.proxy.velocity.secret";
    for line in [
        format!("phynix config set {secret} xyzzy plugh"),
        format!("/ABOUT  config   set {secret}  xyzzy"),
        format!("execute as @a run phynix config set {secret} xyzzy"),
        format!("phynix cnfg set {secret} xyzzy"),
        format!("phynix config {secret} xyzzy"),
        "phynix config set networking.proxy.velocity.secrte xyzzy".to_string(),
        "phynix config set secret xyzzy".to_string(),
        format!("phynix config set {secret}=xyzzy"),
        format!("phynix config set \"{secret} xyzzy"),
        format!("phynx config set {secret} xyzzy"),
        "phynix set secret xyzzy".to_string(),
        format!("execute if score phynix server matches 1 run phynix config set {secret} xyzzy"),
        "phynix config set plugins.overrides.\"my plugin\".environment.KEY xyzzy".to_string(),
    ] {
        let logged = super::hide_secret(&line);
        assert!(
            !logged.contains("xyzzy") && logged.contains("hidden"),
            "{logged}"
        );
    }
    for line in [
        "phynix config set tps 15",
        "phynix config set networking.java.motd Hello you",
        "phynix players kick Bob",
        "say the secret is in the castle",
    ] {
        assert_eq!(super::hide_secret(line), line);
    }
}
