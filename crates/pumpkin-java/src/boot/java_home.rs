//! Finds a Java that can run Paper.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, anyhow, ensure};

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
            .ok_or_else(|| anyhow!("there is no {name} in {}", self.home.display()))
    }
}

fn executable(home: &Path) -> PathBuf {
    home.join("bin")
        .join(if cfg!(windows) { "java.exe" } else { "java" })
}

/// Folders in which systems and containers keep their Javas, or a single one.
const USUAL: &[&str] = &[
    "/opt/java",
    "/usr/lib/jvm",
    "/usr/java",
    "/Library/Java/JavaVirtualMachines",
    "C:\\Program Files\\Eclipse Adoptium",
    "C:\\Program Files\\Java",
    "C:\\Program Files\\Microsoft",
];

/// Only `chosen` if there is one. Otherwise the first that fits of `PHYNIX_JAVA_HOME`,
/// `JAVA_HOME`, the `java` of the command line and the usual folders.
pub fn find(chosen: Option<&str>) -> anyhow::Result<JavaHome> {
    let mut rejected = Vec::new();
    let mut check = |source: &str, java: PathBuf| match ask(&java) {
        Ok(found) => Some(found),
        Err(error) => {
            rejected.push(format!("{source} ({}): {error:#}", java.display()));
            None
        }
    };
    let found = if let Some(chosen) = chosen {
        check("plugins.java.java_home", executable(Path::new(chosen)))
    } else {
        ["PHYNIX_JAVA_HOME", "JAVA_HOME"]
            .into_iter()
            .filter_map(|name| Some((name, env::var_os(name)?)))
            .find_map(|(name, home)| check(name, executable(Path::new(&home))))
            .or_else(|| check("the command line", PathBuf::from("java")))
            .or_else(|| installed().find_map(|java| check("installed", java)))
    };
    found.ok_or_else(|| {
        anyhow!(
            "Java plugins need Java {OLDEST} or newer. None of these fits:\n{}",
            rejected.join("\n")
        )
    })
}

fn installed() -> impl Iterator<Item = PathBuf> {
    USUAL
        .iter()
        .filter_map(|folder| fs::read_dir(folder).ok())
        .flatten()
        .flatten()
        .flat_map(|entry| [entry.path(), entry.path().join("Contents").join("Home")])
        .map(|home| executable(&home))
        .filter(|java| java.is_file())
}

fn ask(java: &Path) -> anyhow::Result<JavaHome> {
    let output = Command::new(java)
        .args(["-XshowSettings:properties", "-version"])
        .output()
        .context("it could not be started")?;
    let java =
        parse(&String::from_utf8_lossy(&output.stderr)).context("it did not tell its version")?;
    ensure!(java.version >= OLDEST, "it is Java {}", java.version);
    java.library()?;
    Ok(java)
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
