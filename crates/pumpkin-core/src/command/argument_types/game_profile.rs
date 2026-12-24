use crate::command::argument_types::argument_type::{ArgumentType, JavaClientArgumentType};
use crate::command::argument_types::entity::ONLY_PLAYERS_ALLOWED_ERROR_TYPE;
use crate::command::argument_types::entity_selector::EntitySelector;
use crate::command::argument_types::entity_selector::parser::{
    EntitySelectorParser, EntitySelectorParserSuggestions,
};
use crate::command::context::command_context::CommandContext;
use crate::command::context::command_source::CommandSource;
use crate::command::errors::command_syntax_error::CommandSyntaxError;
use crate::command::errors::error_types::CommandErrorType;
use crate::command::node::{CommandExecutorResult, dispatcher::CommandDispatcher};
use crate::command::string_reader::StringReader;
use crate::command::suggestion::suggestions::{Suggestions, SuggestionsBuilder};
use crate::data::usercache::UserCacheEntry;
use crate::net::authentication::lookup_profile_by_name;
use crate::net::{GameProfile, is_valid_player_name, offline_uuid};
use crate::server::Server;
use arc_swap::ArcSwap;
use pumpkin_data::translation;
use pumpkin_util::text::TextComponent;
use std::sync::Arc;
use uuid::Uuid;

pub const UNKNOWN_PLAYER_ERROR_TYPE: CommandErrorType<0> = CommandErrorType::new(
    translation::java::ARGUMENT_PLAYER_UNKNOWN,
    translation::java::ARGUMENT_PLAYER_UNKNOWN,
);

/// A result from the [`GameProfileArgumentType`], which can be resolved into
/// one or more [`GameProfile`]s, successfully or not.
pub enum GameProfileResult {
    Selector(Box<EntitySelector>),
    Name(String),
    Uuid(Uuid),
}

/// Whom a name means.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Search {
    /// Whoever has it now, to put them on a list. Somebody else can be listed with it.
    Owner,
    /// Whoever is an operator with it.
    Operators,
    /// Whoever is banned with it.
    Banned,
    /// Whoever is on the whitelist with it.
    Whitelisted,
}

impl GameProfileResult {
    fn unknown_player_syntax_error() -> CommandSyntaxError {
        UNKNOWN_PLAYER_ERROR_TYPE.create_without_context()
    }

    /// Resolves this result with the help of a [`CommandSource`]. Returns the name if only a web
    /// service can know it.
    ///
    /// # Warning
    ///
    /// Do not lock write/read access to one of these data locks
    /// before calling this method, as that may cause a *deadlock*:
    /// - `server.data.user_cache`
    /// - `server.data.operator_config`
    /// - `server.data.banned_player_list`
    /// - `server.data.whitelist_config`
    ///
    /// Instead, call this method *before* using `write()`/`read()` on a lock.
    fn resolve(
        &self,
        source: &CommandSource,
        search: Search,
    ) -> Result<Result<Vec<GameProfile>, String>, CommandSyntaxError> {
        let profiles = match self {
            Self::Selector(selector) => {
                let players = selector.find_players(source)?;
                if players.is_empty() {
                    return Err(
                        crate::command::argument_types::entity::NO_PLAYERS_ERROR_TYPE
                            .create_without_context(),
                    );
                }
                players.iter().map(|p| p.gameprofile.clone()).collect()
            }
            Self::Name(name) => {
                let found = Self::find_by_name(source.server(), name, search);
                let found = found.map_err(|refusal| {
                    CommandSyntaxError::create_without_context(
                        &UNKNOWN_PLAYER_ERROR_TYPE,
                        TextComponent::text(refusal),
                    )
                })?;
                return Ok(found
                    .map(|profile| vec![profile])
                    .ok_or_else(|| name.clone()));
            }
            Self::Uuid(uuid) => {
                let profile = Self::find_by_uuid(source.server(), *uuid)
                    .ok_or_else(Self::unknown_player_syntax_error)?;
                vec![profile]
            }
        };
        Ok(Ok(profiles))
    }

