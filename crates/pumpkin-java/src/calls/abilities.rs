//! Flying and the other abilities of a player.

use crate::proto::patchbukkit::{abilities, common};

not_connected! {
    get_abilities(common::Uuid) -> abilities::Abilities;
    set_abilities(abilities::SetAbilitiesRequest) -> abilities::SetAbilitiesResponse;
}
