//! Finds a Java that can run Paper.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, anyhow, bail};
use tracing::debug;

/// Paper 26.4.1 is compiled for it.
const OLDEST: u32 = 25;

pub struct JavaHome {
    pub home: PathBuf,
    pub version: u32,
}

impl JavaHome {
    pub fn executable(&self) -> PathBuf {
        executable(&self.home)
    }

    pub fn library(&self) -> anyhow::Result<PathBuf> {
        let name = if cfg!(windows) {
            "jvm.dll"
        } else if cfg!(target_os = "macos") {
            "libjvm.dylib"
        } else {
            "libjvm.so"
        };
        [["lib", "server"], ["bin", "server"]]
            .iter()
            .map(|[folder, kind]| self.home.join(folder).join(kind).join(name))
            .find(|path| path.is_file())
            .ok_or_else(|| anyhow!("There is no {name} in {}", self.home.display()))
    }
}

fn executable(home: &Path) -> PathBuf {
    home.join("bin")
        .join(if cfg!(windows) { "java.exe" } else { "java" })
}

/// `JAVA_HOME` first, then the `java` of the command line, then the usual folder.
pub fn find() -> anyhow::Result<JavaHome> {
    let home = env::var_os("JAVA_HOME").map(|home| executable(Path::new(&home)));
    let installed = fs::read_dir("/usr/lib/jvm")
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| executable(&entry.path()));
    let mut too_old = None;
    for java in home
        .into_iter()
        .chain([PathBuf::from("java")])
        .chain(installed)
    {
        match ask(&java) {
            Ok(found) if found.version >= OLDEST => return Ok(found),
            Ok(found) => too_old = Some(found),
            Err(error) => debug!("{} is no Java: {error:#}", java.display()),
        }
    }
    match too_old {
        Some(old) => bail!(
            "They need Java {OLDEST} or newer, only Java {} was found in {}",
            old.version,
            old.home.display()
        ),
        None => bail!("They need Java {OLDEST} or newer, and no Java was found"),
    }
}

fn ask(java: &Path) -> anyhow::Result<JavaHome> {
    let output = Command::new(java)
        .args(["-XshowSettings:properties", "-version"])
        .output()
        .context("It could not be started")?;
    parse(&String::from_utf8_lossy(&output.stderr)).context("It did not tell its version")
}

fn parse(settings: &str) -> Option<JavaHome> {
    let property = |name| {
        settings
            .lines()
            .filter_map(|line| line.split_once('='))
            .find(|(key, _)| key.trim() == name)
            .map(|(_, value)| value.trim())
    };
    Some(JavaHome {
        home: property("java.home")?.into(),
        version: property("java.specification.version")?.parse().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_name_version_and_folder() {
        let java = parse(
            "Picked up JAVA_TOOL_OPTIONS: -Dfile.encoding=UTF-8\nProperty settings:\n    \
             java.home = /usr/lib/jvm/java-25\n    java.specification.version = 25\n",
        );
        assert!(java.is_some_and(
            |java| java.version == 25 && java.home == Path::new("/usr/lib/jvm/java-25")
        ));
        assert!(
            parse("java.home = /old\njava.specification.version = 1.8").is_none(),
            "Java 8 counts differently and is too old anyway"
        );
    }
}
