//! Runs plugins for Bukkit, Spigot, Paper and Folia.
//!
//! The server creates a Java virtual machine in its own process and starts the real Paper in it,
//! without worlds and connections of its own. The Java half of the bridge (`java/`) sends
//! what plugins do to the server ([`calls`]) and the server sends its events to the plugins
//! ([`events`]).

#![cfg_attr(test, allow(clippy::expect_used))]

use std::{
    path::Path,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use jni::{jni_sig, jni_str};
use pumpkin_core::server::Server;
use tracing::{error, info, warn};

use crate::{
    boot::Prepared,
    host::{async_pool::AsyncPool, ffi::CallResult, server_thread::ServerThread, watchdog},
};

mod boot;
mod calls;
mod commands;
mod events;
pub mod host;

#[allow(
    clippy::all,
    clippy::nursery,
    clippy::pedantic,
    unreachable_pub,
    reason = "generated from proto/"
)]
mod proto {
    include!(concat!(env!("OUT_DIR"), "/proto.rs"));
}

/// How long the plugins may take to stop.
const DISABLE_TIME: Duration = Duration::from_secs(30);
const CLOSE_TIME: Duration = Duration::from_secs(5);

/// What a call or an event needs. There is one Java virtual machine per process.
struct Bridge {
    server: Arc<Server>,
    main: ServerThread,
    pool: AsyncPool,
    /// Whether plugins get events and ticks.
    active: AtomicBool,
}

static BRIDGE: OnceLock<Bridge> = OnceLock::new();

fn bridge() -> CallResult<&'static Bridge> {
    BRIDGE.get().ok_or_else(|| "no server is running".into())
}

fn server() -> CallResult<&'static Arc<Server>> {
    bridge().map(|bridge| &bridge.server)
}

/// Waits for a future on the thread of a call.
///
/// Don't wait for something that needs a region tick or the Java main thread: both may be
/// waiting for this call.
fn wait<F: Future>(future: F) -> CallResult<F::Output> {
    let runtime = &server()?.runtime;
    Ok(if tokio::runtime::Handle::try_current().is_ok() {
        tokio::task::block_in_place(|| runtime.block_on(future))
    } else {
        runtime.block_on(future)
    })
}

/// The Java plugins that were found, with everything they need to run.
pub struct JavaPlugins(Prepared);

impl JavaPlugins {
    /// Looks for Java plugins in `server_folder`, for Java and for Paper. Without such plugins
    /// nothing else happens. The log says why plugins can't run.
    pub async fn prepare(server_folder: &Path) -> Option<Self> {
        match boot::prepare(server_folder).await {
            Ok(prepared) => prepared.map(Self),
            Err(error) => {
                error!("The Java plugins are not loaded: {error:#}");
                None
            }
        }
    }

    /// Starts Java and enables the plugins. The worlds have to be there, players must not.
    pub async fn boot(self, server: &Arc<Server>) -> Option<RunningPlugins> {
        let bridge = BRIDGE.get_or_init(|| Bridge {
            server: Arc::clone(server),
            main: ServerThread::default(),
            pool: AsyncPool::default(),
            active: AtomicBool::new(false),
        });
        if let Err(error) = boot::jvm::start(&self.0).await {
            error!("The Java plugins are not loaded: {error:#}");
            return None;
        }
        server.tick_in_order();
        watchdog::start(bridge);

        let [plugins, cache] = [&self.0.layout.plugins, &self.0.layout.cache]
            .map(|path| path.to_string_lossy().into_owned());
        let booted = bridge
            .main
            .run("the start of Paper", move |env| {
                let plugins = env.new_string(plugins)?;
                let cache = env.new_string(cache)?;
                env.call_static_method(
                    jni_str!("org/patchbukkit/bootstrap/HeadlessPaperServer"),
                    jni_str!("boot"),
                    jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
                    &[(&plugins).into(), (&cache).into()],
                )?;
                Ok(())
            })
            .await;
        if booted.is_err() {
            error!("The Java plugins are not loaded.");
            bridge.main.close(CLOSE_TIME);
            return None;
        }
        commands::connect(server);
        Some(RunningPlugins(bridge))
    }
}

/// The plugins, once they are enabled.
pub struct RunningPlugins(&'static Bridge);

impl RunningPlugins {
    /// Tells the plugins that the server is there. Call it before players can join.
    pub async fn ready(&self) {
        let _ = self.on_paper("the ready server", "ready").await;
        events::start_ticking(&self.0.server);
        self.0.active.store(true, Ordering::Release);
        self.0.main.set_ticking(true);
    }

    /// Disables the plugins. They may still use the players and the worlds.
    pub async fn disable_plugins(&self) {
        self.0.active.store(false, Ordering::Release);
        self.0.main.set_ticking(false);
        info!("Disabling the Java plugins");
        let disabled = self.on_paper("the end of the plugins", "disablePlugins");
        if tokio::time::timeout(DISABLE_TIME, disabled).await.is_err() {
            warn!(
                "The Java plugins did not stop within {} seconds, going on without them",
                DISABLE_TIME.as_secs()
            );
        }
    }

    /// Ends the Java threads. Nothing calls Java afterwards.
    pub fn stop(self) {
        self.0.pool.close();
        if !self.0.main.close(CLOSE_TIME) {
            warn!("The Java main thread is still busy, going on without it");
        }
    }

    async fn on_paper(
        &self,
        what: &'static str,
        method: &'static str,
    ) -> Result<(), host::JobError> {
        self.0
            .main
            .run(what, move |env| {
                env.call_static_method(
                    jni_str!("org/patchbukkit/bootstrap/HeadlessPaperServer"),
                    jni::strings::JNIString::from(method),
                    jni_sig!("()V"),
                    &[],
                )?;
                Ok(())
            })
            .await
    }
}
