use std::path::Path;

use pumpkin_config::op;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{LoadJSONConfiguration, SaveJSONConfiguration, keep_last_of_each};

#[derive(Deserialize, Serialize, Default)]
#[serde(transparent)]
pub struct OperatorConfig {
    pub ops: Vec<op::Op>,
}

impl OperatorConfig {
    #[must_use]
    pub fn get_entry(&self, uuid: &Uuid) -> Option<&op::Op> {
        self.ops.iter().find(|entry| entry.uuid.eq(uuid))
    }
}

impl LoadJSONConfiguration for OperatorConfig {
    fn get_path() -> &'static Path {
        Path::new("ops.json")
    }
    fn validate(&mut self) {
        use std::collections::HashSet;

        let mut seen_uuids = HashSet::new();
        let mut seen_names = HashSet::new();

        for op in &self.ops {
            if op.uuid.is_nil() {
                tracing::warn!("Operator entry has nil UUID: {}", op.name);
            } else if !seen_uuids.insert(op.uuid) {
                tracing::warn!("Duplicate operator UUID: {}", op.uuid);
            }

            if op.name.trim().is_empty() {
                tracing::warn!("Operator entry has empty name: {}", op.uuid);
            } else if !seen_names.insert(op.name.to_lowercase()) {
                tracing::warn!("Duplicate operator name (case-insensitive): {}", op.name);
            }

            if op.level as u8 > 4 {
                tracing::warn!(
                    "Operator {} has invalid permission level: {}",
                    op.name,
                    op.level as u8
                );
            }
        }
        keep_last_of_each(&mut self.ops, |op| op.uuid);
    }
}

impl SaveJSONConfiguration for OperatorConfig {}

#[cfg(test)]
mod tests {
    use super::*;
    use pumpkin_util::PermissionLvl;

    const TEST_UUID: &str = "00000000-0000-0000-0000-000000000001";
    const SECOND_TEST_UUID: &str = "00000000-0000-0000-0000-000000000002";

    #[test]
    fn loads_vanilla_and_legacy_operator_entries() {
        for entry in [
            format!(
                r#"[{{"uuid":"{TEST_UUID}","name":"Operator","level":4,"bypassesPlayerLimit":true}}]"#
            ),
            format!(
                r#"[{{"uuid":"{TEST_UUID}","name":"Operator","level":4,"bypasses_player_limit":true}}]"#
            ),
        ] {
            let config: OperatorConfig = serde_json::from_str(&entry).unwrap();

            assert_eq!(config.ops.len(), 1);
            assert_eq!(config.ops[0].uuid, TEST_UUID.parse::<Uuid>().unwrap());
            assert_eq!(config.ops[0].level, PermissionLvl::Four);
            assert!(config.ops[0].bypasses_player_limit);
        }
    }

    #[test]
    fn only_the_last_entry_of_somebody_counts() {
        let mut config: OperatorConfig = serde_json::from_str(&format!(
            r#"[
                {{"uuid":"{TEST_UUID}","name":"Operator","level":4}},
                {{"uuid":"{SECOND_TEST_UUID}","name":"Second","level":3}},
                {{"uuid":"{TEST_UUID}","name":"Operator","level":2}}
            ]"#
        ))
        .unwrap();
        config.validate();
        let levels: Vec<_> = config.ops.iter().map(|op| op.level).collect();
        assert_eq!(levels, [PermissionLvl::Three, PermissionLvl::Two]);
    }

    #[test]
    fn defaults_missing_level_and_bypasses_player_limit() {
        let config: OperatorConfig = serde_json::from_str(&format!(
            r#"[
                {{"uuid":"{TEST_UUID}","name":"Operator","level":4}},
                {{"uuid":"{SECOND_TEST_UUID}","name":"Operator","bypassesPlayerLimit":true}}
            ]"#
        ))
        .unwrap();

        assert_eq!(config.ops.len(), 2);
        assert_eq!(config.ops[0].level, PermissionLvl::Four);
        assert!(!config.ops[0].bypasses_player_limit);
        assert_eq!(config.ops[1].level, PermissionLvl::Zero);
        assert!(config.ops[1].bypasses_player_limit);
    }
}
