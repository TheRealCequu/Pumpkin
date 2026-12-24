//! Fills in what a text component takes from the world: scores, names of entities and NBT.

use std::sync::Arc;

use pumpkin_data::{
    data_component_impl::{Filterable, WrittenBookContentImpl},
    item_stack::ItemStack,
    packet::CURRENT_MC_VERSION,
};
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use pumpkin_protocol::NumberFormat;
use pumpkin_util::{
    math::position::BlockPos,
    text::{TextComponent, color::NamedColor},
};
use rustc_hash::FxHashMap;

use super::{
    argument_types::{
        argument_type::ArgumentType,
        component::{ComponentArgumentType, ERROR_INVALID_COMPONENT},
        coordinates::block_pos::BlockPosArgumentType,
        entity::NOT_SINGLE_ENTITY_ERROR_TYPE,
        entity_selector::parser::EntitySelectorParser,
        identifier::IdentifierArgumentType,
        nbt_path::NbtPathArgumentType,
    },
    commands::{DataAccessor, EntityDataAccessor, StorageDataAccessor, snbt_colorful_display},
    context::{command_context::CommandContext, command_source::CommandSource},
    errors::command_syntax_error::CommandSyntaxError,
    string_reader::StringReader,
};
use crate::entity::EntityBase;

const DEFAULT_RESOLVED_COMPONENT_LIMIT: usize = 65_536;
/// How much NBT a text shows that players can write, in a book or on a sign. Vanilla allows
/// [`DEFAULT_RESOLVED_COMPONENT_LIMIT`], enough to stop a region for minutes.
const PLACED_COMPONENT_LIMIT: usize = 1024;
/// Vanilla `WrittenBookContent.PAGE_LENGTH`.
const MAX_PAGE_LENGTH: usize = 32_767;
const DEPTH_LIMIT: usize = 100;
/// The name of a score that stands for whoever reads the text.
const WILDCARD: &str = "*";

/// The parts of a component that hold further components.
const NESTED: [&str; 4] = ["extra", "with", "separator", "fallback"];

/// The parts of a component that resolving replaces. The rest is its style.
const CONTENT: [&str; 12] = [
    "type",
    "text",
    "score",
    "selector",
    "nbt",
    "separator",
    "interpret",
    "plain",
    "entity",
    "block",
    "storage",
    "extra",
];

/// A list is one component with siblings, a list in a list is one level deeper.
const fn list_depth(part: &NbtTag, depth: usize) -> usize {
    depth + matches!(part, NbtTag::List(_)) as usize
}

/// Calls `visit` with every component directly in this one.
fn visit_nested(
    data: &mut NbtCompound,
    mut visit: impl FnMut(&mut NbtTag) -> Result<(), CommandSyntaxError>,
) -> Result<(), CommandSyntaxError> {
    for key in NESTED {
        if let Some(child) = data.child_tags.get_mut(key) {
            visit(child)?;
        }
    }
    if let Some(NbtTag::Compound(hover)) = data.child_tags.get_mut("hover_event")
        && hover.get_string("action") == Some("show_text")
        && let Some(child) = hover.child_tags.get_mut("value")
    {
        visit(child)?;
    }
    Ok(())
}

/// Whether there is anything to resolve in a component.
fn is_dynamic(tag: &mut NbtTag, depth: usize) -> bool {
    match tag {
        _ if depth > DEPTH_LIMIT => false,
        NbtTag::List(parts) => parts
            .iter_mut()
            .any(|part| is_dynamic(part, list_depth(part, depth))),
        NbtTag::Compound(data) => {
            let mut found = ["score", "selector", "nbt"]
                .iter()
                .any(|kind| data.child_tags.contains_key(*kind));
            let _ = visit_nested(data, |child| {
                found = found || is_dynamic(child, depth + 1);
                Ok(())
            });
            found
        }
        _ => false,
    }
}

/// Empties the scores and NBT of a component and keeps its literal siblings and styles.
pub fn remove_unresolved(tag: &mut NbtTag, depth: usize) {
    if depth > DEPTH_LIMIT {
        return;
    }
    match tag {
        NbtTag::List(parts) => parts
            .iter_mut()
            .for_each(|part| remove_unresolved(part, list_depth(part, depth))),
        NbtTag::Compound(data) => {
            let _ = visit_nested(data, |child| {
                remove_unresolved(child, depth + 1);
                Ok(())
            });
            if data.get_compound("score").is_some() || data.get_string("nbt").is_some() {
                data.child_tags.remove("score");
                data.child_tags.remove("nbt");
                data.put_string("text", String::new());
            }
        }
        _ => {}
    }
}

