use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::num::NonZero;
use std::path::PathBuf;
use std::sync::LazyLock;

use pumpkin_util::world_seed::Seed;
use pumpkin_util::{Difficulty, GameMode, PermissionLvl, ProfileAction};
use serde::Deserialize;
use serde::de::value::Error;
use uuid::Uuid;

use super::path::{join, split};
use crate::PumpkinConfig;

/// A type that can say which settings it consists of. Derive it with [`pumpkin_macros::Settings`].
pub trait Describe {
    /// Whether the type has settings of its own, instead of being the value of one.
    const IS_SECTION: bool;

    /// What the type looks like.
    fn shape() -> Shape;
}

/// What a type of the configuration looks like.
#[derive(Clone, Debug)]
pub enum Shape {
    /// `true` or `false`.
    Switch,
    /// A whole number.
    Integer {
        /// The smallest number the type holds.
        min: i64,
        /// The largest number the type holds.
        max: i64,
    },
    /// A number.
    Number {
        /// Whether the server keeps it as an `f32`, which would show 19.9 as 19.899999618530273.
        single: bool,
    },
    /// Text. Says what kind of text, if not any will do.
    Text(Option<&'static str>),
    /// One of several names.
    Choice(Vec<Choice>),
    /// A value that may be missing.
    Optional(Box<Self>),
    /// Any number of values.
    List(Box<Self>),
    /// Values with names the owner chooses.
    Map(Box<Self>),
    /// Several settings.
    Section(Vec<Field>),
}

/// One field of a [`Shape::Section`].
#[derive(Clone, Debug)]
pub struct Field {
    /// Its name in the file.
    pub name: &'static str,
    /// Other names the file may use for it.
    pub aliases: &'static [&'static str],
    /// The doc comment.
    pub description: &'static str,
    /// Whether its own fields stand in the place of the field.
    pub flatten: bool,
    /// When a change takes effect. `None` for a section, whose fields say it.
    pub effect: Option<Effect>,
    /// Whether only the console may change it.
    pub console: bool,
    /// Whether nobody may see it.
    pub secret: bool,
    /// Whether the text may have several lines.
    pub multiline: bool,
    /// The smallest and largest number that make sense.
    pub range: Option<(f64, f64)>,
    /// The texts that make sense.
    pub choices: &'static [&'static str],
    /// Its type.
    pub shape: Shape,
}

/// One of the names a setting takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// The name, as it stands in the file.
    pub name: &'static str,
    /// What it means. Can be empty.
    pub description: &'static str,
}

/// When a change of a setting takes effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// At once.
    Now,
    /// At once, but only for what the text names, such as "players who join from now on".
    Next(&'static str),
    /// When the server starts the next time. Until then only the file has the new value.
    Restart,
    /// When a world is created. Worlds that exist keep what they have.
    NewWorld,
}

impl Effect {
    /// Whether the running server takes the new value over.
    #[must_use]
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Now | Self::Next(_))
    }
}

impl fmt::Display for Effect {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Now => formatter.write_str("active now"),
            Self::Next(whom) => write!(formatter, "active now for {whom}"),
            Self::Restart => formatter.write_str("active after a restart"),
            Self::NewWorld => formatter.write_str("only for a new main world"),
        }
    }
}

/// Everything the server can be told, from the configuration types.
static ROOT: LazyLock<Shape> = LazyLock::new(PumpkinConfig::shape);

/// A place in the configuration: a section, a table of names, or one setting.
#[derive(Clone)]
pub struct Node {
    /// The names on the way there, as the file has them.
    pub path: Vec<String>,
    /// The description of the last field on the way.
    pub description: &'static str,
    pub effect: Option<Effect>,
    pub console: bool,
    pub secret: bool,
    pub multiline: bool,
    pub range: Option<(f64, f64)>,
    pub choices: &'static [&'static str],
    pub shape: &'static Shape,
    /// How many names of the path lead to the entry of a table with names of the owner. Such an
    /// entry comes and goes as a whole.
    pub entry: Option<usize>,
}

impl Node {
    pub fn root() -> Self {
        Self {
            path: Vec::new(),
            description: "",
            effect: None,
            console: false,
            secret: false,
            multiline: false,
            range: None,
            choices: &[],
            shape: &ROOT,
            entry: None,
        }
    }

    /// Finds the place with this path. A name may be written like one of its aliases.
    pub fn find(path: &str) -> Option<Self> {
        let mut node = Self::root();
        for name in split(path)? {
            node = node.child(&name)?;
        }
        Some(node)
    }

    pub fn child(&self, name: &str) -> Option<Self> {
        match self.shape {
            Shape::Section(fields) => find_field(fields, name).map(|field| self.field(field)),
            Shape::Map(value) => {
                let mut child = self.clone();
                child.path.push(name.to_string());
                child.entry.get_or_insert(child.path.len());
                child.shape = value;
                Some(child)
            }
            _ => None,
        }
    }

    fn field(&self, field: &'static Field) -> Self {
        let mut path = self.path.clone();
        path.push(field.name.to_string());
        Self {
            path,
            description: field.description,
            effect: field.effect,
            console: self.console || field.console || field.secret,
            secret: self.secret || field.secret,
            multiline: field.multiline,
            range: field.range,
            choices: field.choices,
            shape: &field.shape,
            entry: self.entry,
        }
    }

