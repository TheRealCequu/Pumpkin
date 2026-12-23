//! What `/phynix` shows: a dialog for Java players, and the same as text for everybody else.

use pumpkin_data::packet::CURRENT_MC_VERSION;
use pumpkin_nbt::{compound::NbtCompound, tag::NbtTag};
use pumpkin_protocol::IdOr;
use pumpkin_protocol::java::client::dialog::DialogNBT;
use pumpkin_protocol::java::client::play::{CPlayClearDialog, CPlayShowDialog};
use pumpkin_util::text::{TextComponent, color::NamedColor, flame::SPARK};

use super::menu;
use crate::command::CommandSender;
use crate::command::context::command_source::{CommandSource, Origin};
use crate::entity::player::Player;

const BODY_WIDTH: i32 = 400;
const BUTTON_WIDTH: i32 = 190;
const INPUT_WIDTH: i32 = 300;
const INPUT_HEIGHT: i32 = 60;
/// The least a text field takes. The game's own default is 32.
const INPUT_LENGTH: i32 = 4096;

#[derive(Default)]
pub struct Page {
    title: String,
    lines: Vec<TextComponent>,
    buttons: Vec<Button>,
    inputs: Vec<Input>,
}

struct Button {
    label: String,
    hint: String,
    /// The command to run, without `/phynix`.
    command: String,
    kind: ButtonKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonKind {
    Everywhere,
    /// There is no use for it in a text.
    Menu,
    /// Only in a text, for what the menu has a field for.
    Text,
    /// Sends what is in the fields along.
    Submit,
    /// The same, without a use in a text.
    Save,
}

/// A field of the form.
pub struct Input {
    /// What it is for: the path of a setting, or [`menu::ARGUMENT`].
    pub name: String,
    pub label: String,
    pub field: Field,
    /// The value before anybody typed something.
    pub shown: String,
}

pub enum Field {
    Switch(bool),
    Text {
        value: String,
        multiline: bool,
    },
    /// Names, and the one in use.
    Choice {
        names: Vec<String>,
        value: String,
    },
}

impl Page {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Self::default()
        }
    }

    pub fn line(mut self, line: TextComponent) -> Self {
        self.lines.push(line);
        self
    }

    pub fn text(self, text: impl Into<String>) -> Self {
        self.line(TextComponent::text(text.into()))
    }

    /// `Name: value`.
    pub fn fact(self, name: &str, value: impl Into<String>) -> Self {
        self.line(fact(name, value))
    }

    pub fn button(
        self,
        label: impl Into<String>,
        hint: impl Into<String>,
        command: impl Into<String>,
    ) -> Self {
        self.add(label, hint, command, ButtonKind::Everywhere)
    }

    /// A way back to another page.
    pub fn back(self, command: impl Into<String>) -> Self {
        self.add("Back", "", command, ButtonKind::Menu)
    }

    /// A button that runs the command with what is in the fields.
    pub fn submit(self, label: &str, hint: impl Into<String>, command: impl Into<String>) -> Self {
        self.add(label, hint, command, ButtonKind::Submit)
    }

    /// The button that sends the form.
    pub fn save(self, command: impl Into<String>) -> Self {
        self.add("Save", "", command, ButtonKind::Save)
    }

    /// A command that only a text shows.
    pub fn hint(self, hint: &str, command: impl Into<String>) -> Self {
        self.add("", hint, command, ButtonKind::Text)
    }

    pub fn input(mut self, input: Input) -> Self {
        self.inputs.push(input);
        self
    }

    /// The only field of a page. What is in it becomes the end of the command.
    pub fn argument(self, label: &str) -> Self {
        self.input(Input {
            name: menu::ARGUMENT.to_string(),
            label: label.to_string(),
            field: Field::Text {
                value: String::new(),
                multiline: false,
            },
            shown: String::new(),
        })
    }

    fn add(
        mut self,
        label: impl Into<String>,
        hint: impl Into<String>,
        command: impl Into<String>,
        kind: ButtonKind,
    ) -> Self {
        self.buttons.push(Button {
            label: label.into(),
            hint: hint.into(),
            command: command.into(),
            kind,
        });
        self
    }

    pub fn show(self, source: &CommandSource) {
        if let CommandSender::Player(player) = &source.output
            && is_menu(source)
        {
            let dialog = self.into_dialog(player);
            let packet = CPlayShowDialog::new(IdOr::Value(DialogNBT::from_nbt(&dialog)));
            player.try_send_client_packet(&packet);
        } else {
            source.send_message(self.into_text());
        }
    }

    fn into_text(self) -> TextComponent {
        let mut text = value(self.title);
        for line in self.lines {
            text = text.add_text("\n").add_child(line);
        }
        for button in self.buttons {
            let command = match button.kind {
                ButtonKind::Everywhere | ButtonKind::Text => format!("/phynix {}", button.command),
                ButtonKind::Submit => format!("/phynix {} ...", button.command),
                ButtonKind::Menu | ButtonKind::Save => continue,
            };
            let hint = if button.hint.is_empty() {
                button.label
            } else {
                button.hint
            };
            text = text
                .add_text("\n")
                .add_child(value(command))
                .add_text(format!("  {hint}"));
        }
        text
    }

    fn into_dialog(self, player: &Player) -> NbtCompound {
        let mut dialog = NbtCompound::new();
        dialog.put_string("type", "minecraft:multi_action".to_string());
        dialog.put("title", paint(TextComponent::text(self.title)));
        let body = self.lines.into_iter().map(|line| {
            let mut message = NbtCompound::new();
            message.put_string("type", "minecraft:plain_message".to_string());
            message.put("contents", paint(player.server_text(line)));
            message.put_int("width", BODY_WIDTH);
            NbtTag::Compound(message)
        });
        dialog.put_list("body", body.collect());
        let mut fields = NbtCompound::new();
        for (number, input) in self.inputs.iter().enumerate() {
            fields.put_compound(&field_key(number), input.shown());
        }
        let inputs = self.inputs.into_iter().enumerate();
        dialog.put_list(
            "inputs",
            inputs
                .map(|(number, input)| input.into_nbt(number))
                .collect(),
        );
        let shown = |button: &Button| button.kind != ButtonKind::Text;
        let buttons = self.buttons.into_iter().filter(shown).map(|button| {
            let mut payload = menu::payload(player, &button.command);
            if button.kind == ButtonKind::Save {
                payload.put_compound(menu::FIELDS, fields.clone());
            }
            let mut action = NbtCompound::new();
            if matches!(button.kind, ButtonKind::Submit | ButtonKind::Save) {
                action.put_string("type", "minecraft:dynamic/custom".to_string());
                action.put_compound("additions", payload);
            } else {
                action.put_string("type", "minecraft:custom".to_string());
                action.put_compound("payload", payload);
            }
            action.put_string("id", menu::ACTION.to_string());
            let mut tag = labelled(button.label);
            if !button.hint.is_empty() {
                tag.put("tooltip", paint(TextComponent::text(button.hint)));
            }
            tag.put_compound("action", action);
            NbtTag::Compound(tag)
        });
        dialog.put_list("actions", buttons.collect());
        dialog.put_int("columns", 2);
        // Escape does the same as this button. It must not lead to another page.
        dialog.put_compound("exit_action", labelled("Close".to_string()));
        // The page stays until the server sends the next one, so it never blocks the player.
        dialog.put_string("after_action", "none".to_string());
        dialog.put_bool("pause", false);
        dialog
    }
}

