//! Plugins that have a command tree and permissions of their own, like those of Bukkit.

use crate::{entity::player::Player, plugin::PluginMetadata};

/// What runs these plugins. The server has at most one.
pub trait PluginRuntime: Send + Sync {
    /// Runs `work` where permission checks don't wait for the plugins one by one. The caller goes
    /// on at once.
    fn run(&self, work: Box<dyn FnOnce() + Send>);

    /// The commands of the plugins for this player. Called in [`Self::run`]. `None` if it could
    /// not be built.
    fn command_tree(&self, player: &Player) -> Option<PluginTree>;

    /// The plugins that are enabled.
    fn plugins(&self) -> Vec<PluginMetadata>;
}

/// The part of the client's command tree that comes from the plugins.
#[derive(Default)]
pub struct PluginTree {
    /// Without the root. An index counts from 1, and 0 is the root.
    pub nodes: Vec<PluginNode>,
    /// The names of the commands, with their nodes.
    pub roots: Vec<(String, usize)>,
    /// Commands of the server that the plugins hide from this player.
    pub hidden: Vec<String>,
}

pub struct PluginNode {
    pub name: String,
    /// The type of an argument as the protocol of the newest version writes it. `None` for a
    /// literal.
    pub parser: Option<Vec<u8>>,
    /// Whether the client asks the server for suggestions.
    pub has_suggestions: bool,
    pub is_executable: bool,
    pub restricted: bool,
    pub redirect: Option<usize>,
    pub children: Vec<usize>,
}