/// Vanilla `ComponentUtils.resolve` with its `ResolutionContext`.
pub struct TextResolver<'a> {
    source: &'a CommandSource,
    /// Whose score a `*` shows.
    reader: Option<&'a dyn EntityBase>,
    resolved: usize,
    limit: usize,
    /// What the NBT components read so far, by kind and place.
    sources: FxHashMap<(&'static str, String), Arc<[NbtTag]>>,
}

impl<'a> TextResolver<'a> {
    pub fn new(source: &'a CommandSource) -> Self {
        Self::for_reader(source, source.entity.as_deref())
    }

    pub fn for_reader(source: &'a CommandSource, reader: Option<&'a dyn EntityBase>) -> Self {
        Self {
            source,
            reader,
            resolved: 0,
            limit: DEFAULT_RESOLVED_COMPONENT_LIMIT,
            sources: FxHashMap::default(),
        }
    }

    /// For a text in the world, which no command shows.
    pub fn placed(source: &'a CommandSource) -> Self {
        Self {
            limit: PLACED_COMPONENT_LIMIT,
            ..Self::new(source)
        }
    }

    /// Vanilla `WrittenBookContent.resolveForItem`. Returns whether the pages were resolved.
    pub fn resolve_book(&mut self, book: &mut ItemStack) -> bool {
        let Some(content) = book.get_data_component::<WrittenBookContentImpl>() else {
            return false;
        };
        if content.resolved {
            return false;
        }
        let mut content = content.clone();
        content.resolved = true;
        let pages: Option<Vec<_>> = content.pages.iter().map(|page| self.page(page)).collect();
        let fits = pages.is_some();
        if let Some(pages) = pages {
            content.pages = pages.into();
        }
        book.set_data_component(content);
        fits
    }

    /// Returns `None` if there is too much on the page now.
    fn page(&mut self, page: &Filterable<TextComponent>) -> Option<Filterable<TextComponent>> {
        let mut resolve = |text: &TextComponent| {
            let Ok(text) = self.resolve(text) else {
                return Some(text.clone());
            };
            let length = text.to_json_for_version(&CURRENT_MC_VERSION).len();
            (length <= MAX_PAGE_LENGTH).then_some(text)
        };
        Some(Filterable {
            raw: resolve(&page.raw)?,
            filtered: match &page.filtered {
                Some(text) => Some(resolve(text)?),
                None => None,
            },
        })
    }

    /// Vanilla `ComponentArgument.getResolvedComponent`.
    pub fn argument(
        context: &CommandContext,
        name: &str,
    ) -> Result<TextComponent, CommandSyntaxError> {
        TextResolver::new(&context.source).resolve(&ComponentArgumentType::get(context, name)?)
    }

    pub fn resolve(&mut self, text: &TextComponent) -> Result<TextComponent, CommandSyntaxError> {
        let mut tag = text.0.to_nbt_tag_for_version(&CURRENT_MC_VERSION);
        if !is_dynamic(&mut tag, 0) {
            return Ok(text.clone());
        }
        self.resolve_tag(&mut tag)?;
        to_component(&tag)
    }

    pub fn resolve_tag(&mut self, tag: &mut NbtTag) -> Result<(), CommandSyntaxError> {
        self.component(tag, 0)
    }

    fn component(&mut self, tag: &mut NbtTag, depth: usize) -> Result<(), CommandSyntaxError> {
        if depth > DEPTH_LIMIT {
            return Ok(());
        }
        let data = match tag {
            NbtTag::List(parts) => {
                return parts
                    .iter_mut()
                    .try_for_each(|part| self.component(part, list_depth(part, depth)));
            }
            NbtTag::Compound(data) => data,
            _ => return Ok(()),
        };
        visit_nested(data, |child| self.component(child, depth + 1))?;

        let mut content = if let Some(score) = data.get_compound("score") {
            to_nbt(&self.score(score)?)
        } else if let Some(selector) = data.get_string("selector") {
            to_nbt(&self.names(selector, data)?)
        } else if data.get_string("nbt").is_some() {
            if self.resolved > self.limit {
                to_nbt(&TextComponent::empty())
            } else {
                self.resolved += 1;
                self.nbt(data, depth + 1)?
            }
        } else {
            return Ok(());
        };
        if let Some(NbtTag::List(siblings)) = data.child_tags.remove("extra") {
            add_siblings(&mut content, siblings);
        }
        // MutableComponent.withStyle overlays the original style on the resolved
        // root. Moving it to a child would hide its click event from a sign.
        for (key, value) in std::mem::take(&mut data.child_tags) {
            if !CONTENT.contains(&&*key) {
                content.child_tags.insert(key, value);
            }
        }
        *data = content;
        Ok(())
    }

