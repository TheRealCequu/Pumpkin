//! Gets Paper. Its server must not be shipped with Phynix, so Paper's own launcher builds it on
//! this machine, once.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, bail, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::{io::AsyncWriteExt, process::Command};
use tracing::info;

use super::java_home::JavaHome;

const VERSION: &str = "26.4.1";
const BUILD: u32 = 84;
const SHA256: &str = "bebf90531d8c868288a0b820c37180f4d19fdfa382966ffcbf8fecf3db9641f7";
const BUILDS: &str = "https://fill.papermc.io/v3/projects/paper/versions";
const USER_AGENT: &str = concat!("Phynix/", env!("CARGO_PKG_VERSION"));
/// Written after everything else, so an interrupted installation starts again.
const INSTALLED: &str = "installed";

/// Returns the jars of Paper, the server first. Downloads and builds them if they are missing.
pub async fn install(cache: &Path, java: &JavaHome) -> anyhow::Result<Vec<PathBuf>> {
    let folder = cache.join("paper");
    let marker = folder.join(INSTALLED);
    if fs::read_to_string(&marker).is_ok_and(|build| build.trim() == SHA256) {
        return jars(&folder);
    }
    fs::create_dir_all(&folder)
        .with_context(|| format!("Could not create {}", folder.display()))?;
    let launcher = folder.join(format!("paper-{VERSION}-{BUILD}.jar"));
    if !fs::read(&launcher).is_ok_and(|bytes| hex::encode(Sha256::digest(bytes)) == SHA256) {
        info!("Downloading Paper {VERSION} build {BUILD}, once");
        download(&launcher).await?;
    }

    info!("Building Paper's server, once");
    for old in ["versions", "libraries"] {
        let _ = fs::remove_dir_all(folder.join(old));
    }
    let output = Command::new(java.executable())
        .current_dir(&folder)
        .args(["-Dpaperclip.patchonly=true", "-jar"])
        .arg(&launcher)
        .output()
        .await
        .context("Could not start Java")?;
    ensure!(
        output.status.success(),
        "Paper's launcher failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let jars = jars(&folder)?;
    fs::write(&marker, SHA256).with_context(|| format!("Could not write {}", marker.display()))?;
    Ok(jars)
}

async fn download(target: &Path) -> anyhow::Result<()> {
    let client = reqwest::Client::builder().user_agent(USER_AGENT).build()?;
    let build: Value = client
        .get(format!("{BUILDS}/{VERSION}/builds/{BUILD}"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let url = build["downloads"]["server:default"]["url"]
        .as_str()
        .context("PaperMC's answer names no download")?;

    let mut response = client.get(url).send().await?.error_for_status()?;
    let part = target.with_extension("part");
    let mut file = tokio::fs::File::create(&part).await?;
    let mut hash = Sha256::new();
    while let Some(bytes) = response.chunk().await? {
        hash.update(&bytes);
        file.write_all(&bytes).await?;
    }
    file.flush().await?;
    drop(file);
    if hex::encode(hash.finalize()) != SHA256 {
        fs::remove_file(&part)?;
        bail!("The download of Paper is damaged");
    }
    fs::rename(&part, target)?;
    Ok(())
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
