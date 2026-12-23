//! `/phynix benchmark`: how many players the machine keeps at full speed.

use std::sync::Arc;

use tracing::info;

use super::access::{Need, may};
use super::page::{Page, close, fail, tell};
use super::{CONFIRM, action, ask, part};
use crate::benchmark::{self, Start, Status};
use crate::command::CommandSender;
use crate::command::argument_builder::{ArgumentBuilder, LiteralArgumentBuilder, literal};
use crate::command::context::command_context::CommandContext;
use crate::command::context::command_source::{CommandSource, Origin};
use pumpkin_util::text::TextComponent;

pub const PART: &str = "benchmark";

pub fn build() -> LiteralArgumentBuilder {
    part(PART, show)
        .then(
            action(PART, "start")
                .executes(|context: &CommandContext| Ok(question(&context.source)))
                .then(
                    literal(CONFIRM)
                        .executes(|context: &CommandContext| Ok(start(&context.source))),
                ),
        )
        .then(action(PART, "stop").executes(|context: &CommandContext| {
            let source = &context.source;
            if benchmark::stop() {
                tell(source, text("The benchmark stops."), PART);
                return Ok(1);
            }
            fail(source, "No benchmark is running.", PART);
            Ok(0)
        }))
}

fn show(context: &CommandContext) -> i32 {
    let mut page = Page::new("Benchmark");
    match benchmark::status() {
        Status::Running(progress) => {
            page = page
                .line(progress)
                .button("Refresh", "Shows how far it is", PART)
                .button("Stop", "Stops the benchmark", "benchmark stop");
        }
        Status::Idle(result) => {
            if result.is_empty() {
                page = page.text(
                    "Finds out how many players your server takes. Simulated players join a second server with a world of its own.",
                );
            }
            for sentence in result {
                page = page.line(sentence);
            }
            page = page.button("Start", "Starts a benchmark", "benchmark start");
        }
    }
    page.back("").show(&context.source);
    1
}

fn question(source: &CommandSource) -> i32 {
    if matches!(benchmark::status(), Status::Running(_)) {
        fail(source, "A benchmark is already running.", PART);
        return 0;
    }
    let question = benchmark::ask(source.server()).get_text();
    ask(source, question, "benchmark start", PART);
    1
}

fn start(source: &CommandSource) -> i32 {
    match benchmark::start(source.server(), reporter(source)) {
        Start::Started => {
            close(source);
            source.send_message(text("The benchmark starts. Its messages come here."));
            1
        }
        // It was asked too long ago, or never.
        Start::NotAsked | Start::AlreadyRunning => question(source),
    }
}

/// Passes messages on to the log, and to the player who started it as long as they may see them.
pub(super) fn reporter(source: &CommandSource) -> impl Fn(TextComponent) + Send + Sync + 'static {
    let server = Arc::downgrade(source.server());
    let player = match &source.output {
        CommandSender::Player(player) => Some(player.gameprofile.id),
        _ => None,
    };
    move |line| {
        info!("{}", line.clone().to_pretty_console());
        let Some(server) = server.upgrade() else {
            return;
        };
        // They may have left and come back since.
        let Some(player) = player.and_then(|id| server.get_player_by_uuid(id)) else {
            return;
        };
        let source = CommandSender::Player(player)
            .into_source(&server)
            .with_origin(Origin::Typed);
        if may(&source, PART, Need::Look) {
            source.send_message(line);
        }
    }
}

fn text(text: &'static str) -> TextComponent {
    TextComponent::text(text)
}
