use crate::data_component_impl::{DataComponentImpl, SharedList};
use pumpkin_nbt::compound::NbtCompound;
use pumpkin_nbt::tag::NbtTag;
use pumpkin_util::text::TextComponent;
use pumpkin_util::version::JavaMinecraftVersion;

/// Vanilla `Filterable`: a text and what players with a text filter see instead.
#[derive(Clone, Debug, Hash, PartialEq, Eq, Default)]
pub struct Filterable<T> {
    pub raw: T,
    pub filtered: Option<T>,
}
impl<T> From<T> for Filterable<T> {
    fn from(raw: T) -> Self {
        Self {
            raw,
            filtered: None,
        }
    }
}
impl<T> Filterable<T> {
    /// Vanilla's codec takes `{raw: ..., filtered: ...}` or the text itself.
    fn read(tag: &NbtTag, read: impl Fn(&NbtTag) -> Option<T>) -> Option<Self> {
        let Some((raw, compound)) = tag
            .extract_compound()
            .and_then(|compound| Some((compound.get("raw")?, compound)))
        else {
            return Some(read(tag)?.into());
        };
        Some(Self {
            raw: read(raw)?,
            filtered: match compound.get("filtered") {
                Some(filtered) => Some(read(filtered)?),
                None => None,
            },
        })
    }

    fn write(&self, write: impl Fn(&T) -> NbtTag) -> NbtTag {
        let mut compound = NbtCompound::new();
        compound.put("raw", write(&self.raw));
        if let Some(filtered) = &self.filtered {
            compound.put("filtered", write(filtered));
        }
        NbtTag::Compound(compound)
    }
}

/// Plain text. Pumpkin used to save it as a text component, so that is read too.
fn read_text(tag: &NbtTag) -> Option<String> {
    match tag {
        NbtTag::String(text) => Some(text.to_string()),
        _ => TextComponent::try_from_nbt(tag).map(TextComponent::get_text),
    }
}

fn write_text(text: &String) -> NbtTag {
    NbtTag::String(text.as_str().into())
}

fn write_component(component: &TextComponent) -> NbtTag {
    component
        .0
        .to_nbt_tag_for_version(&JavaMinecraftVersion::V_26_4)
}

/// `pages`, where a missing list is an empty book.
fn read_pages<T>(
    compound: &NbtCompound,
    read: impl Fn(&NbtTag) -> Option<T>,
) -> Option<Vec<Filterable<T>>> {
    compound
        .get_list("pages")
        .unwrap_or_default()
        .iter()
        .map(|page| Filterable::read(page, &read))
        .collect()
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct WritableBookContentImpl {
    pub pages: SharedList<Filterable<String>>,
}
impl WritableBookContentImpl {
    pub const EMPTY: Self = Self {
        pages: SharedList::new(),
    };

    pub fn read_data(tag: &NbtTag) -> Option<Self> {
        let pages = read_pages(tag.extract_compound()?, read_text)?;
        Some(Self {
            pages: pages.into(),
        })
    }
}
impl DataComponentImpl for WritableBookContentImpl {
    fn write_data(&self) -> NbtTag {
        let mut compound = NbtCompound::new();
        let pages = self.pages.iter().map(|page| page.write(write_text));
        compound.put_list("pages", pages.collect());
        NbtTag::Compound(compound)
    }
    default_impl!(WritableBookContent);
}

/// Vanilla `WrittenBookContent` stores pages as filterable components, so the
/// parsed component is kept instead of being flattened to plain text.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct WrittenBookContentImpl {
    pub title: Filterable<String>,
    pub author: String,
    pub generation: i32,
    pub pages: SharedList<Filterable<TextComponent>>,
    pub resolved: bool,
}
impl WrittenBookContentImpl {
    pub fn read_data(tag: &NbtTag) -> Option<Self> {
        let compound = tag.extract_compound()?;
        let title = match compound.get("title") {
            Some(title) => Filterable::read(title, read_text)?,
            None => String::new().into(),
        };
        Some(Self {
            title,
            author: compound
                .get_string("author")
                .unwrap_or_default()
                .to_string(),
            generation: compound
                .get_numeric_int("generation")
                .unwrap_or(0)
                .clamp(0, 3),
            pages: read_pages(compound, TextComponent::try_from_nbt)?.into(),
            resolved: compound.get_bool("resolved").unwrap_or(false),
        })
    }
}
impl DataComponentImpl for WrittenBookContentImpl {
    fn write_data(&self) -> NbtTag {
        let mut compound = NbtCompound::new();
        compound.put("title", self.title.write(write_text));
        compound.put_string("author", self.author.clone());
        compound.put_int("generation", self.generation);
        let pages = self.pages.iter().map(|page| page.write(write_component));
        compound.put_list("pages", pages.collect());
        compound.put_bool("resolved", self.resolved);
        NbtTag::Compound(compound)
    }
    default_impl!(WrittenBookContent);
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, Default)]
pub struct DebugStickStateImpl {
    pub properties: Vec<(String, String)>,
}
#[allow(non_upper_case_globals)]
pub const DebugStickStateImpl: DebugStickStateImpl = DebugStickStateImpl {
    properties: Vec::new(),
};
impl DebugStickStateImpl {
    pub fn read_data(data: &NbtTag) -> Option<Self> {
        let mut properties = Vec::new();
        if let Some(compound) = data.extract_compound() {
            for (k, v) in &compound.child_tags {
                if let Some(s) = v.extract_string() {
                    properties.push((k.to_string(), s.to_string()));
                }
            }
        }
        Some(Self { properties })
    }
}
impl DataComponentImpl for DebugStickStateImpl {
    fn write_data(&self) -> NbtTag {
        let mut compound = NbtCompound::new();
        for (k, v) in &self.properties {
            compound.put_string(k.as_str(), v.clone());
        }
        NbtTag::Compound(compound)
    }
    default_impl!(DebugStickState);
}

