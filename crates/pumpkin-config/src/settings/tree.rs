//! The configuration as TOML values.

use toml::{Table, Value};

use crate::{AdvancedConfiguration, BasicConfiguration, PumpkinConfig, TelemetryConfig};

/// The values in the layout of the file.
pub fn of(
    basic: &BasicConfiguration,
    advanced: &AdvancedConfiguration,
    telemetry: &TelemetryConfig,
) -> Result<Table, toml::ser::Error> {
    let mut values = Table::try_from(basic)?;
    values.extend(Table::try_from(advanced)?);
    values.insert("telemetry".to_string(), Value::try_from(telemetry)?);
    Ok(values)
}

pub fn of_config(config: &PumpkinConfig) -> Result<Table, toml::ser::Error> {
    of(&config.basic, &config.advanced, &config.telemetry)
}

pub fn get<'a>(values: &'a Table, path: &[String]) -> Option<&'a Value> {
    let (last, sections) = path.split_last()?;
    let mut values = values;
    for section in sections {
        values = values.get(section)?.as_table()?;
    }
    values.get(last)
}

/// Sets the value, or removes it.
pub fn set(values: &mut Table, path: &[String], value: Option<Value>) {
    let Some((last, sections)) = path.split_last() else {
        return;
    };
    let mut values = values;
    for section in sections {
        if value.is_none() && !values.contains_key(section) {
            return;
        }
        let Some(section) = values
            .entry(section.clone())
            .or_insert_with(|| Value::Table(Table::new()))
            .as_table_mut()
        else {
            return;
        };
        values = section;
    }
    match value {
        Some(value) => values.insert(last.clone(), value),
        None => values.remove(last),
    };
}

/// The paths at which the two differ. Where only one has a table, that is the path of the table.
pub fn differences(left: &Table, right: &Table) -> Vec<Vec<String>> {
    fn compare(left: &Table, right: &Table, path: &mut Vec<String>, found: &mut Vec<Vec<String>>) {
        for name in left
            .keys()
            .chain(right.keys().filter(|name| !left.contains_key(*name)))
        {
            path.push(name.clone());
            match (left.get(name), right.get(name)) {
                (Some(Value::Table(left)), Some(Value::Table(right))) => {
                    compare(left, right, path, found);
                }
                (Some(left), Some(right)) if same(left, right) => {}
                _ => found.push(path.clone()),
            }
            path.pop();
        }
    }
    let mut found = Vec::new();
    compare(left, right, &mut Vec::new(), &mut found);
    found
}

/// Equality that also holds for a float that is no number.
pub fn same(left: &Value, right: &Value) -> bool {
    left == right
        || matches!((left, right), (Value::Float(left), Value::Float(right)) if left.is_nan() && right.is_nan())
}
