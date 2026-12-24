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

use anyhow::anyhow;
use jni::{jni_sig, jni_str};
use pumpkin_config::PluginsConfig;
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
    clippy::empty_structs_with_brackets,
    unreachable_pub,
    reason = "generated from proto/"
)]
mod proto {
    include!(concat!(env!("OUT_DIR"), "/proto.rs"));
}

/// How long the plugins may take to stop.
const DISABLE_TIME: Duration = Duration::from_secs(25);
/// Nobody waits for a job that is older than this when the server stops.
const HANG_TIME: Duration = Duration::from_secs(10);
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
    /// nothing else happens.
    ///
    /// The server must not start after an error. The plugin that protects it could be missing.
    /// `found` is called if there are plugins, because the rest can take minutes.
    pub async fn prepare(
        server_folder: &Path,
        config: &PluginsConfig,
        found: impl FnOnce(),
    ) -> anyhow::Result<Option<Self>> {
        Ok(boot::prepare(server_folder, config, found).await?.map(Self))
    }

    /// Starts Java and enables the plugins. The worlds have to be there, but nothing ticks and
    /// no player is there yet.
    pub async fn boot(self, server: &Arc<Server>) -> anyhow::Result<RunningPlugins> {
        let bridge = BRIDGE.get_or_init(|| Bridge {
            server: Arc::clone(server),
            main: ServerThread::default(),
            pool: AsyncPool::default(),
            active: AtomicBool::new(false),
        });
        boot::jvm::start(&self.0).await?;
        server.tick_in_order();
        watchdog::start(bridge);

        let [plugins, cache] = [&self.0.layout.plugins, &self.0.layout.cache]
            .map(|path| path.to_string_lossy().into_owned());
        let booted = bridge.main.run("the start of Paper", move |env| {
            let plugins = env.new_string(plugins)?;
            let cache = env.new_string(cache)?;
            env.call_static_method(
                jni_str!("org/patchbukkit/bootstrap/HeadlessPaperServer"),
                jni_str!("boot"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
                &[(&plugins).into(), (&cache).into()],
            )?;
            Ok(())
        });
        let booted = unless_stopped(server, booted).await;
        if let Err(error) = booted {
            bridge.main.close(CLOSE_TIME);
            return Err(error);
        }
        commands::connect(server);
        Ok(RunningPlugins(bridge))
    }
}

/// Whoever stops the server while it starts does not want to wait for a plugin that hangs.
async fn unless_stopped(
    server: &Server,
    start: impl Future<Output = Result<(), host::JobError>>,
) -> anyhow::Result<()> {
    let stopped = async {
        server.stop_token.cancelled().await;
        tokio::time::sleep(DISABLE_TIME).await;
    };
    tokio::select! {
        // The log has the stack trace already.
        started = start => started.map_err(|_| anyhow!("Paper did not start, see the error above")),
        () = stopped => Err(anyhow!("The start of the plugins took too long")),
    }
}

/// The plugins, once they are enabled.
pub struct RunningPlugins(&'static Bridge);

impl RunningPlugins {
    /// Tells the plugins that the server is there. From here on they get events and ticks, so
    /// call it before both begin. After an error only [`Self::stop`] is left.
    pub async fn ready(&self) -> anyhow::Result<()> {
        unless_stopped(&self.0.server, self.on_paper("the ready server", "ready")).await?;
        events::start_ticking(&self.0.server);
        self.0.active.store(true, Ordering::Release);
        let told = async {
            events::world::tell_all(self.0).await;
            Ok(())
        };
        unless_stopped(&self.0.server, told).await?;
        self.0.main.start_ticking();
        Ok(())
    }

    /// Disables the plugins while the players are still online, as soon as nothing ticks any
    /// more, and ends the Java threads. Nothing calls Java afterwards. A plugin that hangs only
    /// delays this.
    pub async fn stop(self) {
        let Bridge {
            server,
            main,
            pool,
            active,
        } = self.0;
        server.ticks_ended().await;
        active.store(false, Ordering::Release);
        main.stop_ticking();

        let hanging = main.running().filter(|job| job.since.elapsed() > HANG_TIME);
        if let Some(job) = hanging {
            error!(
                "Java is still busy with {}, so the plugins can't be disabled",
                job.what
            );
        } else {
            info!("Disabling the Java plugins");
            let disabled = self.on_paper("the end of the plugins", "disablePlugins");
            if tokio::time::timeout(DISABLE_TIME, disabled).await.is_err() {
                warn!(
                    "The Java plugins did not stop within {} seconds, going on without them",
                    DISABLE_TIME.as_secs()
                );
            }
        }
        pool.close();
        if !main.close(CLOSE_TIME) {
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
