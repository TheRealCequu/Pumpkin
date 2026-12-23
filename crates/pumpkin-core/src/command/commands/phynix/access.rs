//! Who may use `/phynix`: the console and operators, nobody else.
//!
//! [`may`] decides it alone, for the command, its completion and every click in its menu. It asks
//! `ops.json` each time, so it also counts for somebody whose menu is still open.

use pumpkin_util::PermissionLvl;

use super::PERMISSION;
use crate::command::CommandSender;
use crate::command::context::command_source::{CommandSource, Origin};

/// What somebody wants to do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Need {
    /// Any operator may look.
    Look,
    /// Only the highest operator level may change something, `/op` gives it by default.
    Change,
}

impl Need {
    const fn level(self) -> PermissionLvl {
        match self {
            Self::Look => PermissionLvl::One,
            Self::Change => PermissionLvl::Four,
        }
    }
}

/// Whether the source may use a part of `/phynix`, or the command itself if `part` is empty.
///
/// Permissions can only take something away here. Neither a permission that a plugin gives nor
/// `commands.default_op_level` makes somebody an operator.
pub fn may(source: &CommandSource, part: &str, need: Need) -> bool {
    if !matches!(source.origin, Origin::Typed | Origin::Menu) {
        return false;
    }
    let player = match &source.output {
        CommandSender::Console => return true,
        CommandSender::Player(player) => player,
        CommandSender::CommandBlock(..) | CommandSender::Plugin(..) | CommandSender::Dummy => {
            return false;
        }
    };
    let Some(server) = &source.server else {
        return false;
    };
    let is_operator = server
        .data
        .operator_config
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_entry(&player.gameprofile.id)
        .is_some_and(|operator| operator.level >= need.level());
    is_operator
        && player.has_permission(server, PERMISSION)
        && (part.is_empty() || player.has_permission(server, &node(part)))
}

/// The permission that takes a part away when it is denied.
pub fn node(part: &str) -> String {
    format!("{PERMISSION}.{part}")
}
