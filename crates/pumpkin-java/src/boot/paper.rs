//! Gets Paper. Its server must not be shipped with Phynix, so Paper's own launcher builds it on
//! this machine, once.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

use anyhow::{Context, ensure};
use sha2::{Digest, Sha256};
use tokio::{
    io::AsyncWriteExt,
    process::Command,
    time::{sleep, timeout},
};
use tracing::{info, warn};

use super::java_home::JavaHome;

const VERSION: &str = "26.4.1";
const BUILD: u32 = 84;
const SHA256: &str = "bebf90531d8c868288a0b820c37180f4d19fdfa382966ffcbf8fecf3db9641f7";
const DOWNLOADS: &str = "https://fill-data.papermc.io/v1/objects";
const USER_AGENT: &str = concat!("Phynix/", env!("CARGO_PKG_VERSION"));
const CONNECT_TIME: Duration = Duration::from_secs(10);
/// How long a download may stand still.
const READ_TIME: Duration = Duration::from_secs(30);
const BUILD_TIME: Duration = Duration::from_mins(10);
const PROGRESS_TIME: Duration = Duration::from_secs(5);
/// The pauses before the second and the third try.
const PAUSES: [Duration; 2] = [Duration::from_secs(3), Duration::from_secs(15)];
/// Written after everything else, so an interrupted installation starts again.
const INSTALLED: &str = "installed";

/// Returns the jars of Paper, the server first. If they are missing, `download` allows to get and
/// build them.
pub async fn install(
    cache: &Path,
    java: &JavaHome,
    download: bool,
) -> anyhow::Result<Vec<PathBuf>> {
    let folder = cache.join("paper");
    let marker = folder.join(INSTALLED);
    if let Ok(installed) = fs::read_to_string(&marker)
        && let Ok(jars) = jars(&folder)
    {
        if installed == describe(&jars)? {
            return Ok(jars);
        }
        warn!(
            "Paper in {} is damaged or belongs to another version of Phynix",
            folder.display()
        );
    }
    ensure!(
        download,
        "Java plugins need Paper {VERSION} build {BUILD}, which is not complete in {}, and \
         plugins.java.download is off",
        folder.display()
    );
    fs::create_dir_all(&folder)
        .with_context(|| format!("Could not create {}", folder.display()))?;
    let launcher = folder.join(format!("paper-{VERSION}-{BUILD}.jar"));
    if !fs::read(&launcher).is_ok_and(|bytes| hex::encode(Sha256::digest(bytes)) == SHA256) {
        info!("Downloading Paper {VERSION} build {BUILD}, once");
        repeat("The download of Paper", async || fetch(&launcher).await).await?;
    }
    info!("Building Paper's server, once. This can take a few minutes");
    repeat("Building Paper's server", async || {
        build(&folder, &launcher, java).await
    })
    .await?;
    let jars = jars(&folder)?;
    fs::write(&marker, describe(&jars)?)
        .with_context(|| format!("Could not write {}", marker.display()))?;
    Ok(jars)
}

/// Tries it three times, because both steps need the internet.
async fn repeat(what: &str, attempt: impl AsyncFn() -> anyhow::Result<()>) -> anyhow::Result<()> {
    for pause in PAUSES {
        let Err(error) = attempt().await else {
            return Ok(());
        };
        warn!(
            "{what} failed, trying again in {} seconds: {error:#}",
            pause.as_secs()
        );
        sleep(pause).await;
    }
    attempt().await.with_context(|| format!("{what} failed"))
}

/// Paper's launcher loads Minecraft's server and the libraries, and puts its changes in.
async fn build(folder: &Path, launcher: &Path, java: &JavaHome) -> anyhow::Result<()> {
    for old in ["versions", "libraries"] {
        let _ = fs::remove_dir_all(folder.join(old));
    }
    let launched = Command::new(java.executable())
        .current_dir(folder)
        .args(["-Dpaperclip.patchonly=true", "-jar"])
        .arg(launcher)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = timeout(BUILD_TIME, launched)
        .await
        .context("it took too long")?
        .context("Java could not be started")?;
    ensure!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

async fn fetch(target: &Path) -> anyhow::Result<()> {
    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(CONNECT_TIME)
        .read_timeout(READ_TIME)
        .build()?;
    let url = format!("{DOWNLOADS}/{SHA256}/paper-{VERSION}-{BUILD}.jar");
    let mut response = client.get(url).send().await?.error_for_status()?;
    let size = response.content_length();

    let part = target.with_extension("part");
    let mut file = tokio::fs::File::create(&part).await?;
    let mut hash = Sha256::new();
    let mut loaded = 0;
    let mut told = Instant::now();
    while let Some(bytes) = response.chunk().await? {
        hash.update(&bytes);
        file.write_all(&bytes).await?;
        loaded += bytes.len() as u64;
        if told.elapsed() >= PROGRESS_TIME {
            told = Instant::now();
            let of = size.map_or_else(String::new, |size| format!(" of {}", size >> 20));
            info!("Downloaded {}{of} MB", loaded >> 20);
        }
    }
    file.flush().await?;
    drop(file);
    ensure!(
        hex::encode(hash.finalize()) == SHA256,
        "the file is damaged"
    );
    fs::rename(&part, target)?;
    Ok(())
}

/// The build and the size of each jar, to find one that was cut off.
fn describe(jars: &[PathBuf]) -> anyhow::Result<String> {
    let mut lines = vec![SHA256.to_owned()];
    for jar in jars {
        let size = fs::metadata(jar)?.len();
        let name = jar.file_name().unwrap_or_default().display();
        lines.push(format!("{size} {name}"));
    }
    Ok(lines.join("\n"))
}

fn jars(folder: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    collect(&folder.join("versions").join(VERSION), &mut found)?;
    ensure!(found.len() == 1, "Paper's launcher built no server");
    let mut libraries = Vec::new();
    collect(&folder.join("libraries"), &mut libraries)?;
    // The order decides which class wins, so it must not depend on the file system.
    libraries.sort();
    found.append(&mut libraries);
    Ok(found)
}

fn collect(folder: &Path, jars: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    let entries =
        fs::read_dir(folder).with_context(|| format!("Could not read {}", folder.display()))?;
    for entry in entries {
        let path = entry?.path();
        if path.is_dir() {
            collect(&path, jars)?;
        } else if path.extension().is_some_and(|extension| extension == "jar") {
            jars.push(path);
        }
    }
    Ok(())
}