/// Whether the source gets a dialog and not a text.
pub fn is_menu(source: &CommandSource) -> bool {
    matches!(&source.output, CommandSender::Player(player) if player.client.java().is_some())
}

fn labelled(label: String) -> NbtCompound {
    let mut button = NbtCompound::new();
    button.put("label", paint(TextComponent::text(label)));
    button.put_int("width", BUTTON_WIDTH);
    button
}

/// The game only takes letters, digits and `_` here.
fn field_key(number: usize) -> String {
    format!("field_{number}")
}

impl Input {
    /// What the form says about itself when it comes back, so that only what was changed in it
    /// counts, and for the right setting.
    fn shown(&self) -> NbtCompound {
        let mut shown = NbtCompound::new();
        shown.put_string(menu::NAME, self.name.clone());
        shown.put_string(menu::VALUE, self.shown.clone());
        shown
    }

    fn into_nbt(self, number: usize) -> NbtTag {
        let mut input = NbtCompound::new();
        let key = if self.name == menu::ARGUMENT {
            self.name
        } else {
            field_key(number)
        };
        input.put_string("key", key);
        input.put("label", paint(TextComponent::text(self.label)));
        match self.field {
            Field::Switch(on) => {
                input.put_string("type", "minecraft:boolean".to_string());
                input.put_bool("initial", on);
            }
            Field::Text { value, multiline } => {
                input.put_string("type", "minecraft:text".to_string());
                input.put_int("width", INPUT_WIDTH);
                let length = i32::try_from(value.encode_utf16().count()).unwrap_or(i32::MAX);
                input.put_int("max_length", length.max(INPUT_LENGTH));
                input.put_string("initial", value);
                if multiline {
                    let mut lines = NbtCompound::new();
                    lines.put_int("height", INPUT_HEIGHT);
                    input.put_compound("multiline", lines);
                }
            }
            Field::Choice { names, value } => {
                input.put_string("type", "minecraft:single_option".to_string());
                input.put_int("width", INPUT_WIDTH);
                // The game sends the first one if none is marked, that would be a change.
                let other = (!names.contains(&value)).then(|| value.clone());
                let options = other.into_iter().chain(names).map(|name| {
                    let mut option = NbtCompound::new();
                    if name.is_empty() {
                        option.put("display", paint(TextComponent::text("not set")));
                    }
                    option.put_bool("initial", name == value);
                    option.put_string("id", name);
                    NbtTag::Compound(option)
                });
                input.put_list("options", options.collect());
            }
        }
        NbtTag::Compound(input)
    }
}

fn paint(text: TextComponent) -> NbtTag {
    text.flame().to_nbt_tag_for_version(&CURRENT_MC_VERSION)
}

/// Says how something went. In the menu it is a page with a way back.
pub fn tell(source: &CommandSource, text: TextComponent, back: &str) {
    if source.origin == Origin::Menu {
        Page::new("Phynix").line(text).back(back).show(source);
    } else {
        source.send_message(text);
    }
}

/// Like [`tell`] for something that didn't work.
pub fn fail(source: &CommandSource, text: impl Into<String>, back: &str) {
    let text = TextComponent::text(text.into());
    if source.origin == Origin::Menu {
        tell(source, text.embers(), back);
    } else {
        source.send_error(text);
    }
}

/// Closes the menu, so that the player sees the chat.
pub fn close(source: &CommandSource) {
    if source.origin == Origin::Menu
        && let CommandSender::Player(player) = &source.output
    {
        player.try_send_client_packet(&CPlayClearDialog::new());
    }
}

pub fn value(text: impl Into<String>) -> TextComponent {
    TextComponent::text(text.into()).color_rgb(SPARK)
}

pub fn fact(name: &str, text: impl Into<String>) -> TextComponent {
    TextComponent::text(format!("{name}: ")).add_child(value(text))
}

pub fn quiet(text: impl Into<String>) -> TextComponent {
    TextComponent::text(text.into()).color_named(NamedColor::Gray)
}