    fn names(
        &self,
        selector: &str,
        data: &NbtCompound,
    ) -> Result<TextComponent, CommandSyntaxError> {
        let selector = EntitySelectorParser::new(&mut StringReader::new(selector), true)
            .parse_and_consume()?;
        let separator = data
            .get("separator")
            .and_then(TextComponent::try_from_nbt)
            .unwrap_or_else(|| TextComponent::text(", ").color_named(NamedColor::Gray));
        let entities = selector.find_entities(self.source)?;
        Ok(if let [entity] = entities.as_slice() {
            entity.get_display_name()
        } else {
            let names = entities.iter().map(|entity| entity.get_display_name());
            TextComponent::join(names.collect(), &separator)
        })
    }

    fn score(&self, data: &NbtCompound) -> Result<TextComponent, CommandSyntaxError> {
        let mut name = required(data, "name")?.to_owned();
        if name == WILDCARD {
            if let Some(reader) = self.reader {
                name = reader.get_scoreboard_name();
            }
        } else if name.starts_with('@') {
            let selector = EntitySelectorParser::new(&mut StringReader::new(name.as_str()), true)
                .parse_and_consume()?;
            match selector.find_entities(self.source)?.as_slice() {
                [] => {}
                [entity] => name = entity.get_scoreboard_name(),
                _ => return Err(NOT_SINGLE_ENTITY_ERROR_TYPE.create_without_context()),
            }
        }
        let objective = required(data, "objective")?;
        let Some(world) = self.source.world.as_ref() else {
            return Ok(TextComponent::empty());
        };
        let board = world
            .scoreboard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(score) = board.get_score(&name, objective) else {
            return Ok(TextComponent::empty());
        };
        let format = score
            .number_format
            .as_ref()
            .or_else(|| board.get_objective(objective)?.number_format.as_ref());
        let mut value = TextComponent::text(score.value.0.to_string());
        match format {
            Some(NumberFormat::Blank) => return Ok(TextComponent::empty()),
            Some(NumberFormat::Fixed(text)) => return Ok(text.clone()),
            Some(NumberFormat::Styled(style)) => *value.0.style = style.clone(),
            None => {}
        }
        Ok(value)
    }

    fn nbt(&mut self, data: &NbtCompound, depth: usize) -> Result<NbtCompound, CommandSyntaxError> {
        let path = ArgumentType::<CommandSource>::parse(
            &NbtPathArgumentType,
            &mut StringReader::new(required(data, "nbt")?),
        )?;
        let inputs = self.nbt_sources(data)?;
        let separator = data
            .get("separator")
            .and_then(TextComponent::try_from_nbt)
            .unwrap_or_else(|| TextComponent::text(", "));
        let mut result: Option<NbtCompound> = None;
        for input in &*inputs {
            for value in path.get(input).unwrap_or_default() {
                let text = if data.get_bool("interpret") == Some(true) {
                    let Some(text) = TextComponent::try_from_nbt(&value) else {
                        continue;
                    };
                    let mut text = NbtTag::Compound(to_nbt(&text));
                    if self.component(&mut text, depth).is_err() {
                        continue;
                    }
                    let NbtTag::Compound(text) = text else {
                        continue;
                    };
                    text
                } else {
                    let text = snbt_colorful_display(&value, 0);
                    if data.get_bool("plain") == Some(true) {
                        to_nbt(&TextComponent::text(text.get_text()))
                    } else {
                        to_nbt(&text)
                    }
                };
                if let Some(result) = &mut result {
                    let separator = NbtTag::Compound(to_nbt(&separator));
                    add_siblings(result, vec![separator, NbtTag::Compound(text)]);
                } else {
                    result = Some(text);
                }
            }
        }
        Ok(result.unwrap_or_else(|| to_nbt(&TextComponent::empty())))
    }

