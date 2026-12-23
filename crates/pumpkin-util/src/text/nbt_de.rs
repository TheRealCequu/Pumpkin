use pumpkin_nbt::tag::NbtTag;
use serde::de::value::{Error, SeqDeserializer, StrDeserializer};
use serde::de::{DeserializeSeed, Deserializer, IntoDeserializer, MapAccess, SeqAccess, Visitor};

/// Lists and compounds inside each other, as `serde_json` allows them in the text form.
const MAX_DEPTH: usize = 128;
/// Every tag counts once for each tag around it, because reading a level copies what is inside.
const MAX_COPIED_TAGS: usize = 1 << 17;

/// Whether a component can be read without taking much more memory and stack than its tags do. A
/// client can send any tags.
pub fn is_affordable(tag: &NbtTag) -> bool {
    fn spend(tag: &NbtTag, depth: usize, left: &mut usize) -> bool {
        let tags = match tag {
            NbtTag::String(text) => 1 + text.len() / 32,
            NbtTag::ByteArray(values) => 1 + values.len(),
            NbtTag::IntArray(values) => 1 + values.len(),
            NbtTag::LongArray(values) => 1 + values.len(),
            _ => 1,
        };
        let Some(rest) = left.checked_sub(tags * (depth + 1)) else {
            return false;
        };
        *left = rest;
        match tag {
            _ if depth >= MAX_DEPTH => false,
            NbtTag::List(list) => list.iter().all(|tag| spend(tag, depth + 1, left)),
            NbtTag::Compound(compound) => compound
                .child_tags
                .values()
                .all(|tag| spend(tag, depth + 1, left)),
            _ => true,
        }
    }
    spend(tag, 0, &mut { MAX_COPIED_TAGS })
}

/// Reads a `Deserialize` type straight from an NBT tag.
pub struct TagDeserializer<'a>(pub &'a NbtTag);

impl<'de> Deserializer<'de> for TagDeserializer<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            NbtTag::End => visitor.visit_unit(),
            NbtTag::Byte(v) => visitor.visit_i8(*v),
            NbtTag::Short(v) => visitor.visit_i16(*v),
            NbtTag::Int(v) => visitor.visit_i32(*v),
            NbtTag::Long(v) => visitor.visit_i64(*v),
            NbtTag::Float(v) => visitor.visit_f32(*v),
            NbtTag::Double(v) => visitor.visit_f64(*v),
            NbtTag::String(v) => visitor.visit_borrowed_str(v),
            NbtTag::List(list) => visitor.visit_seq(TagSeq(list.iter())),
            NbtTag::Compound(compound) => visitor.visit_map(TagMap {
                entries: compound.child_tags.iter(),
                value: None,
            }),
            NbtTag::ByteArray(v) => visitor.visit_seq(SeqDeserializer::new(v.iter().copied())),
            NbtTag::IntArray(v) => visitor.visit_seq(SeqDeserializer::new(v.iter().copied())),
            NbtTag::LongArray(v) => visitor.visit_seq(SeqDeserializer::new(v.iter().copied())),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self.0 {
            NbtTag::String(v) => visitor.visit_enum(StrDeserializer::<Error>::new(v)),
            _ => self.deserialize_any(visitor),
        }
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct map struct
        identifier ignored_any
    }
}

struct TagSeq<'a>(std::slice::Iter<'a, NbtTag>);

impl<'de> SeqAccess<'de> for TagSeq<'de> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        self.0
            .next()
            .map(|tag| seed.deserialize(TagDeserializer(tag)))
            .transpose()
    }
}

struct TagMap<'a> {
    entries: pumpkin_nbt::compound::internal_map::Iter<'a, Box<str>, NbtTag>,
    value: Option<&'a NbtTag>,
}

