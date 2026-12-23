//! The log of Paper and its plugins.

use pumpkin_core::containment;
use pumpkin_util::text::TextComponent;
use tracing::{debug, error, info, trace, warn};

use crate::{
    host::ffi::CallResult,
    proto::patchbukkit::log::{LogLevel, SendLogRequest},
};

/// Loggers without their name in front, as in Java's log4j2.xml. A dot at the end stands for the
/// whole package.
const WITHOUT_NAME: [&str; 7] = [
    "",
    "net.minecraft.",
    "Minecraft",
    "com.mojang.",
    "com.sk89q.",
    "ru.tehkode.",
    "Minecraft.AWE",
];

pub fn send_log(request: SendLogRequest) -> CallResult<()> {
    let level = request.level();
    let text = entry(&request.logger_name, &request.message);
    // What plugins write is not the fault of the client whose packet they handle.
    containment::uncontained(|| match level {
        LogLevel::Severe => error!("{text}"),
        LogLevel::Warning => warn!("{text}"),
        LogLevel::Info => info!("{text}"),
        LogLevel::Config | LogLevel::Fine => debug!("{text}"),
        LogLevel::Finer | LogLevel::Finest => trace!("{text}"),
        LogLevel::Off => {}
    });
    Ok(())
}

/// Puts a message with its stack trace into one entry. Every line but the first starts with a tab,
/// so none of them looks like an entry of its own.
fn entry(logger: &str, message: &str) -> String {
    let without_name = WITHOUT_NAME
        .iter()
        .any(|name| logger == *name || name.ends_with('.') && logger.starts_with(name));
    let mut text = if without_name {
        String::new()
    } else {
        format!("[{logger}] ")
    };
    for (index, line) in message.lines().enumerate() {
        if index > 0 {
            text.push_str("\n\t");
        }
        if line.contains('§') {
            text.push_str(&TextComponent::from_legacy_string(line).to_pretty_console());
        } else {
            text.push_str(line);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::entry;

    #[test]
    fn a_stack_is_part_of_its_entry() {
        assert_eq!(
            entry(
                "LuckPerms",
                "broken\njava.lang.Error: a\n\tat A.b(A.java:1)"
            ),
            "[LuckPerms] broken\n\tjava.lang.Error: a\n\t\tat A.b(A.java:1)"
        );
        assert_eq!(entry("net.minecraft.server.Main", "started"), "started");
        assert_eq!(
            entry("Minecraft.Other", "started"),
            "[Minecraft.Other] started"
        );
    }
}