    /// The places right below this one, in the order of the code. `values` has the names in
    /// tables whose names the owner chooses.
    pub fn children(&self, values: &[&toml::Table]) -> Vec<Self> {
        match self.shape {
            Shape::Section(fields) => {
                let mut found = Vec::new();
                flat_fields(fields, &mut |field| found.push(self.field(field)));
                found
            }
            Shape::Map(_) => {
                let mut names: Vec<_> = values
                    .iter()
                    .filter_map(|values| super::tree::get(values, &self.path)?.as_table())
                    .flat_map(|table| table.keys())
                    .collect();
                names.sort();
                names.dedup();
                names
                    .into_iter()
                    .filter_map(|name| self.child(name))
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    pub const fn is_setting(&self) -> bool {
        !matches!(self.shape, Shape::Section(_) | Shape::Map(_))
    }

    /// Every setting at or below this place.
    pub fn settings(&self, values: &[&toml::Table]) -> Vec<Self> {
        if self.is_setting() {
            return vec![self.clone()];
        }
        self.children(values)
            .iter()
            .flat_map(|child| child.settings(values))
            .collect()
    }

    /// The names the file may use for the last name of the path, the usual one first.
    pub fn names_in_file(path: &[String]) -> Vec<Vec<&str>> {
        let mut node = Some(Self::root());
        path.iter()
            .map(|name| {
                let mut names = vec![name.as_str()];
                if let Some(Shape::Section(fields)) = node.as_ref().map(|node| node.shape)
                    && let Some(field) = find_field(fields, name)
                {
                    names.extend(field.aliases);
                }
                node = node.as_ref().and_then(|node| node.child(name));
                names
            })
            .collect()
    }

    pub fn path(&self) -> String {
        join(&self.path)
    }
}

fn find_field(fields: &'static [Field], name: &str) -> Option<&'static Field> {
    fields.iter().find_map(|field| {
        if field.flatten
            && let Shape::Section(fields) = &field.shape
        {
            find_field(fields, name)
        } else {
            (field.name == name || field.aliases.contains(&name)).then_some(field)
        }
    })
}

fn flat_fields(fields: &'static [Field], visit: &mut impl FnMut(&'static Field)) {
    for field in fields {
        if field.flatten
            && let Shape::Section(fields) = &field.shape
        {
            flat_fields(fields, visit);
        } else {
            visit(field);
        }
    }
}

/// A [`Shape::Choice`] with the names serde reads for `T`, and a description for each.
#[must_use]
pub fn choice<T: for<'de> Deserialize<'de>>(descriptions: &[&'static str]) -> Shape {
    Shape::Choice(
        names::<T>()
            .iter()
            .enumerate()
            .map(|(index, name)| Choice {
                name,
                description: descriptions.get(index).copied().unwrap_or_default(),
            })
            .collect(),
    )
}

/// The names of the variants, straight from the `Deserialize` implementation, so that a rename
/// can't be missed.
fn names<T: for<'de> Deserialize<'de>>() -> &'static [&'static str] {
    struct Names<'a>(&'a mut &'static [&'static str]);

    impl<'de> serde::Deserializer<'de> for Names<'_> {
        type Error = Error;

        fn deserialize_any<V: serde::de::Visitor<'de>>(self, _: V) -> Result<V::Value, Error> {
            Err(serde::de::Error::custom("only asks for the names"))
        }

        fn deserialize_enum<V: serde::de::Visitor<'de>>(
            self,
            _: &'static str,
            names: &'static [&'static str],
            visitor: V,
        ) -> Result<V::Value, Error> {
            *self.0 = names;
            self.deserialize_any(visitor)
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
            option unit unit_struct newtype_struct seq tuple tuple_struct map struct identifier
            ignored_any
        }
    }

    let mut names: &'static [&'static str] = &[];
    let _ = T::deserialize(Names(&mut names));
    names
}

macro_rules! values {
    ($($ty:ty => $shape:expr),* $(,)?) => {
        $(impl Describe for $ty {
            const IS_SECTION: bool = false;

            fn shape() -> Shape {
                $shape
            }
        })*
    };
}

const fn integer(min: i64, max: i64) -> Shape {
    Shape::Integer { min, max }
}

values! {
    bool => Shape::Switch,
    u16 => integer(0, u16::MAX as i64),
    i32 => integer(0, i32::MAX as i64),
    u32 => integer(0, u32::MAX as i64),
    // TOML has no larger numbers.
    u64 => integer(0, i64::MAX),
    usize => integer(0, i64::MAX),
    NonZero<u8> => integer(1, u8::MAX as i64),
    PermissionLvl => integer(PermissionLvl::Zero as i64, PermissionLvl::Four as i64),
    f32 => Shape::Number { single: true },
    f64 => Shape::Number { single: false },
    String => Shape::Text(None),
    PathBuf => Shape::Text(None),
    Seed => Shape::Text(None),
    SocketAddr => Shape::Text(Some("an address with a port, like 0.0.0.0:25565")),
    IpAddr => Shape::Text(Some("an IP address, like 203.0.113.7")),
    Uuid => Shape::Text(Some("a UUID")),
    Difficulty => choice::<Self>(&[]),
    GameMode => choice::<Self>(&[]),
    ProfileAction => choice::<Self>(&[]),
}

impl<T: Describe> Describe for Option<T> {
    const IS_SECTION: bool = false;

    fn shape() -> Shape {
        Shape::Optional(Box::new(T::shape()))
    }
}

impl<T: Describe> Describe for Vec<T> {
    const IS_SECTION: bool = false;

    fn shape() -> Shape {
        Shape::List(Box::new(T::shape()))
    }
}

impl<T: Describe, S> Describe for HashMap<String, T, S> {
    const IS_SECTION: bool = false;

    fn shape() -> Shape {
        Shape::Map(Box::new(T::shape()))
    }
}

impl<T: Describe> Describe for BTreeMap<String, T> {
    const IS_SECTION: bool = false;

    fn shape() -> Shape {
        Shape::Map(Box::new(T::shape()))
    }
}
