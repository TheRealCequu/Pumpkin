use pumpkin_data::translation;
use pumpkin_nbt::tag::NbtTag;
use pumpkin_util::text::{TextComponent, style::Style};

use crate::argument_types::argument_type::{ArgumentType, JavaClientArgumentType};
use crate::argument_types::nbt::NbtCompoundArgumentType;
use crate::context::command_context::CommandContext;
use crate::errors::command_syntax_error::CommandSyntaxError;
use crate::errors::error_types::CommandErrorType;
use crate::snbt::SnbtParser;
use crate::string_reader::StringReader;
use crate::suggestion::suggestions::{Suggestions, SuggestionsBuilder};

pub const ERROR_INVALID_STYLE: CommandErrorType<1> = CommandErrorType::new(
    translation::java::ARGUMENT_STYLE_INVALID,
    translation::java::ARGUMENT_STYLE_INVALID,
);

/// Parses the style of a text component from SNBT.
#[derive(Clone, Copy)]
pub struct StyleArgumentType;

impl<S: crate::source::CommandSource> ArgumentType<S> for StyleArgumentType {
    type Item = Style;

    fn parse(&self, reader: &mut StringReader) -> Result<Self::Item, CommandSyntaxError> {
        let start = reader.cursor();
        let mut text = ArgumentType::<S>::parse(&NbtCompoundArgumentType, reader)?;
        text.put_string("text", String::new());
        TextComponent::try_from_nbt(&NbtTag::Compound(text))
            .map(|text| *text.0.style)
            .ok_or_else(|| {
                let text = reader.string()[start..reader.cursor()].to_owned();
                reader.set_cursor(start);
                ERROR_INVALID_STYLE.create(reader, TextComponent::text(text))
            })
    }

    fn client_side_parser(&'_ self) -> JavaClientArgumentType {
        JavaClientArgumentType::Style
    }

    fn list_suggestions(
        &self,
        _context: &CommandContext<S>,
        builder: SuggestionsBuilder,
    ) -> Suggestions {
        SnbtParser::parse_for_suggestions(builder)
    }

    fn examples(&self) -> Vec<String> {
        examples!("{bold: true}", "{color: 'red'}", "{}")
    }
}

impl StyleArgumentType {
    pub fn get<S: crate::source::CommandSource>(
        context: &CommandContext<S>,
        name: &str,
    ) -> Result<Style, CommandSyntaxError> {
        context.get_argument::<Style>(name).cloned()
    }
}
