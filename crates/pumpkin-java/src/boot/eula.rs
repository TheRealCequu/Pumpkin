//! Paper contains Minecraft's server, which nobody may use without accepting its license.

use std::{fs, path::Path};

use anyhow::bail;

/// Says the same as `eula.txt`, among the arguments for Java.
const ARGUMENT: &str = "-Dcom.mojang.eula.agree=true";

/// Only the owner of the server can accept it. Nothing here ever writes the file.
pub fn check(server_folder: &Path, arguments: &[String]) -> anyhow::Result<()> {
    let file = server_folder.join("eula.txt");
    if arguments.iter().any(|argument| argument == ARGUMENT)
        || fs::read_to_string(&file).is_ok_and(|text| is_accepted(&text))
    {
        return Ok(());
    }
    bail!(
        "Java plugins need parts of Minecraft's own server. Read https://aka.ms/MinecraftEULA and, if you \
         agree, write eula=true into {}",
        file.display()
    )
}

fn is_accepted(text: &str) -> bool {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .any(|(key, value)| key.trim() == "eula" && value.trim().eq_ignore_ascii_case("true"))
}

#[cfg(test)]
mod tests {
    use super::is_accepted;

    #[test]
    fn only_a_clear_yes_counts() {
        assert!(is_accepted("#By changing the setting\neula=true\n"));
        assert!(is_accepted("eula = TRUE"));
        for no in ["", "eula=false", "#eula=true", "eula=trueish"] {
            assert!(!is_accepted(no), "{no}");
        }
    }
}
