//! Lets players with a slightly older client join: turns the packets of the current version into
//! those of 26.3 and 26.4 and back. It needs neither a lock nor the server, only the packet.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::panic))]

mod clientbound;
mod commands;
mod ids;
mod layout;
mod serverbound;
#[cfg(test)]
mod tests;
mod walk;

use bytes::Bytes;
use pumpkin_util::version::JavaMinecraftVersion;

use clientbound::Shown;
use walk::Walk;

/// The versions besides the current one that a player can have.
const VERSIONS: [JavaMinecraftVersion; 2] =
    [JavaMinecraftVersion::V_26_3, JavaMinecraftVersion::V_26_4];

/// The part of the protocol that a packet belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Login,
    Configuration,
    Play,
}

/// What becomes of a packet.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    Same,
    /// The other version has nothing for it.
    Drop,
    /// The new packet.
    To(Bytes),
}

/// A packet that is not laid out as its version says.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("the packet is not laid out as its version says")]
pub struct Malformed;

/// Changes the packets for one client.
pub struct ToClient {
    version: JavaMinecraftVersion,
    shown: Shown,
}

impl ToClient {
    /// `None` for a version that needs no change or that this crate doesn't know.
    #[must_use]
    pub fn new(version: JavaMinecraftVersion) -> Option<Self> {
        VERSIONS.contains(&version).then(|| Self {
            version,
            shown: Shown::default(),
        })
    }

    /// `packet` starts with its id. All packets for the client have to come through here, in the
    /// order in which it gets them.
    pub fn change(&mut self, phase: Phase, packet: &[u8]) -> Result<Change, Malformed> {
        if self.version >= JavaMinecraftVersion::V_26_4 {
            return Ok(Change::Same);
        }
        let (id, body) = split(packet)?;
        match phase {
            Phase::Login => clientbound::login(id, body),
            Phase::Configuration => clientbound::configuration(id, body),
            Phase::Play => self.shown.play(id, body),
        }
        .ok_or(Malformed)
    }

    /// The packet that has to follow the one that was just changed, if there is one.
    pub const fn following(&mut self) -> Option<Bytes> {
        self.shown.next.take()
    }
}

/// Changes a packet that a player with `version` sent. The others before play are all the same.
/// Neither `body` nor the new packet has the id, which stays.
pub fn from_client(
    version: JavaMinecraftVersion,
    id: i32,
    body: &[u8],
) -> Result<Change, Malformed> {
    serverbound::play(version, id, body).ok_or(Malformed)
}

fn split(packet: &[u8]) -> Result<(i32, &[u8]), Malformed> {
    let mut walk = Walk::new(packet, true);
    let id = walk.var().ok_or(Malformed)?;
    Ok((id, walk.input))
}
