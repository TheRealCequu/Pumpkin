//! `/phynix benchmark`, reserved for the benchmark.

use super::page::Page;
use super::part;
use crate::command::argument_builder::LiteralArgumentBuilder;
use crate::command::context::command_context::CommandContext;

pub const PART: &str = "benchmark";

pub fn build() -> LiteralArgumentBuilder {
    part(PART, |context: &CommandContext| {
        Page::new("Benchmark")
            .text("This version has no benchmark yet.")
            .back("")
            .show(&context.source);
        Ok(1)
    })
}