    /// `None` if only a web service can know the name. An error tells why nobody can.
    fn find_by_name(
        server: &Server,
        name: &str,
        search: Search,
    ) -> Result<Option<GameProfile>, String> {
        let online = server.get_player_by_name(name);
        let cached_entry = server
            .data
            .user_cache
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_by_name(name);
        let has_account_ids = server.has_account_ids();
        let can_be_java = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let (cached, unclear) = match cached_entry {
            Some(entry) if entry.is_bedrock && has_account_ids && name.chars().all(can_be_java) => {
                (None, Some(entry))
            }
            entry => (entry, None),
        };
        let known = online
            .map(|player| player.gameprofile.clone())
            .or_else(|| cached.map(|entry| Self::profile_from_uuid_name(entry.uuid, entry.name)));
        // Whoever has the name now may not be the one on the list.
        if let Some(known) = &known
            && (search == Search::Owner || Self::is_listed(server, known.id, search))
        {
            return Ok(Some(known.clone()));
        }

        if (search != Search::Owner || !has_account_ids)
            && let Some(profile) = Self::resolve_known_profile_by_name(server, name, search)
        {
            return Ok(Some(profile));
        }

        if known.is_some() {
            return Ok(known);
        }
        if let Some(UserCacheEntry { uuid, name, .. }) = unclear {
            return Err(format!(
                "{name} was here through Bedrock, but the name can belong to somebody else in Java \
                 Edition. Use the id {uuid} to mean the Bedrock player"
            ));
        }
        if has_account_ids {
            return Ok(None);
        }
        let profile = Self::profile_from_uuid_name(offline_uuid(name), name.to_owned());
        Self::remember(server, &profile);
        Ok(Some(profile))
    }

    fn find_by_uuid(server: &Server, uuid: Uuid) -> Option<GameProfile> {
        if let Some(player) = server.get_player_by_uuid(uuid) {
            return Some(player.gameprofile.clone());
        }

        let cached_entry = server
            .data
            .user_cache
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_by_uuid(uuid);
        cached_entry.map_or_else(
            || Self::resolve_known_profile_by_uuid(server, uuid),
            |entry| Some(Self::profile_from_uuid_name(entry.uuid, entry.name)),
        )
    }

    /// Asks the web service, and the lists if it doesn't know the name.
    async fn look_up(server: &Server, name: &str, search: Search) -> Option<GameProfile> {
        let auth_config = &server.advanced_config.networking.java.authentication;
        let Ok(Some((uuid, name))) = lookup_profile_by_name(name, auth_config).await else {
            return Self::resolve_known_profile_by_name(server, name, search);
        };
        let profile = Self::profile_from_uuid_name(uuid, name);
        Self::remember(server, &profile);
        Some(profile)
    }

    fn remember(server: &Server, profile: &GameProfile) {
        server
            .data
            .user_cache
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .upsert(profile.id, profile.name.clone());
    }

    fn is_listed(server: &Server, id: Uuid, search: Search) -> bool {
        let data = &server.data;
        match search {
            Search::Owner => false,
            Search::Operators => data
                .operator_config
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get_entry(&id)
                .is_some(),
            Search::Banned => data
                .banned_player_list
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .banned_players
                .iter()
                .any(|entry| entry.uuid == id),
            Search::Whitelisted => data
                .whitelist_config
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .whitelist
                .iter()
                .any(|entry| entry.uuid == id),
        }
    }

    /// Looks through the list that `search` names. For [`Search::Owner`] any of them will do.
    fn resolve_known_profile_by_name(
        server: &Server,
        name: &str,
        search: Search,
    ) -> Option<GameProfile> {
        let is_searched = |list| search == list || search == Search::Owner;
        // Behind a proxy, older versions listed ids made from the names, which nobody has.
        let accounts_only = search == Search::Owner && server.has_account_ids();
        let is_meant = |entry: &str, id: Uuid| {
            entry.eq_ignore_ascii_case(name) && !(accounts_only && id == offline_uuid(entry))
        };
        let data = &server.data;

        if is_searched(Search::Operators) {
            let ops = data
                .operator_config
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(op) = ops.ops.iter().find(|op| is_meant(&op.name, op.uuid)) {
                return Some(Self::profile_from_uuid_name(op.uuid, op.name.clone()));
            }
        }
        if is_searched(Search::Banned) {
            let bans = data
                .banned_player_list
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(ban) = bans
                .banned_players
                .iter()
                .find(|ban| is_meant(&ban.name, ban.uuid))
            {
                return Some(Self::profile_from_uuid_name(ban.uuid, ban.name.clone()));
            }
        }
        if is_searched(Search::Whitelisted) {
            let list = data
                .whitelist_config
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(entry) = list
                .whitelist
                .iter()
                .find(|entry| is_meant(&entry.name, entry.uuid))
            {
                return Some(Self::profile_from_uuid_name(entry.uuid, entry.name.clone()));
            }
        }
        None
    }

