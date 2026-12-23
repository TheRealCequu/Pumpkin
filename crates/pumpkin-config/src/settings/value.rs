//! Values between text, as people write and read it, and TOML.

use std::fmt;

use toml::Value;

use super::describe::{Choice, Field, Node, Shape};

/// What a setting takes.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// `true` or `false`.
    Switch,
    /// A whole number between these two, which are allowed too.
    Integer(i64, i64),
    /// A number between these two, which are allowed too. They can be infinite.
    Number(f64, f64),
    /// Text. Says what kind of text, if not any will do.
    Text(Option<&'static str>),
    /// One of these names.
    Choice(Vec<Choice>),
    /// Any number of values of one kind.
    List(Box<Self>),
    /// A list of things with several values each. It can only be changed in the file.
    Records,
}

impl Node {
    /// What the setting takes.
    pub fn kind(&self) -> Kind {
        Kind::of_shape(self.shape, self)
    }
}

impl Kind {
    fn of_shape(shape: &Shape, node: &Node) -> Self {
        let (low, high) = node.range.unwrap_or((f64::NEG_INFINITY, f64::INFINITY));
        match shape {
            Shape::Switch => Self::Switch,
            Shape::Integer { min, max } => {
                Self::Integer((*min).max(low as i64), (*max).min(high as i64))
            }
            Shape::Number { .. } => Self::Number(low, high),
            Shape::Text(_) if !node.choices.is_empty() => Self::Choice(
                node.choices
                    .iter()
                    .map(|name| Choice {
                        name,
                        description: "",
                    })
                    .collect(),
            ),
            Shape::Text(what) => Self::Text(*what),
            Shape::Choice(choices) => Self::Choice(choices.clone()),
            Shape::Optional(value) => Self::of_shape(value, node),
            Shape::List(value) => match &**value {
                Shape::Section(_) | Shape::Map(_) | Shape::List(_) => Self::Records,
                value => Self::List(Box::new(Self::of_shape(value, node))),
            },
            Shape::Map(_) | Shape::Section(_) => Self::Records,
        }
    }
}

const UNSIGNED_MAX: i64 = u32::MAX as i64;

impl fmt::Display for Kind {
    /// What is allowed, to go on after "It takes".
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Switch => formatter.write_str("true or false"),
            // These are only the ends of the types, nobody reaches them.
            Self::Integer(low, i64::MAX | UNSIGNED_MAX) => {
                write!(formatter, "a whole number, {low} or more")
            }
            Self::Integer(low, high) => write!(formatter, "a whole number from {low} to {high}"),
            Self::Number(low, high) => match (low.is_finite(), high.is_finite()) {
                (false, false) => formatter.write_str("a number"),
                (true, false) => write!(formatter, "a number, {low} or more"),
                (false, true) => write!(formatter, "a number, {high} or less"),
                (true, true) => write!(formatter, "a number from {low} to {high}"),
            },
            Self::Text(what) => formatter.write_str(what.unwrap_or("text")),
            Self::Choice(choices) => {
                for (index, choice) in choices.iter().enumerate() {
                    if index > 0 {
                        let last = index + 1 == choices.len();
                        formatter.write_str(if last { " or " } else { ", " })?;
                    }
                    formatter.write_str(choice.name)?;
                }
                Ok(())
            }
            Self::List(kind) => match &**kind {
                Self::Text(None) => formatter.write_str("a list"),
                kind => write!(formatter, "a list, each entry {kind}"),
            },
            Self::Records => formatter.write_str("a list that can only be changed in the file"),
        }
    }
}

/// A value to look at. A secret one only says that there is one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    /// There is no value.
    Unset,
    /// The value.
    Text(String),
    /// The values of a list.
    List(Vec<String>),
    /// There is a value, but it is a secret.
    Hidden,
    /// There is no fixed value, a new one is rolled each time.
    Random,
}

impl fmt::Display for Shown {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unset => formatter.write_str("not set"),
            Self::Text(text) if text.is_empty() => formatter.write_str("empty"),
            Self::Text(text) => formatter.write_str(text),
            Self::List(values) if values.is_empty() => formatter.write_str("nothing"),
            Self::List(values) => formatter.write_str(&values.join(", ")),
            Self::Hidden => formatter.write_str("hidden"),
            Self::Random => formatter.write_str("random"),
        }
    }
}

impl Shown {
    pub(super) fn of(node: &Node, value: Option<&Value>) -> Self {
        let Some(value) = value else {
            return Self::Unset;
        };
        if node.secret {
            let empty = value.as_str().is_some_and(str::is_empty);
            return if empty { Self::Unset } else { Self::Hidden };
        }
        match value {
            Value::Array(values) => {
                let fields = match node.shape {
                    Shape::List(item) => match &**item {
                        Shape::Section(fields) => Some(fields.as_slice()),
                        _ => None,
                    },
                    _ => None,
                };
                Self::List(
                    values
                        .iter()
                        .map(|value| match (value, fields) {
                            (Value::Table(record), Some(fields)) => show_record(record, fields),
                            _ => show(value, node.shape),
                        })
                        .collect(),
                )
            }
            value => Self::Text(show(value, node.shape)),
        }
    }
}

