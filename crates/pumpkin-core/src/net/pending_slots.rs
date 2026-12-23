use std::{
    collections::HashMap,
    net::{IpAddr, Ipv6Addr},
    sync::{Arc, Mutex},
};

use crate::containment::IgnorePoison;

/// How many connections can be on their way into the server at once. Whoever joined doesn't count.
const MAX_PENDING: usize = 1024;
const MAX_PENDING_PER_ADDRESS: usize = 32;

/// Counts the connections that have not joined yet, since each of them costs a socket and memory
/// before anybody is asked who they are.
#[derive(Default)]
pub struct PendingSlots {
    by_address: Mutex<HashMap<IpAddr, usize>>,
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
        let address = Self::household(address);
        let mut by_address = self.by_address.lock().ignore_poison().ok()?;
        let of_address = by_address.get(&address).copied().unwrap_or(0);
        // A tunnel on this machine is a proxy, too.
        let shared = behind_proxy || address.is_loopback();
        if by_address.values().sum::<usize>() >= MAX_PENDING
            || (!shared && of_address >= MAX_PENDING_PER_ADDRESS)
        {
            return None;
        }
        by_address.insert(address, of_address + 1);
        drop(by_address);
        Some(PendingSlot {
            slots: self.clone(),
            address,
        })
    }

    /// Who has one IPv6 address has the whole /64 around it.
    const fn household(address: IpAddr) -> IpAddr {
        match address.to_canonical() {
            IpAddr::V6(v6) if !v6.is_loopback() => {
                IpAddr::V6(Ipv6Addr::from_bits(v6.to_bits() & (u128::MAX << 64)))
            }
            other => other,
        }
    }
}

impl Drop for PendingSlot {
    fn drop(&mut self) {
        let Ok(mut by_address) = self.slots.by_address.lock().ignore_poison() else {
            return;
        };
        if let Some(count) = by_address.get_mut(&self.address) {
            *count -= 1;
            if *count == 0 {
                by_address.remove(&self.address);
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

        let rest = MAX_PENDING - held.len();
        held.extend((0..rest).filter_map(|_| take("192.0.2.1", true)));
        assert_eq!(held.len(), MAX_PENDING);
        assert!(take("192.0.2.2", false).is_none());

        held.clear();
        assert!(slots.by_address.lock().expect("no panic").is_empty());
    }
}