    fn resolve_known_profile_by_uuid(server: &Server, uuid: Uuid) -> Option<GameProfile> {
        let ops = server
            .data
            .operator_config
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(op) = ops.ops.iter().find(|op| op.uuid == uuid) {
            return Some(Self::profile_from_uuid_name(op.uuid, op.name.clone()));
        }

        let banned_players = server
            .data
            .banned_player_list
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = banned_players
            .banned_players
            .iter()
            .find(|entry| entry.uuid == uuid)
        {
            return Some(Self::profile_from_uuid_name(entry.uuid, entry.name.clone()));
        }

        let whitelist = server
            .data
            .whitelist_config
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = whitelist.whitelist.iter().find(|entry| entry.uuid == uuid) {
            return Some(Self::profile_from_uuid_name(entry.uuid, entry.name.clone()));
        }

        None
    }

    #[allow(clippy::missing_const_for_fn)]
    fn profile_from_uuid_name(uuid: Uuid, name: String) -> GameProfile {
        GameProfile {
            id: uuid,
            name,
            properties: ArcSwap::new(Arc::new(vec![])),
            profile_actions: None,
        }
    }
}

/// The player with this name, found the way the commands find whom to list. The warning of
/// [`GameProfileArgumentType::with_profiles`] counts here too.
pub(crate) async fn profile_by_name(server: &Server, name: &str) -> Result<GameProfile, String> {
    let nobody = || format!("There is no player {name}");
    if name.is_empty() || !is_valid_player_name(name) {
        return Err(nobody());
    }
    match GameProfileResult::find_by_name(server, name, Search::Owner)? {
        Some(profile) => Ok(profile),
        None => GameProfileResult::look_up(server, name, Search::Owner)
            .await
            .ok_or_else(nobody),
    }
}

/// The player with this id, if they are known here. The warning of
/// [`GameProfileArgumentType::with_profiles`] counts here too.
pub(crate) fn known_profile(server: &Server, uuid: Uuid) -> Option<GameProfile> {
    GameProfileResult::find_by_uuid(server, uuid)
}

/// An argument type to parse one or more [`GameProfile`]s.
///
/// Use [`GameProfileArgumentType::with_profiles`] to run something with the
/// [`GameProfile`]s for an argument by providing a [`CommandContext`] and the
/// argument's name.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct GameProfileArgumentType;

impl ArgumentType<CommandSource> for GameProfileArgumentType {
    type Item = GameProfileResult;

    fn parse(&self, reader: &mut StringReader) -> Result<Self::Item, CommandSyntaxError> {
        Self::parse_with_allow_selectors(reader, true)
    }

    fn client_side_parser(&'_ self) -> JavaClientArgumentType {
        JavaClientArgumentType::GameProfile
    }

    fn list_suggestions(
        &self,
        context: &CommandContext,
        builder: SuggestionsBuilder,
    ) -> Suggestions {
        EntitySelectorParserSuggestions::list_suggestions(context, &builder)
    }

    fn examples(&self) -> Vec<String> {
        examples!("Herobrine", "98765", "@a", "@p[limit=2]")
    }
}

impl GameProfileArgumentType {
    fn parse_with_allow_selectors(
        reader: &mut StringReader,
        allow_selectors: bool,
    ) -> Result<<Self as ArgumentType<CommandSource>>::Item, CommandSyntaxError> {
        if reader.peek() == Some('@') {
            // We read a selector variable.
            let parser = EntitySelectorParser::new(reader, allow_selectors);
            let selector = parser.parse_and_consume()?;
            if selector.includes_entities {
                Err(ONLY_PLAYERS_ALLOWED_ERROR_TYPE.create(reader))
            } else {
                Ok(GameProfileResult::Selector(Box::new(selector)))
            }
        } else {
            // We read a UUID or player name.
            let i = reader.cursor();
            while reader.can_read_char() && reader.peek() != Some(' ') {
                reader.skip();
            }
            let string = &reader.string()[i..reader.cursor()];
            Ok(Uuid::try_parse(string).map_or_else(
                |_| GameProfileResult::Name(string.to_owned()),
                GameProfileResult::Uuid,
            ))
        }
    }

