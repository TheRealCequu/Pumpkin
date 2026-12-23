use std::borrow::Cow;

use pumpkin_data::packet::CURRENT_MC_VERSION;
use pumpkin_util::PermissionLvl;
use pumpkin_util::permission::{Permission, PermissionDefault, PermissionRegistry};
use pumpkin_util::text::{TextComponent, click::ClickEvent, flame::SPARK, hover::HoverEvent};

use crate::command::argument_builder::{ArgumentBuilder, command};
use crate::command::context::command_context::CommandContext;
use crate::command::node::dispatcher::CommandDispatcher;
use crate::command::node::{CommandExecutor, CommandExecutorResult};

pub const NAME: &str = "phynix";
const DESCRIPTION: &str = "Displays the version of the server.";
pub const PERMISSION: &str = "pumpkin:command.phynix";
pub const ALIASES: &[&str] = &["version", "ver", "about", "pumpkin"];

const VERSION: &str = env!("CARGO_PKG_VERSION");
const GIT_HASH: &str = env!("GIT_HASH");
const GIT_HASH_FULL: &str = env!("GIT_HASH_FULL");

struct Executor;

impl CommandExecutor for Executor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        let version = format!("{VERSION} ({GIT_HASH}, {profile})");
        let copied = format!("Phynix {VERSION} ({GIT_HASH_FULL}, {profile})");
        let message = TextComponent::text("Phynix ")
            .add_child(
                value(version)
                    .hover_event(HoverEvent::show_text(TextComponent::text(format!(
                        "Commit {GIT_HASH_FULL}\nClick to copy"
                    ))))
                    .click_event(ClickEvent::CopyToClipboard {
                        value: copied.into(),
                    }),
            )
            .add_child(TextComponent::text("\nMinecraft "))
            .add_child(value(CURRENT_MC_VERSION.to_string()))
            .add_child(TextComponent::text(", protocol "))
            .add_child(value(CURRENT_MC_VERSION.protocol_version().to_string()))
            .add_child(TextComponent::text(
                "\nBased on Pumpkin (GPL-3.0), regions after Folia\n",
            ))
            .add_child(link("[GitHub]", "https://github.com/TheRealCequu/PhynixMC"))
            .add_child(TextComponent::text("  "))
            .add_child(link("[Pumpkin]", "https://github.com/Pumpkin-MC/Pumpkin"));
        context.source.send_message(message);
        Ok(1)
    }
}

fn value(text: String) -> TextComponent {
    TextComponent::text(text).color_rgb(SPARK)
}

fn link(text: &'static str, url: &'static str) -> TextComponent {
    TextComponent::text(text)
        .underlined()
        .click_event(ClickEvent::OpenUrl {
            url: Cow::Borrowed(url),
        })
        .hover_event(HoverEvent::show_text(TextComponent::text(url)))
}

pub fn register(dispatcher: &mut CommandDispatcher, registry: &PermissionRegistry) {
    registry.register_permission_or_panic(Permission::new(
        PERMISSION,
        DESCRIPTION,
        PermissionDefault::Op(PermissionLvl::One),
    ));

    dispatcher.register_with_aliases(
        command(NAME, DESCRIPTION)
            .requires(PERMISSION)
            .executes(Executor),
        ALIASES,
    );
}
