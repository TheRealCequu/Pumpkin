use std::{
    collections::HashMap,
    net::{IpAddr, Ipv6Addr},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

/// Refuses connections above a number in total and per address. Everybody behind one tunnel or
/// router has the same address, so that number must leave room for some players at once.
pub(super) struct ConnectionLimit {
    total: usize,
    per_address: usize,
    open: Mutex<HashMap<IpAddr, usize>>,
}

/// One counted connection, until it is dropped.
pub(super) struct Slot {
    limit: Arc<ConnectionLimit>,
    address: IpAddr,
}

impl ConnectionLimit {
    /// For clients between their offer and the end of the login.
    pub(super) fn sessions() -> Arc<Self> {
        Self::new(128, 16)
    }

    /// Like [`Self::sessions`], for the clients of the LAN discovery.
    pub(super) fn lan_sessions() -> Arc<Self> {
        Self::new(32, 8)
    }

    pub(super) fn new(total: usize, per_address: usize) -> Arc<Self> {
        Arc::new(Self {
            total,
            per_address,
            open: Mutex::default(),
        })
    }

    pub(super) fn acquire(self: &Arc<Self>, address: IpAddr) -> Option<Slot> {
        let address = counted_as(address);
        let mut open = self.open();
        if open.values().sum::<usize>() >= self.total {
            return None;
        }
        let count = open.entry(address).or_default();
        if *count >= self.per_address {
            return None;
        }
        *count += 1;
        drop(open);
        Some(Slot {
            limit: self.clone(),
            address,
        })
    }

    fn open(&self) -> MutexGuard<'_, HashMap<IpAddr, usize>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut open = self.limit.open();
        if let Some(count) = open.get_mut(&self.address) {
            *count -= 1;
            if *count == 0 {
                open.remove(&self.address);
            }
        }
    }
}

/// One customer gets a whole /64 network of IPv6 addresses, so it counts as one address.
fn counted_as(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(ip) => Ipv6Addr::from_bits(ip.to_bits() & !u128::from(u64::MAX)).into(),
        ip @ IpAddr::V4(_) => ip,
    }
}