fn show(value: &Value, shape: &Shape) -> String {
    match value {
        Value::String(text) => escape(text),
        Value::Float(number) if matches!(shape, Shape::Number { single: true }) => {
            (*number as f32).to_string()
        }
        Value::Float(number) => number.to_string(),
        Value::Integer(number) => number.to_string(),
        Value::Boolean(value) => value.to_string(),
        value => escape(&value.to_string()),
    }
}

fn show_record(record: &toml::Table, fields: &[Field]) -> String {
    let mut text = String::new();
    for field in fields {
        let Some(value) = record.get(field.name) else {
            continue;
        };
        if value.as_str().is_some_and(str::is_empty) {
            continue;
        }
        if !text.is_empty() {
            text.push_str(", ");
        }
        text.push_str(field.name);
        text.push(' ');
        if field.secret {
            text.push_str("hidden");
        } else {
            text.push_str(&show(value, &field.shape));
        }
    }
    text
}

/// Makes one line of the text, so that no value can pretend to be a line of the log.
pub fn escape(text: &str) -> String {
    let mut line = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\n' => line.push_str("\\n"),
            character if character.is_control() => line.extend(character.escape_default()),
            character => line.push(character),
        }
    }
    line
}

/// Reads what somebody typed for the setting. The error says what is allowed instead.
pub fn parse(node: &Node, text: &str) -> Result<Value, String> {
    let kind = node.kind();
    if let Kind::List(_) = kind {
        let values: Vec<_> = text
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .collect();
        return parse_list(node, &values);
    }
    parse_kind(node, &kind, text)
}

/// Reads the values of a list.
pub fn parse_list<S: AsRef<str>>(node: &Node, values: &[S]) -> Result<Value, String> {
    let kind = node.kind();
    let Kind::List(item) = &kind else {
        return Err(refuse(node, None));
    };
    values
        .iter()
        .map(|value| parse_kind(node, item, value.as_ref()))
        .collect::<Result<_, _>>()
        .map(Value::Array)
}

/// Reads one more value for a list.
pub fn parse_item(node: &Node, text: &str) -> Result<Value, String> {
    match node.kind() {
        Kind::List(item) => parse_kind(node, &item, text),
        _ => Err(refuse(node, None)),
    }
}

fn parse_kind(node: &Node, kind: &Kind, text: &str) -> Result<Value, String> {
    let trimmed = text.trim();
    let value = match kind {
        Kind::Switch => match trimmed.to_ascii_lowercase().as_str() {
            "true" | "on" | "yes" => Some(Value::Boolean(true)),
            "false" | "off" | "no" => Some(Value::Boolean(false)),
            _ => None,
        },
        Kind::Integer(low, high) => trimmed
            .parse()
            .ok()
            .filter(|number| (low..=high).contains(&number))
            .map(Value::Integer),
        Kind::Number(low, high) => trimmed
            .parse::<f64>()
            .ok()
            .filter(|number| number.is_finite() && (low..=high).contains(&number))
            .map(Value::Float),
        Kind::Choice(choices) => choices
            .iter()
            .find(|choice| choice.name.eq_ignore_ascii_case(trimmed))
            .map(|choice| Value::String(choice.name.to_string())),
        Kind::Text(_) => {
            let text = if node.multiline {
                text.replace("\\n", "\n")
            } else {
                text.to_string()
            };
            if text
                .chars()
                .any(|character| character.is_control() && (character != '\n' || !node.multiline))
            {
                return Err(format!("{} takes one line of text.", node.path()));
            }
            Some(Value::String(text))
        }
        Kind::List(_) | Kind::Records => None,
    };
    value.ok_or_else(|| refuse(node, Some(text)))
}

/// Checks a value that somebody wrote into the file.
pub fn check(node: &Node, value: &Value) -> Result<(), String> {
    fn fits(kind: &Kind, value: &Value) -> bool {
        match (kind, value) {
            (Kind::Integer(low, high), Value::Integer(number)) => (low..=high).contains(&number),
            (Kind::Number(low, high), Value::Float(number)) => (low..=high).contains(&number),
            (Kind::List(kind), Value::Array(values)) => {
                values.iter().all(|value| fits(kind, value))
            }
            _ => true,
        }
    }
    if fits(&node.kind(), value) {
        Ok(())
    } else {
        Err(refuse(node, Some(&value.to_string())))
    }
}

/// Says what the setting takes. It repeats the text, unless the setting is a secret.
pub fn refuse(node: &Node, text: Option<&str>) -> String {
    let (path, kind) = (node.path(), node.kind());
    match text {
        Some(text) if !node.secret && text.chars().count() <= 60 => {
            format!("{path} takes {kind}, not \"{}\".", escape(text))
        }
        _ => format!("{path} takes {kind}."),
    }
}
