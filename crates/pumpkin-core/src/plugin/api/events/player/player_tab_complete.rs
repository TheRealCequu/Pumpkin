use pumpkin_macros::{Event, cancellable};
use pumpkin_util::text::TextComponent;
use std::sync::Arc;

use super::PlayerEvent;
use crate::entity::player::Player;

/// Occurs when a player asks how a command could go on, before the server looks for an answer.
/// The player gets no answer if it is cancelled.
#[cancellable]
#[derive(Event, Clone)]
pub struct PlayerTabCompleteEvent {
    pub player: Arc<Player>,
    /// What the player typed so far, with the slash.
    pub buffer: String,
    /// Replacements for the last word, with their tooltips.
    pub completions: Vec<(String, Option<TextComponent>)>,
    /// Whether `completions` are the answer, so that the server does not look for one.
    pub handled: bool,
}

impl PlayerTabCompleteEvent {
    #[must_use]
    pub const fn new(player: Arc<Player>, buffer: String) -> Self {
        Self {
            player,
            buffer,
            completions: Vec::new(),
            handled: false,
            cancelled: false,
        }
    }
}

impl PlayerEvent for PlayerTabCompleteEvent {
    fn get_player(&self) -> &Arc<Player> {
        &self.player
    }
}
