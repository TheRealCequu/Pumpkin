//! Everything that has to be there before a plugin can run.

use std::path::Path;

use anyhow::{Context, bail};
use tracing::info;

use self::{java_home::JavaHome, layout::Layout};

mod eula;
mod java_home;
pub mod jvm;
pub mod layout;
mod paper;
mod scan;

pub struct Prepared {
    pub java: JavaHome,
    pub layout: Layout,
    /// The jars of Paper, its server first.
    pub paper: Vec<std::path::PathBuf>,
}

/// `None` if there is no Java plugin.
pub async fn prepare(server_folder: &Path) -> anyhow::Result<Option<Prepared>> {
    let layout = Layout::new(server_folder)?;
    let plugins = scan::jars(&layout.plugins)?;
    if plugins == 0 {
        return Ok(None);
    }
    info!("Found {plugins} Java plugin files");
    if jvm::BRIDGE.is_none() {
        bail!("This build has no Java plugin support.");
    }
    eula::check(&layout.root)?;
    let java = tokio::task::spawn_blocking(java_home::find)
        .await
        .context("The search for Java failed")??;
    info!("Using Java {} in {}", java.version, java.home.display());
    let paper = paper::install(&layout.cache, &java).await?;
    Ok(Some(Prepared {
        java,
        layout,
        paper,
    }))
}
