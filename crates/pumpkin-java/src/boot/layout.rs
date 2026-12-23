//! Where the files of the Java plugins are.

use std::path::{Path, PathBuf};

use anyhow::Context;

pub struct Layout {
    /// The folder of the server. The settings of Bukkit, Spigot and Paper are in it, as on
    /// Paper.
    pub root: PathBuf,
    pub plugins: PathBuf,
    /// Everything that can be downloaded or created again.
    pub cache: PathBuf,
}

impl Layout {
    pub fn new(root: &Path) -> anyhow::Result<Self> {
        let root = std::path::absolute(root)
            .with_context(|| format!("There is no folder {}", root.display()))?;
        Ok(Self {
            plugins: root.join("plugins"),
            cache: root.join("cache").join("java"),
            root,
        })
    }
}
