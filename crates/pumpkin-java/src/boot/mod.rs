//! Everything that has to be there before a plugin can run.

use std::path::Path;

use anyhow::{Context, bail};
use pumpkin_config::PluginsConfig;
use tracing::info;

use self::{java_home::JavaHome, layout::Layout};

mod eula;
mod java_home;
pub mod jvm;
pub mod layout;
mod memory;
mod paper;
mod scan;

pub struct Prepared {
    pub java: JavaHome,
    pub layout: Layout,
    /// The jars of Paper, its server first.
    pub paper: Vec<std::path::PathBuf>,
    /// What the owner wants for Java, after our own options.
    pub options: Vec<String>,
}

/// `None` if there is no Java plugin.
pub async fn prepare(
    server_folder: &Path,
    config: &PluginsConfig,
    found: impl FnOnce(),
) -> anyhow::Result<Option<Prepared>> {
    let settings = &config.java;
    if !config.enabled || !settings.enabled {
        return Ok(None);
    }
    let layout = Layout::new(server_folder)?;
    let plugins = scan::count_jars(&layout.plugins)?;
    if plugins == 0 {
        return Ok(None);
    }
    info!("Found {plugins} Java plugin files");
    found();
    if !jvm::has_bridge() {
        bail!("This build has no Java plugin support. See crates/pumpkin-java/README.md");
    }
    eula::check(&layout.root, &settings.arguments)?;
    let chosen = settings.java_home.clone();
    let java = tokio::task::spawn_blocking(move || java_home::find(chosen.as_deref()))
        .await
        .context("The search for Java failed")??;
    info!("Using Java {} in {}", java.version, java.home.display());
    let paper = paper::install(&layout.cache, &java, settings.download).await?;
    let mut options = Vec::from_iter(memory::option(settings.max_memory_mb));
    options.extend_from_slice(&settings.arguments);
    jvm::check(&java, &options).await?;
    Ok(Some(Prepared {
        java,
        layout,
        paper,
        options,
    }))
}