    /// Calls `run` with the [`GameProfile`]s of a parsed argument.
    ///
    /// A name that only a web service knows is looked up in a task, so that no tick waits for it.
    /// The command then returns 0 and `run` follows when the answer is there. The next such
    /// commands wait for it.
    ///
    /// # Warning
    ///
    /// Do not lock write/read access to one of these data locks
    /// before calling this method, as that may cause a *deadlock*:
    /// - `server.data.user_cache`
    /// - `server.data.operator_config`
    /// - `server.data.banned_player_list`
    /// - `server.data.whitelist_config`
    ///
    /// Instead, use `write()`/`read()` inside of `run`.
    pub fn with_profiles(
        context: &CommandContext<'_>,
        name: &str,
        search: Search,
        run: impl FnOnce(&CommandSource, &[GameProfile]) -> CommandExecutorResult + Send + 'static,
    ) -> CommandExecutorResult {
        let source = context.source.clone();
        let resolved = context
            .get_argument::<GameProfileResult>(name)?
            .resolve(&source, search)?;
        let server = source.server().clone();
        // A `deop` must not overtake the `op` before it, so one that has to wait holds up the next.
        let mut last = server
            .last_profile_command
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = last.take().filter(|before| !before.is_finished());
        let resolved = match resolved {
            Ok(profiles) if before.is_none() => {
                drop(last);
                return run(&source, &profiles);
            }
            resolved => resolved,
        };
        let input = context.input.clone();
        let server_c = server.clone();
        *last = Some(
            server.spawn_expendable("the lookup of a player", async move {
                let profiles = match resolved {
                    Ok(profiles) => Ok(profiles),
                    Err(name) => GameProfileResult::look_up(&server_c, &name, search)
                        .await
                        .map(|profile| vec![profile])
                        .ok_or_else(GameProfileResult::unknown_player_syntax_error),
                };
                if let Some(before) = before {
                    let _ = before.await;
                }
                if let Err(error) = profiles.and_then(|profiles| run(&source, &profiles)) {
                    CommandDispatcher::send_error_to_source(source.as_ref(), error, &input);
                }
            }),
        );
        drop(last);
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::Duration,
    };

    use pumpkin_config::{op::Op, whitelist::WhitelistEntry};
    use pumpkin_util::PermissionLvl;

    use crate::{command::CommandSender, entity::ai::test_support};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn commands_do_not_wait_for_a_lookup_but_keep_their_order()
    -> Result<(), Box<dyn std::error::Error>> {
        let service = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/{{username}}", service.local_addr()?);
        let folder = tempfile::tempdir()?;
        let server = test_support::server_with(&folder, |config| {
            // The proxy checks the accounts, not this server.
            config.networking.proxy.enabled = true;
            config.networking.proxy.velocity.enabled = true;
            config.networking.java.authentication.profile_by_name_url = Some(url);
        })
        .await?;
        let banned = || {
            let list = server.data.banned_player_list.read();
            let list = list.unwrap_or_else(std::sync::PoisonError::into_inner);
            list.banned_players
                .iter()
                .map(|entry| entry.name.clone())
                .collect::<Vec<_>>()
        };

        server
            .data
            .user_cache
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .upsert(uuid::Uuid::from_u128(1), "Steve".into());
        let listed = || {
            let list = server.data.whitelist_config.read();
            let list = list.unwrap_or_else(std::sync::PoisonError::into_inner);
            list.whitelist.len()
        };
        let operators = || {
            let list = server.data.operator_config.read();
            let list = list.unwrap_or_else(std::sync::PoisonError::into_inner);
            list.ops.len()
        };
        for (id, name) in [(4, "Alex"), (5, "Notch")] {
            let id = uuid::Uuid::from_u128(id);
            server
                .data
                .operator_config
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .ops
                .push(Op::new(id, name.into(), PermissionLvl::Four, false));
        }
        // The first had the name before the player who has it now.
        for (id, name) in [(2, "Notch"), (3, "Alex")] {
            server
                .data
                .whitelist_config
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .whitelist
                .push(WhitelistEntry::new(uuid::Uuid::from_u128(id), name.into()));
        }

        // The service only answers after the commands returned.
        let source = CommandSender::Console.into_source(&server);
        let dispatcher = server.command_dispatcher.load();
        dispatcher.handle_command(&source, "ban notch");
        // Known without the service, but it has to wait for its turn.
        dispatcher.handle_command(&source, "ban steve");
        // This one means the entry, whoever has the name now.
        dispatcher.handle_command(&source, "whitelist remove alex");
        assert!(banned().is_empty());

        let (mut request, _) = service.accept()?;
        let _ = request.read(&mut [0; 1024])?;
        let body = r#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"Notch"}"#;
        let length = body.len();
        write!(
            request,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {length}\r\n\r\n{body}"
        )?;
        let bans = async {
            while banned().len() < 2 || listed() > 1 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), bans).await?;
        assert_eq!(banned(), ["Notch", "Steve"]);

        // Now the owner of the name is known, but the one on the list is another.
        dispatcher.handle_command(&source, "deop notch");
        let deop = async {
            while operators() > 1 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), deop).await?;
        server.shutdown().await;
        Ok(())
    }
}