impl<'de> MapAccess<'de> for TagMap<'de> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        let Some((key, value)) = self.entries.next() else {
            return Ok(None);
        };
        self.value = Some(value);
        seed.deserialize(key.as_ref().into_deserializer()).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        let value = self
            .value
            .take()
            .ok_or_else(|| serde::de::Error::custom("value without a key"))?;
        seed.deserialize(TagDeserializer(value))
    }
}

#[cfg(test)]
mod tests {
    use super::TagDeserializer;
    use crate::text::TextComponent;
    use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
    use serde::Deserialize;

    #[test]
    fn a_present_tag_is_some() {
        let tag = NbtTag::String("x".into());
        let value = Option::<String>::deserialize(TagDeserializer(&tag));
        assert_eq!(value, Ok(Some("x".to_string())));
    }

    fn compound(entries: Vec<(&str, NbtTag)>) -> NbtTag {
        let mut compound = NbtCompound::new();
        for (key, tag) in entries {
            compound.put(key, tag);
        }
        NbtTag::Compound(compound)
    }

    /// `levels` translations, each the argument of the one around it.
    fn nested_translations(levels: usize, innermost: NbtTag) -> NbtTag {
        (0..levels).fold(innermost, |inner, _| {
            compound(vec![
                ("translate", NbtTag::String("%1$s%1$s".into())),
                ("with", NbtTag::List(vec![inner])),
            ])
        })
    }

    #[test]
    fn an_array_below_many_levels_is_refused() {
        let with_array = |levels| {
            let array = NbtTag::ByteArray(vec![0; 10_000].into());
            let text = ("text", NbtTag::String("x".into()));
            nested_translations(levels, compound(vec![text, ("unknown", array)]))
        };
        assert!(TextComponent::try_from_nbt(&with_array(1)).is_some());
        assert!(TextComponent::try_from_nbt(&with_array(50)).is_none());
    }

    /// Runs as deep as the limit allows on a thread as small as those of the server.
    #[test]
    fn the_deepest_component_fits_on_the_stack() {
        let read_all = || {
            let hover = (0..60).fold(NbtTag::String("x".into()), |inner, _| {
                compound(vec![
                    ("text", NbtTag::String("x".into())),
                    (
                        "hover_event",
                        compound(vec![
                            ("action", NbtTag::String("show_text".into())),
                            ("value", inner),
                        ]),
                    ),
                ])
            });
            for tag in [hover, nested_translations(60, NbtTag::String("x".into()))] {
                let component = TextComponent::try_from_nbt(&tag);
                let Some(component) = component else {
                    return false;
                };
                let _ = component.clone().to_pretty_console();
                let _ = component.clone().0.to_translated();
                let _ = component
                    .0
                    .to_bedrock_legacy(crate::translation::Locale::EnUs);
            }
            true
        };
        let fits = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(read_all)
            .map(std::thread::JoinHandle::join)
            .is_ok_and(|result| result.is_ok_and(|all| all));
        assert!(fits);
    }

    #[test]
    fn repeated_arguments_do_not_multiply_without_end() {
        let name = nested_translations(40, NbtTag::String("long enough to notice".into()));
        let name = TextComponent::try_from_nbt(&name).map(|name| name.get_text().len());
        assert!(name.is_some_and(|length| (1..1 << 20).contains(&length)));

        // Each of the siblings alone stays within the budget.
        let sibling = compound(vec![
            ("translate", NbtTag::String("%1$s".repeat(1000).into())),
            (
                "with",
                NbtTag::List(vec![NbtTag::String("x".repeat(3000).into())]),
            ),
        ]);
        let name = TextComponent::try_from_nbt(&NbtTag::List(vec![sibling; 20]));
        let length = name.map(|name| name.get_text().len());
        assert!(length.is_some_and(|length| (1..5 << 20).contains(&length)));
    }

    #[test]
    fn a_color_with_a_multi_byte_character_is_refused() {
        let color = NbtTag::String("#a\u{e4}aaa".into());
        let tag = compound(vec![("text", NbtTag::String("x".into())), ("color", color)]);
        assert!(TextComponent::try_from_nbt(&tag).is_none());
    }
}
