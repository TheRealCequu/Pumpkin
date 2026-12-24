//! Creates the Java virtual machine and connects both halves of the bridge.

use std::{
    env,
    ffi::c_void,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    thread,
};

use anyhow::{Context, bail, ensure};
use jni::{
    Env, InitArgsBuilder, JNIVersion, JavaVM, NativeMethod, jni_sig, jni_str, objects::JLongArray,
    strings::JNIString,
};
use tokio::{process::Command, sync::oneshot};

use super::{Prepared, java_home::JavaHome};
use crate::{
    calls::fast_path,
    host::{async_pool::STACK_SIZE, ffi::SERVICES},
};

/// The Java half, or `None` if it was not built before this crate.
#[cfg(not(no_java_bridge))]
static BRIDGE: Option<&[u8]> = Some(include_bytes!(env!("PHYNIX_JAVA_BRIDGE")));
#[cfg(no_java_bridge)]
static BRIDGE: Option<&[u8]> = None;

const OPTIONS: &[&str] = &[
    // Signals belong to the server.
    "-Xrs",
    "-XX:+IgnoreUnrecognizedVMOptions",
    // The bridge changes classes of Paper while they are loaded.
    "-XX:+EnableDynamicAgentLoading",
    "-Djdk.attach.allowAttachSelf=true",
    "-Dnet.bytebuddy.experimental=true",
    "--enable-native-access=ALL-UNNAMED",
    "--enable-final-field-mutation=ALL-UNNAMED",
    "--add-opens=java.base/java.lang=ALL-UNNAMED",
    // Protobuf would use an API of Java that warns on every start.
    "-Dcom.google.protobuf.useUnsafe=false",
];

/// Asks Java whether it can start with these options. Inside of the server it would end the
/// whole process instead of returning an error.
pub async fn check(java: &JavaHome, options: &[String]) -> anyhow::Result<()> {
    let output = Command::new(java.executable())
        .args(OPTIONS)
        .args(options)
        .arg("-version")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .context("Java could not be started")?;
    ensure!(
        output.status.success(),
        "Java does not start with these options, look at max_memory_mb and arguments of plugins.java:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

/// Starts the virtual machine and the Java main thread, which then waits for jobs.
pub async fn start(prepared: &Prepared) -> anyhow::Result<()> {
    let library = prepared.java.library()?;
    let options = options(prepared)?;
    let (sender, started) = oneshot::channel();
    // The thread that creates it stays its first thread, so no thread of the server does.
    thread::Builder::new()
        .name("Java-Start".to_owned())
        .stack_size(STACK_SIZE)
        .spawn(move || {
            let _ = sender.send(create(&library, options));
        })
        .context("Could not start a thread")?;
    started.await.context("Java crashed while it started")?
}

/// Developers try another jar without a build of the server.
fn other_bridge() -> Option<PathBuf> {
    env::var_os("PHYNIX_JAVA_BRIDGE").map(PathBuf::from)
}

pub fn has_bridge() -> bool {
    BRIDGE.is_some() || other_bridge().is_some()
}

/// The jar of the Java half.
fn bridge(cache: &Path) -> anyhow::Result<PathBuf> {
    // Java writes the classes that it changes there.
    let folder = cache.join("bridge");
    fs::create_dir_all(&folder)
        .with_context(|| format!("Could not create {}", folder.display()))?;
    if let Some(jar) = other_bridge() {
        return Ok(jar);
    }
    let file = folder.join("patchbukkit.jar");
    let jar = BRIDGE.context("This build has no Java plugin support.")?;
    if !fs::read(&file).is_ok_and(|old| old == jar) {
        let part = file.with_extension(format!("{}.part", std::process::id()));
        fs::write(&part, jar)
            .and_then(|()| fs::rename(&part, &file))
            .with_context(|| format!("Could not write {}", file.display()))?;
    }
    Ok(file)
}

fn options(prepared: &Prepared) -> anyhow::Result<Vec<String>> {
    let bridge = bridge(&prepared.layout.cache)?;
    let mut class_path = vec![bridge.clone()];
    class_path.extend_from_slice(&prepared.paper);
    let class_path =
        env::join_paths(class_path).context("The path of the server must not contain ':'")?;
    let mut options = vec![
        format!("-Djava.class.path={}", text(Path::new(&class_path))?),
        format!("-javaagent:{}", text(&bridge)?),
        format!("-XX:ThreadStackSize={}", STACK_SIZE / 1024),
    ];
    options.extend(OPTIONS.iter().map(|&option| option.to_owned()));
    options.extend_from_slice(&prepared.options);
    Ok(options)
}

fn text(path: &Path) -> anyhow::Result<&str> {
    path.to_str()
        .with_context(|| format!("Java can't read the path {}", path.display()))
}

fn create(library: &PathBuf, options: Vec<String>) -> anyhow::Result<()> {
    let mut args = InitArgsBuilder::new().version(JNIVersion::V21);
    for option in options {
        args = args.option(option);
    }
    let vm = JavaVM::with_libjvm(args.build()?, || Ok(library)).context("Java did not start")?;
    let connected = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        connect(env).inspect_err(|_| env.exception_describe())
    });
    if let Err(error) = connected {
        bail!("The two halves of the bridge do not fit together: {error}");
    }
    vm.detach_current_thread()?;
    Ok(())
}

fn connect(env: &mut Env<'_>) -> jni::errors::Result<()> {
    for service in SERVICES {
        let addresses: Vec<i64> = service
            .calls
            .iter()
            .map(|&call| (call as usize).cast_signed() as i64)
            .collect();
        let addresses = long_array(env, &addresses)?;
        let names = env.new_string(service.names)?;
        env.call_static_method(
            JNIString::from(service.class),
            jni_str!("init"),
            jni_sig!("(Ljava/lang/String;[J)V"),
            &[(&names).into(), (&addresses).into()],
        )?;
    }
    let (names, addresses): (Vec<_>, Vec<_>) = fast_path::functions()
        .map(|(name, function)| (name, (function as usize).cast_signed() as i64))
        .into_iter()
        .unzip();
    let names = env.new_string(names.join(","))?;
    let addresses = long_array(env, &addresses)?;
    env.call_static_method(
        jni_str!("org/patchbukkit/bridge/NativeFastPathFfi"),
        jni_str!("init"),
        jni_sig!("(Ljava/lang/String;[J)V"),
        &[(&names).into(), (&addresses).into()],
    )?;

    let class = env.find_class(jni_str!("org/patchbukkit/bridge/NativeLoop"))?;
    // SAFETY: `work` has the signature of a static native method without arguments.
    unsafe {
        let method =
            NativeMethod::from_raw_parts(jni_str!("run"), jni_str!("()V"), work as *mut c_void);
        env.register_native_methods(&class, &[method])
    }?;
    env.call_static_method(&class, jni_str!("start"), jni_sig!("()V"), &[])?;
    Ok(())
}

fn long_array<'local>(
    env: &mut Env<'local>,
    values: &[i64],
) -> jni::errors::Result<JLongArray<'local>> {
    let array = env.new_long_array(values.len())?;
    array.set_region(env, 0, values)?;
    Ok(array)
}

/// `NativeLoop.run()`, the body of the Java main thread.
extern "system" fn work(_env: *mut c_void, _class: *mut c_void) {
    if let Ok(bridge) = crate::bridge() {
        bridge.main.work();
    }
}
