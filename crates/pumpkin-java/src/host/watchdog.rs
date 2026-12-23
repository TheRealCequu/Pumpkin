//! Tells which plugin holds up the server.

use std::{sync::atomic::Ordering, thread, time::Duration};

use jni::{jni_sig, jni_str, objects::JString};
use tracing::{error, warn};

use super::{JobError, with_env};
use crate::Bridge;

/// A job that runs longer than this is logged, once.
const PATIENCE: Duration = Duration::from_secs(10);
/// The same for the start, when Paper loads all its classes.
const START_PATIENCE: Duration = Duration::from_mins(1);

pub(crate) fn start(bridge: &'static Bridge) {
    let main = &bridge.main;
    let started = thread::Builder::new()
        .name("Java-Watchdog".to_owned())
        .spawn(move || {
            let mut reported = None;
            while !main.has_ended() {
                thread::sleep(Duration::from_secs(1));
                let Some(job) = main.running() else {
                    continue;
                };
                let patience = if bridge.active.load(Ordering::Acquire) {
                    PATIENCE
                } else {
                    START_PATIENCE
                };
                if job.since.elapsed() < patience || reported == Some(job.since) {
                    continue;
                }
                reported = Some(job.since);
                let place = describe().unwrap_or_else(|error| error.to_string());
                warn!(
                    "Java has been busy with {} for {} seconds. {place}",
                    job.what,
                    job.since.elapsed().as_secs()
                );
            }
        });
    if let Err(error) = started {
        error!("Could not start the watchdog of the Java main thread: {error}");
    }
}

fn describe() -> Result<String, JobError> {
    with_env(|env| {
        let text = env
            .call_static_method(
                jni_str!("org/patchbukkit/bridge/NativeLoop"),
                jni_str!("describe"),
                jni_sig!("()Ljava/lang/String;"),
                &[],
            )?
            .l()?;
        Ok(JString::cast_local(env, text)?.try_to_string(env)?)
    })
}
