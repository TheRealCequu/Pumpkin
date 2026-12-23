use std::{
    collections::HashMap,
    net::{IpAddr, Ipv6Addr},
    sync::{Arc, Mutex},
};

use crate::containment::IgnorePoison;

/// How many connections can be on their way into the server at once. Whoever joined doesn't count.
const MAX_PENDING: usize = 1024;
const MAX_PENDING_PER_ADDRESS: usize = 32;
/// A provider can give one customer a whole IPv6 /48.
const MAX_PENDING_PER_IPV6_SITE: usize = 128;

/// Counts the connections that have not joined yet, since each of them costs a socket and memory
/// before anybody is asked who they are.
#[derive(Default)]
pub struct PendingSlots {
    pending: Mutex<Pending>,
}

#[derive(Default)]
struct Pending {
    total: usize,
    /// By the bits that count and the address with only those.
    by_network: HashMap<(u32, IpAddr), usize>,
}

/// The place of one connection, free again when this is dropped.
pub struct PendingSlot {
    slots: Arc<PendingSlots>,
    address: IpAddr,
}

impl PendingSlots {
    /// Takes a place for a connection from `address`, or `None` if there are too many. Behind a
    /// proxy all players have the same address, so then only the total counts.
    pub fn take(self: &Arc<Self>, address: IpAddr, behind_proxy: bool) -> Option<PendingSlot> {
        let address = address.to_canonical();
        let networks = networks(address);
        let shared = behind_proxy || is_local(address);
        let mut pending = self.pending.lock().ignore_poison().ok()?;
        let is_full = |(network, limit): &((u32, IpAddr), usize)| {
            pending
                .by_network
                .get(network)
                .is_some_and(|held| held >= limit)
        };
        if pending.total >= MAX_PENDING || (!shared && networks.iter().any(is_full)) {
            return None;
        }
        pending.total += 1;
        for (network, _) in networks {
            *pending.by_network.entry(network).or_default() += 1;
        }
        drop(pending);
        Some(PendingSlot {
            slots: self.clone(),
            address,
        })
    }
}

/// Whether a proxy, a tunnel or a container gateway may connect from `address` for many players.
const fn is_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local(),
    }
}

/// The networks that `address` belongs to, with how many connections each may hold. Who has one
/// IPv6 address has at least the whole /64 around it.
fn networks(address: IpAddr) -> [((u32, IpAddr), usize); 2] {
    let network = |bits: u32| match address {
        IpAddr::V6(v6) => IpAddr::V6(Ipv6Addr::from_bits(
            v6.to_bits() & (u128::MAX << (128 - bits)),
        )),
        v4 @ IpAddr::V4(_) => v4,
    };
    [
        ((64, network(64)), MAX_PENDING_PER_ADDRESS),
        ((48, network(48)), MAX_PENDING_PER_IPV6_SITE),
    ]
}

impl Drop for PendingSlot {
    fn drop(&mut self) {
        let Ok(mut pending) = self.slots.pending.lock().ignore_poison() else {
            return;
        };
        pending.total -= 1;
        for (network, _) in networks(self.address) {
            if let Some(held) = pending.by_network.get_mut(&network) {
                *held -= 1;
                if *held == 0 {
                    pending.by_network.remove(&network);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_address_cannot_take_every_slot() {
        let slots = Arc::new(PendingSlots::default());
        let take = |address: &str, behind_proxy| {
            slots.take(address.parse().expect("an address"), behind_proxy)
        };
        let mut held: Vec<_> = (0..MAX_PENDING_PER_ADDRESS)
            .map(|n| take(&format!("2001:db8::{n:x}"), false).expect("a slot"))
            .collect();
        assert!(take("2001:db8::ffff", false).is_none());
        held.pop();
        held.extend(take("2001:db8::ffff", false));
        assert_eq!(held.len(), MAX_PENDING_PER_ADDRESS);

        // The other /64 networks of the same customer.
        held.extend((1..1000).filter_map(|n| take(&format!("2001:db8:0:{n:x}::1"), false)));
        assert_eq!(held.len(), MAX_PENDING_PER_IPV6_SITE);

        let rest = MAX_PENDING - held.len();
        held.extend((0..rest).filter_map(|_| take("192.0.2.1", true)));
        assert_eq!(held.len(), MAX_PENDING);
        assert!(take("192.0.2.2", false).is_none());

        held.clear();
        let pending = slots.pending.lock().expect("no panic");
        assert!(pending.total == 0 && pending.by_network.is_empty());
    }
}
