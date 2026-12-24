use pumpkin_data::translation;
use pumpkin_util::text::TextComponent;

use crate::argument_types::argument_type::{ArgumentType, JavaClientArgumentType};
use crate::context::command_context::CommandContext;
use crate::errors::command_syntax_error::CommandSyntaxError;
use crate::errors::error_types::CommandErrorType;
use crate::snbt::SnbtParser;
use crate::string_reader::StringReader;
use crate::suggestion::suggestions::{Suggestions, SuggestionsBuilder};

pub const ERROR_INVALID_COMPONENT: CommandErrorType<1> = CommandErrorType::new(
    translation::java::ARGUMENT_COMPONENT_INVALID,
    translation::java::ARGUMENT_COMPONENT_INVALID,
);

/// Parses a text component from SNBT.
#[derive(Clone, Copy)]
pub struct ComponentArgumentType;

impl<S: crate::source::CommandSource> ArgumentType<S> for ComponentArgumentType {
    type Item = TextComponent;

    fn parse(&self, reader: &mut StringReader) -> Result<Self::Item, CommandSyntaxError> {
        let start = reader.cursor();
        let tag = SnbtParser::parse_for_commands(reader)?;
        TextComponent::try_from_nbt(&tag).ok_or_else(|| {
            let text = reader.string()[start..reader.cursor()].to_owned();
            reader.set_cursor(start);
            ERROR_INVALID_COMPONENT.create(reader, TextComponent::text(text))
        })
    }

    fn client_side_parser(&'_ self) -> JavaClientArgumentType {
        JavaClientArgumentType::Component
    }

    fn list_suggestions(
        &self,
        _context: &CommandContext<S>,
        builder: SuggestionsBuilder,
    ) -> Suggestions {
        SnbtParser::parse_for_suggestions(builder)
    }

    fn examples(&self) -> Vec<String> {
        examples!(
            "\"hello world\"",
            "'hello world'",
            "\"\"",
            "{text:\"hello world\"}",
            "[\"\"]"
        )
    }
}

impl ComponentArgumentType {
    pub fn get<S: crate::source::CommandSource>(
        context: &CommandContext<S>,
        name: &str,
    ) -> Result<TextComponent, CommandSyntaxError> {
        context.get_argument::<TextComponent>(name).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::DummySource;

    fn parse(input: &str) -> Result<serde_json::Value, CommandSyntaxError> {
        let mut reader = StringReader::new(input);
        let text = ArgumentType::<DummySource>::parse(&ComponentArgumentType, &mut reader)?;
        assert_eq!(reader.remaining_part(), "", "{input}");
        Ok(serde_json::to_value(text).unwrap())
    }

    #[test]
    fn texts_from_tutorials_parse_in_both_notations() {
        for (written, json) in [
            (r#""Hello""#, r#"{"text":"Hello"}"#),
            ("Hello", r#"{"text":"Hello"}"#),
            (
                "{text:'Hi',color:gold,bold:true}",
                r#"{"text":"Hi","color":"gold","bold":true}"#,
            ),
            (
                r#"{"text":"Hi","italic":false}"#,
                r#"{"text":"Hi","italic":false}"#,
            ),
            (
                r##"["",{"text":"[Shop]","color":"#ff8800"}," open"]"##,
                r##"{"text":"","extra":[{"text":"[Shop]","color":"#FF8800"},{"text":" open"}]}"##,
            ),
            (
                "{text:Click,click_event:{action:run_command,command:'/spawn'},hover_event:{action:show_text,value:Go}}",
                r#"{"text":"Click","click_event":{"action":"run_command","command":"/spawn"},"hover_event":{"action":"show_text","value":[{"text":"Go"}]}}"#,
            ),
            (
                "{keybind:'key.jump',underlined:1b}",
                r#"{"keybind":"key.jump","underlined":true}"#,
            ),
            (
                "{translate:'block.minecraft.stone',with:[a,{text:b}]}",
                r#"{"translate":"block.minecraft.stone","with":[{"text":"a"},{"text":"b"}]}"#,
            ),
            (
                "{score:{name:'*',objective:kills},color:red}",
                r#"{"score":{"name":"*","objective":"kills"},"color":"red"}"#,
            ),
            (r#"{"selector":"@a"}"#, r#"{"selector":"@a"}"#),
        ] {
            let expected: serde_json::Value = serde_json::from_str(json).unwrap();
            assert_eq!(parse(written).ok(), Some(expected), "{written}");
        }
        for broken in ["{text:", "{color:red}", "[]", "5"] {
            assert!(parse(broken).is_err(), "{broken}");
        }
    }
}