    /// Reads each source once, however often a text refers to it.
    fn nbt_sources(&mut self, data: &NbtCompound) -> Result<Arc<[NbtTag]>, CommandSyntaxError> {
        let kind = ["storage", "entity"]
            .into_iter()
            .find(|kind| data.get_string(kind).is_some())
            .unwrap_or("block");
        let key = (kind, required(data, kind)?.to_owned());
        if let Some(read) = self.sources.get(&key) {
            return Ok(read.clone());
        }
        let read = self.read_sources(data)?;
        let read: Arc<[_]> = read.into_iter().map(NbtTag::Compound).collect();
        self.sources.insert(key, read.clone());
        Ok(read)
    }

    fn read_sources(&self, data: &NbtCompound) -> Result<Vec<NbtCompound>, CommandSyntaxError> {
        if let Some(storage) = data.get_string("storage") {
            let id = ArgumentType::<CommandSource>::parse(
                &IdentifierArgumentType,
                &mut StringReader::new(storage),
            )?;
            let server = self.source.server().clone();
            return Ok(vec![
                StorageDataAccessor::new(id.to_string(), server).get_data()?,
            ]);
        }
        if let Some(entity) = data.get_string("entity") {
            return EntitySelectorParser::new(&mut StringReader::new(entity), true)
                .parse_and_consume()?
                .find_entities(self.source)?
                .into_iter()
                .map(|entity| EntityDataAccessor::new(entity).get_data())
                .collect();
        }
        let coordinates = ArgumentType::<CommandSource>::parse(
            &BlockPosArgumentType,
            &mut StringReader::new(required(data, "block")?),
        )?;
        let pos = BlockPos::floored_v(coordinates.resolve(self.source));
        if let Some(world) = self.source.world.as_ref()
            && world.level.is_chunk_loaded(&pos.chunk_position())
            && let Some(entity) = world.get_block_entity(&pos)
        {
            let mut nbt = NbtCompound::new();
            entity.write_internal(&mut nbt);
            return Ok(vec![nbt]);
        }
        Ok(Vec::new())
    }
}

fn required<'t>(data: &'t NbtCompound, key: &str) -> Result<&'t str, CommandSyntaxError> {
    data.get_string(key).ok_or_else(|| {
        ERROR_INVALID_COMPONENT.create_without_context(TextComponent::text(format!("No key {key}")))
    })
}

fn to_nbt(text: &TextComponent) -> NbtCompound {
    text.to_nbt_compound_for_version(&CURRENT_MC_VERSION)
}

fn add_siblings(component: &mut NbtCompound, mut siblings: Vec<NbtTag>) {
    if let Some(NbtTag::List(extra)) = component.child_tags.get_mut("extra") {
        extra.append(&mut siblings);
    } else if !siblings.is_empty() {
        component.put_list("extra", siblings);
    }
}

