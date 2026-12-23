//! Finds the Java plugins.

use std::{fs, io, path::Path};

use anyhow::Context;

/// How many jars are in the folder. Paper reads them itself.
pub fn jars(plugins: &Path) -> anyhow::Result<usize> {
    let entries = match fs::read_dir(plugins) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        entries => entries.with_context(|| format!("Could not read {}", plugins.display()))?,
    };
    Ok(entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file() && path.extension().is_some_and(|extension| extension == "jar")
        })
        .count())
}
