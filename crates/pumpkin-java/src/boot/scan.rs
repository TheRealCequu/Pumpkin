//! Finds the Java plugins.

use std::{env::consts::DLL_EXTENSION, fs, io, path::Path};

use anyhow::{Context, ensure};

/// How many Java plugins are in the folder. Paper reads them itself.
///
/// Plugins of the server's own kinds take turns, and one that waits for a Java plugin could wait
/// for ever, so both together are an error.
pub fn count_jars(plugins: &Path) -> anyhow::Result<usize> {
    let entries = match fs::read_dir(plugins) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        entries => entries.with_context(|| format!("Could not read {}", plugins.display()))?,
    };
    let mut jars = 0;
    let mut others = Vec::new();
    for entry in entries {
        let path = entry?.path();
        let Some(extension) = path.extension().filter(|_| path.is_file()) else {
            continue;
        };
        if extension == "jar" {
            jars += 1;
        } else if extension.eq_ignore_ascii_case("wasm") || extension == DLL_EXTENSION {
            others.extend(path.file_name().map(|name| name.display().to_string()));
        }
    }
    ensure!(
        jars == 0 || others.is_empty(),
        "Java plugins do not run together with other plugins yet. Remove the .jar files or {}",
        others.join(", ")
    );
    Ok(jars)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_java_plugins_alone_are_fine() -> anyhow::Result<()> {
        let folder = tempfile::tempdir()?;
        let plugins = folder.path().join("plugins");
        assert_eq!(count_jars(&plugins)?, 0);
        fs::create_dir_all(plugins.join("folder.jar"))?;
        fs::write(plugins.join("mine.wasm"), "")?;
        assert_eq!(count_jars(&plugins)?, 0);
        fs::write(plugins.join("a.jar"), "")?;
        assert!(count_jars(&plugins).is_err_and(|error| error.to_string().contains("mine.wasm")));
        fs::remove_file(plugins.join("mine.wasm"))?;
        assert_eq!(count_jars(&plugins)?, 1);
        Ok(())
    }
}
