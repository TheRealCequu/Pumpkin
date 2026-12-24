use std::{net::IpAddr, path::Path};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use super::{
    LoadJSONConfiguration, SaveJSONConfiguration, banlist_serializer::BannedIpEntry,
    keep_last_of_each,
};

#[derive(Deserialize, Serialize, Default)]
#[serde(transparent)]
pub struct BannedIpList {
    pub banned_ips: Vec<BannedIpEntry>,
}

impl BannedIpList {
    #[must_use]
    pub fn get_entry(&mut self, ip: &IpAddr) -> Option<&BannedIpEntry> {
        self.remove_invalid_entries();
        let ip = ip.to_canonical();
        self.banned_ips.iter().find(|entry| entry.ip == ip)
    }

    fn remove_invalid_entries(&mut self) {
        let original_len = self.banned_ips.len();

        self.banned_ips.retain(|entry| {
            entry
                .expires
                .is_none_or(|expires| expires >= OffsetDateTime::now_utc())
        });

        if original_len != self.banned_ips.len() {
            self.save();
        }
    }
}

impl LoadJSONConfiguration for BannedIpList {
    fn get_path() -> &'static Path {
        Path::new("banned-ips.json")
    }
    fn validate(&mut self) {
        keep_last_of_each(&mut self.banned_ips, |entry| entry.ip);
    }
}

impl SaveJSONConfiguration for BannedIpList {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn a_ban_counts_however_the_address_is_written() -> Result<(), Box<dyn std::error::Error>> {
        for written in ["203.0.113.7", "::ffff:203.0.113.7"] {
            let mut list: BannedIpList = serde_json::from_value(serde_json::json!([{
                "ip": written,
                "created": "2026-01-01 00:00:00+00:00",
                "source": "Console",
                "expires": "forever",
                "reason": "",
            }]))?;
            let ip = Ipv4Addr::new(203, 0, 113, 7);
            assert!(list.get_entry(&ip.into()).is_some());
            assert!(list.get_entry(&ip.to_ipv6_mapped().into()).is_some());
        }
        Ok(())
    }
}
