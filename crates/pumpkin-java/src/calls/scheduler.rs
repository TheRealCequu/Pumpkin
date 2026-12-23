//! The part of a server tick that runs in Java: the schedulers of Bukkit, Paper and Folia, and
//! everything that plugins put into Paper's queues for its main thread.

use jni::{Env, jni_sig, jni_str};

use crate::host::JobError;

pub fn tick(env: &mut Env<'_>) -> Result<(), JobError> {
    env.call_static_method(
        jni_str!("org/patchbukkit/bootstrap/SchedulerBridge"),
        jni_str!("tick"),
        jni_sig!("()V"),
        &[],
    )?;
    Ok(())
}