#[cfg(test)]
mod tests {
    use super::*;
    use pumpkin_util::text::color::{Color, NamedColor};

    fn page_texts(pages: &[Filterable<TextComponent>]) -> Vec<String> {
        pages
            .iter()
            .map(|page| page.raw.clone().get_text())
            .collect()
    }

    fn compound(values: &[(&str, NbtTag)]) -> NbtTag {
        let mut compound = NbtCompound::new();
        for (key, value) in values {
            compound.put(key, value.clone());
        }
        NbtTag::Compound(compound)
    }

    fn raw_text(text: &str) -> NbtTag {
        Filterable::from(text.to_string()).write(write_text)
    }

    fn raw_list(values: &[&str]) -> NbtTag {
        NbtTag::List(values.iter().map(|v| raw_text(v)).collect())
    }

    #[test]
    fn written_book_preserves_styled_raw_components() {
        let mut styled = NbtCompound::new();
        styled.put_string("text", "hi".to_string());
        styled.put_string("color", "red".to_string());
        let mut wrapper = NbtCompound::new();
        wrapper.put("raw", NbtTag::Compound(styled));
        let tag = compound(&[
            ("title", raw_text("Styled")),
            ("pages", NbtTag::List(vec![NbtTag::Compound(wrapper)])),
        ]);
        let content = WrittenBookContentImpl::read_data(&tag).unwrap();
        assert_eq!(page_texts(&content.pages), ["hi"]);
        assert_eq!(
            content.pages[0].raw.0.style.color,
            Some(Color::Named(NamedColor::Red))
        );

        let read_back = WrittenBookContentImpl::read_data(&content.write_data()).unwrap();
        assert_eq!(page_texts(&read_back.pages), ["hi"]);
        assert_eq!(
            read_back.pages[0].raw.0.style.color,
            Some(Color::Named(NamedColor::Red))
        );
    }

    #[test]
    fn written_book_reads_raw_pages_and_title() {
        let tag = compound(&[
            ("title", raw_text("A Partner")),
            ("author", NbtTag::String("Dylan Collins".into())),
            ("pages", raw_list(&["first page", "second page"])),
        ]);
        let content = WrittenBookContentImpl::read_data(&tag).unwrap();
        assert_eq!(content.title.raw, "A Partner");
        assert_eq!(content.author, "Dylan Collins");
        assert_eq!(page_texts(&content.pages), ["first page", "second page"]);
    }

    #[test]
    fn written_book_still_reads_plain_strings() {
        let tag = compound(&[
            ("title", NbtTag::String("Plain".into())),
            (
                "pages",
                NbtTag::List(vec![NbtTag::String("plain page".into())]),
            ),
        ]);
        let content = WrittenBookContentImpl::read_data(&tag).unwrap();
        assert_eq!(content.title.raw, "Plain");
        assert_eq!(page_texts(&content.pages), ["plain page"]);
    }

    #[test]
    fn writable_book_reads_raw_pages() {
        let tag = compound(&[("pages", raw_list(&["hello"]))]);
        let content = WritableBookContentImpl::read_data(&tag).unwrap();
        assert_eq!(*content.pages, [Filterable::from("hello".to_string())]);
    }

    #[test]
    fn written_book_round_trip_keeps_pages() {
        let content = WrittenBookContentImpl {
            title: "Title".to_string().into(),
            author: "Author".to_string(),
            generation: 1,
            pages: vec![
                TextComponent::text("one").into(),
                TextComponent::text("two").into(),
            ]
            .into(),
            resolved: true,
        };
        let tag = content.write_data();
        let written_compound = match &tag {
            NbtTag::Compound(c) => c,
            _ => panic!("expected a compound"),
        };
        assert!(matches!(
            written_compound.get("title"),
            Some(NbtTag::Compound(_))
        ));
        let read_back = WrittenBookContentImpl::read_data(&tag).unwrap();
        assert_eq!(read_back, content);
    }
}