fn to_component(tag: &NbtTag) -> Result<TextComponent, CommandSyntaxError> {
    TextComponent::try_from_nbt(tag).ok_or_else(|| {
        ERROR_INVALID_COMPONENT.create_without_context(TextComponent::text("Too much text"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        command::{CommandSender, context::command_source::Origin},
        entity::ai::test_support,
    };
    use pumpkin_data::{dimension::Dimension, item::Item};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn texts_show_what_is_in_the_world() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (_ann, _peer) = test_support::java_sound_recipient(&server, &world, "Ann")?;
        let (ben, _peer) = test_support::java_sound_recipient(&server, &world, "Ben")?;
        let source = CommandSender::Console.into_source(&server);
        let run = |command: &str| {
            let dispatcher = server.command_dispatcher.load();
            let done = dispatcher.execute_input(command, &source);
            done.map_err(|error| format!("{command}: {error:?}"))
        };
        run("scoreboard objectives add kills dummy {text:Kills,color:red}")?;
        run("scoreboard players set Ann kills 3")?;
        run("scoreboard players set Ben kills 5")?;
        run(
            "data merge storage test:texts {line:[{text:one},{score:{name:Ann,objective:kills}}]}",
        )?;

        let read = |text: &str, source: &CommandSource, reader: Option<&dyn EntityBase>| {
            let text = serde_json::from_str(text).unwrap();
            let text = TextResolver::for_reader(source, reader).resolve(&text);
            text.map(TextComponent::get_text)
                .map_err(|error| format!("{error:?}"))
        };
        for (text, shown) in [
            (r#"{"selector":"@a[name=Ann]"}"#, "Ann"),
            (
                r#"{"selector":"@a[sort=arbitrary]","separator":{"text":"+"}}"#,
                "Ann+Ben",
            ),
            (r#"{"score":{"name":"*","objective":"kills"}}"#, "5"),
            (
                r#"{"score":{"name":"@a[name=Ann]","objective":"kills"}}"#,
                "3",
            ),
            (r#"{"score":{"name":"Ann","objective":"none"}}"#, ""),
            (
                r#"{"text":"a","extra":[{"nbt":"line[]","storage":"test:texts","interpret":true}]}"#,
                "aone, 3",
            ),
        ] {
            let ben: &dyn EntityBase = ben.as_ref();
            assert_eq!(read(text, &source, Some(ben))?, shown, "{text}");
        }

        let nobody = source.clone().with_origin(Origin::Nobody);
        assert!(read(r#"{"selector":"@a"}"#, &nobody, None).is_err());
        assert!(
            read(
                r#"{"score":{"name":"@a","objective":"kills"}}"#,
                &source,
                None
            )
            .is_err()
        );

        // Texts that show themselves over and over, in lists in lists and twice each.
        let itself = "{nbt:x,storage:'test:deep',interpret:1b}";
        let deep = format!("{}{itself}{}", "[".repeat(200), "]".repeat(200));
        run(&format!("data modify storage test:deep x set value {deep}"))?;
        run(&format!("bossbar add test:deep {itself}"))?;
        run(&format!(
            "data modify storage test:deep x set value [{itself},{itself}]"
        ))?;
        assert!(run(&format!("bossbar add test:wide {itself}")).is_err());

        let mut book = ItemStack::new(1, &Item::WRITTEN_BOOK);
        let score = r#"{"score":{"name":"Ann","objective":"kills"}}"#;
        let content = |page: TextComponent| WrittenBookContentImpl {
            title: "Book".to_owned().into(),
            author: "Ann".to_owned(),
            generation: 0,
            pages: vec![page.into()].into(),
            resolved: false,
        };
        book.set_data_component(content(serde_json::from_str(score)?));
        assert!(TextResolver::new(&source).resolve_book(&mut book));
        assert!(!TextResolver::new(&source).resolve_book(&mut book), "once");
        let read = book.get_data_component::<WrittenBookContentImpl>();
        let page = read.map(|content| content.pages[0].raw.clone().get_text());
        assert_eq!(page.as_deref(), Some("3"));

        Ok(())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn objectives_and_scores_change_how_they_look() -> Result<(), Box<dyn std::error::Error>>
    {
        let folder = tempfile::tempdir()?;
        let server = test_support::server(&folder).await?;
        let world = server.get_world_from_dimension(&Dimension::OVERWORLD);
        let (_ben, _peer) = test_support::java_sound_recipient(&server, &world, "Ben")?;
        let source = CommandSender::Console.into_source(&server);
        let run = |command: &str| {
            let dispatcher = server.command_dispatcher.load();
            let done = dispatcher.execute_input(command, &source);
            done.map_err(|error| format!("{command}: {error:?}"))
        };
        run("scoreboard objectives add kills dummy {text:Kills,color:red}")?;
        run("scoreboard players set Ann kills 3")?;
        run("scoreboard players set Ben kills 5")?;
        run("scoreboard players display numberformat Ann kills fixed {text:many}")?;
        run("scoreboard players display name Ann kills {selector:'@a[name=Ben]'}")?;
        run("scoreboard objectives modify kills numberformat styled {color:gold}")?;
        run("scoreboard objectives modify kills displayname 'Best'")?;
        run("scoreboard objectives modify kills rendertype hearts")?;
        assert_eq!(run("scoreboard objectives list")?, 1);
        assert_eq!(run("scoreboard players list")?, 2);
        assert_eq!(run("scoreboard players list Ann")?, 1);
        {
            let board = world.scoreboard.lock().unwrap();
            let score = board.get_score("Ann", "kills").unwrap();
            assert_eq!(score.display_name.clone().unwrap().get_text(), "Ben");
            let fixed = NumberFormat::Fixed(TextComponent::text("many"));
            assert_eq!(score.number_format, Some(fixed));
            let objective = board.get_objective("kills").unwrap();
            assert_eq!(objective.display_name.clone().get_text(), "Best");
            assert!(matches!(
                objective.number_format,
                Some(NumberFormat::Styled(_))
            ));
        };
        run("scoreboard players display name Ann kills")?;
        run("scoreboard players display numberformat Ann kills")?;
        let board = world.scoreboard.lock().unwrap();
        let score = board.get_score("Ann", "kills").unwrap();
        assert!(score.display_name.is_none() && score.number_format.is_none());
        assert_eq!(score.value.0, 3);
        Ok(())
    }
}
