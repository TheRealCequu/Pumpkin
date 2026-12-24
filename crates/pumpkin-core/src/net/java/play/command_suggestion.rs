#[allow(clippy::wildcard_imports)]
use super::*;
use crate::command::commands::phynix::hide_secret;
use crate::command::context::command_source::Origin;
use crate::command::dispatcher::CommandDispatcher;
use crate::net::ClientPlatform;
use crate::plugin::player::player_tab_complete::PlayerTabCompleteEvent;
use pumpkin_protocol::java::client::play::CommandSuggestion;

/// More than anybody reads, and a plugin may offer every item there is.
const MAX_SUGGESTIONS: usize = 1000;

/// A request of the client: its id and the text so far.
type Request = (VarInt, String);

/// Plugins may take their time, so only one request of a player is worked on. Of those that come
/// in the meantime only the newest counts.
#[derive(Default)]
pub struct Suggesting {
    is_running: bool,
    next: Option<Request>,
}

impl Suggesting {
    /// Whether somebody has to start working on `next`.
    fn starts(&mut self, request: Request) -> bool {
        self.next = Some(request);
        !std::mem::replace(&mut self.is_running, true)
    }

    const fn take_next(&mut self) -> Option<Request> {
        self.is_running = self.next.is_some();
        self.next.take()
    }
}

impl JavaClient {
    pub fn handle_command_suggestion(
        &self,
        player: &Arc<Player>,
        packet: &SCommandSuggestion<'_>,
        server: &Arc<Server>,
    ) {
        let request = (packet.id, packet.command.to_string());
        if !lock(&self.suggesting).starts(request) {
            return;
        }
        let contained_by = player.clone();
        let player = player.clone();
        let task_server = server.clone();
        let suggestions = async move {
            let ClientPlatform::Java(client) = player.client.as_ref() else {
                return;
            };
            loop {
                let next = lock(&client.suggesting).take_next();
                let Some((id, buffer)) = next else {
                    return;
                };
                suggest(&player, &task_server, id, buffer).await;
            }
        };
        server.spawn_task(contained_by.contained("a command suggestion", suggestions));
    }
}

fn lock(suggesting: &std::sync::Mutex<Suggesting>) -> std::sync::MutexGuard<'_, Suggesting> {
    suggesting
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Plugins neither see nor answer a command of the server that they can't replace, and no secret
/// in another one.
fn is_private(buffer: &str, dispatcher: &CommandDispatcher) -> bool {
    let name = buffer.trim_start_matches('/').split_whitespace().next();
    name.is_some_and(|name| dispatcher.is_protected(name)) || hide_secret(buffer) != buffer
}

async fn suggest(player: &Arc<Player>, server: &Arc<Server>, id: VarInt, buffer: String) {
    let mut event = PlayerTabCompleteEvent::new(player.clone(), buffer);
    if !is_private(&event.buffer, &server.command_dispatcher.load()) {
        event = server.plugin_manager.fire(server, event).await;
    }
    if event.cancelled {
        return;
    }
    let buffer = event.buffer;
    let (range, matches) = if event.handled {
        let start = buffer.rfind(' ').map_or(0, |space| space + 1);
        (start..buffer.len(), event.completions)
    } else {
        // Clients know the names of the commands themselves.
        if !buffer.contains(char::is_whitespace) {
            return;
        }
        // The screen of a command block leaves the slash out.
        let slash = usize::from(buffer.starts_with('/'));
        let source = player.get_command_source(server).with_origin(Origin::Typed);
        let line = buffer[slash..].to_owned();
        let task_server = server.clone();
        let suggestions = tokio::task::spawn_blocking(move || {
            let dispatcher = task_server.command_dispatcher.load();
            dispatcher.suggest_with_range(&line, &source)
        });
        let Ok(suggestions) = suggestions.await else {
            return;
        };
        let matches = suggestions
            .suggestions
            .into_iter()
            .map(|suggestion| (suggestion.text.cached_text().clone(), suggestion.tooltip))
            .collect();
        let range = suggestions.range;
        (range.start + slash..range.end + slash, matches)
    };
    // The client counts UTF-16 units.
    let units =
        |text: Option<&str>| VarInt(text.map_or(0, |text| text.encode_utf16().count()) as i32);
    let response = CCommandSuggestions::new(
        id,
        units(buffer.get(..range.start)),
        units(buffer.get(range)),
        matches
            .into_iter()
            .take(MAX_SUGGESTIONS)
            .map(|(text, tooltip)| CommandSuggestion::new(text, tooltip))
            .collect(),
    );
    player.try_send_client_packet(&response);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_newest_request_waits() {
        let request = |id| (VarInt(id), String::new());
        let mut suggesting = Suggesting::default();
        assert!(suggesting.starts(request(1)));
        assert_eq!(suggesting.take_next().map(|(id, _)| id.0), Some(1));
        assert!(!suggesting.starts(request(2)));
        assert!(!suggesting.starts(request(3)));
        assert_eq!(suggesting.take_next().map(|(id, _)| id.0), Some(3));
        assert!(suggesting.take_next().is_none());
        assert!(suggesting.starts(request(4)));
    }

    #[test]
    fn plugins_see_no_secret_that_somebody_types() {
        let mut dispatcher = CommandDispatcher::new();
        dispatcher.protect("phynix");
        for line in [
            "/phynix ",
            "/execute run phynix config set proxy.velocity.secret hun",
        ] {
            assert!(is_private(line, &dispatcher), "{line}");
        }
        assert!(!is_private("/home set ", &dispatcher));
    }
}
