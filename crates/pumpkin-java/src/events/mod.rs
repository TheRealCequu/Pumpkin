//! Sends the events of the server to the plugins.
//!
//! To connect an event, implement [`JavaEvent`] for it in the file of its area, add the Bukkit
//! class to `EVENTS` of that file, and add the class to the Java file with the same name. The
//! server only fires events that somebody listens to, so one that no plugin wants costs nothing.

use std::{
    collections::{BTreeSet, HashSet},
    mem,
    sync::{Arc, LazyLock, Mutex, atomic::Ordering},
    time::Duration,
};

use jni::{
    Env, jni_sig, jni_str,
    objects::{JByteArray, JObject},
};
use prost::Message;
use pumpkin_core::{
    plugin::{
        BoxFuture, EventPriority, EventRwHandler, Payload,
        server::server_tick_start::ServerTickStartEvent,
    },
    server::Server,
};
use tracing::{info, warn};
use uuid::Uuid;

use crate::{
    Bridge,
    host::{JobError, ffi, lock, server_thread},
    proto::patchbukkit::events::{Event, event::Data},
};

mod block;
mod entity;
mod interaction;
mod inventory;
mod player;
mod projectile;
mod protection;
mod server;
pub mod world;

/// The thread that plugins get an event on.
pub enum Lane {
    /// The Java main thread.
    Main,
    /// A thread of the pool, for the events that Paper fires asynchronously. Events of the same
    /// kind stay in order for one player.
    Async(Uuid),
}

/// A Bukkit class, and what makes the server fire it.
type Connection = (&'static str, fn());

fn connections() -> impl Iterator<Item = &'static Connection> {
    [
        block::EVENTS,
        entity::EVENTS,
        interaction::EVENTS,
        inventory::EVENTS,
        player::EVENTS,
        projectile::EVENTS,
        protection::EVENTS,
        server::EVENTS,
        world::EVENTS,
    ]
    .into_iter()
    .flatten()
}

/// An event of the server that has a counterpart in Bukkit.
pub trait JavaEvent: Payload + 'static {
    /// What Java needs to build its event, or `None` if this one has no counterpart, for example
    /// because no player is involved.
    fn to_java(&self) -> Option<Event>;

    /// Takes over what the plugins changed.
    fn apply(&mut self, cancelled: bool, data: Data);

    fn lane(&self) -> Lane {
        Lane::Main
    }

    /// How long the server waits before it goes on without an answer. `None`: as long as it takes.
    fn patience(&self) -> Option<Duration> {
        None
    }

    /// Called instead of `apply` if Java has no answer.
    fn unanswered(&mut self) {}

    /// Called when the plugins are done, also if they never saw it.
    fn finish(&self) {}
}

struct ToJava;

impl<E: JavaEvent> EventRwHandler<E> for ToJava {
    fn handle<'a>(&'a self, _: &'a Arc<Server>, event: &'a mut E) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let Ok(bridge) = crate::bridge() else {
                return;
            };
            // While Paper starts and stops, only what the plugins do themselves is for them.
            if !bridge.active.load(Ordering::Acquire) && !server_thread::is_current() {
                return;
            }
            let Some(message) = event.to_java() else {
                return;
            };
            let answer = fire(bridge, E::get_name_static(), &message, event.lane());
            let answer = match event.patience() {
                Some(patience) => tokio::time::timeout(patience, answer).await.ok().flatten(),
                None => answer.await,
            };
            if let Some(Event {
                cancelled,
                data: Some(data),
            }) = answer
            {
                event.apply(cancelled, data);
            } else {
                event.unanswered();
            }
            event.finish();
        })
    }
}

/// Returns the event as the plugins left it. `None` if they never saw it; the log says why.
async fn fire(bridge: &Bridge, name: &'static str, event: &Event, lane: Lane) -> Option<Event> {
    let event = event.encode_to_vec();
    let work = move |env: &mut Env<'_>| {
        if ffi::has_stack(ffi::EVENT_STACK_LIMIT) {
            return dispatch(env, &event);
        }
        warn!("Plugins cause {name} inside itself again and again. They don't see this one.");
        Ok(None)
    };
    let answer = match lane {
        Lane::Main => bridge.main.run(name, work).await,
        Lane::Async(player) => bridge.pool.run(Some(player), name, work).await,
    };
    answer.ok().flatten()
}

fn dispatch(env: &mut Env<'_>, event: &[u8]) -> Result<Option<Event>, JobError> {
    let event = env.byte_array_from_slice(event)?;
    let answer: JObject<'_> = env
        .call_static_method(
            jni_str!("org/patchbukkit/events/Dispatch"),
            jni_str!("fire"),
            jni_sig!("([B)[B"),
            &[(&event).into()],
        )?
        .l()?;
    if answer.is_null() {
        return Ok(None);
    }
    let answer = JByteArray::cast_local(env, answer)?;
    let answer = env.convert_byte_array(answer)?;
    Event::decode(answer.as_slice())
        .map(Some)
        .map_err(|error| JobError::Java(format!("the answer is no event: {error}")))
}

/// The Bukkit classes that plugins listen to and that nothing fires.
static MISSING: LazyLock<Mutex<BTreeSet<String>>> = LazyLock::new(Mutex::default);

/// The Bukkit classes that plugins can listen to.
pub fn connected() -> Vec<String> {
    connections().map(|(name, _)| (*name).to_owned()).collect()
}

/// Connects the Bukkit event `class`, because `plugin` listens to it.
pub fn listen_to(class: &str, plugin: &str) {
    if let Some((_, connect)) = connections().find(|(name, _)| *name == class) {
        connect();
        return;
    }
    let started = crate::bridge().is_ok_and(|bridge| bridge.active.load(Ordering::Acquire));
    let name = class.rsplit('.').next().unwrap_or(class).to_owned();
    if started {
        warn!("{plugin} listens to {name}, which Phynix does not have yet");
    } else {
        lock(&MISSING).insert(name);
    }
}

/// Registers the handler of `E`, once.
fn listen<E: JavaEvent>() {
    static LISTENING: LazyLock<Mutex<HashSet<&'static str>>> = LazyLock::new(Mutex::default);

    let name = E::get_name_static();
    if let Ok(server) = crate::server()
        && lock(&LISTENING).insert(name)
    {
        server.plugin_manager.register_blocking::<E, _>(
            Arc::new(ToJava),
            EventPriority::Normal,
            Some(SOURCE.to_owned()),
        );
    }
}

/// The name of our handlers in the server.
const SOURCE: &str = "Java plugins";

struct Ticks;

impl EventRwHandler<ServerTickStartEvent> for Ticks {
    fn handle<'a>(
        &'a self,
        _: &'a Arc<Server>,
        _: &'a mut ServerTickStartEvent,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async {
            if let Ok(bridge) = crate::bridge()
                && bridge.active.load(Ordering::Acquire)
            {
                // The log has every failure already.
                let _ = bridge.main.tick(crate::calls::scheduler::tick).await;
            }
        })
    }
}

/// Runs the Java part of every server tick from now on, and tells which events are missing.
pub fn start_ticking(server: &Server) {
    player::always_listen();
    inventory::always_listen();
    world::always_listen();
    server
        .plugin_manager
        .register_blocking::<ServerTickStartEvent, _>(
            Arc::new(Ticks),
            EventPriority::Normal,
            Some(SOURCE.to_owned()),
        );
    let missing: Vec<String> = mem::take(&mut *lock(&MISSING)).into_iter().collect();
    if !missing.is_empty() {
        info!(
            "Java plugins listen to events that Phynix does not have yet: {}",
            missing.join(", ")
        );
    }
}
