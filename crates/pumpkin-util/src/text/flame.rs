//! The colours of everything the server itself says. In `MiniMessage` the gradient is
//! `<gradient:#ffb31a:#ff6a00:#f0210f>`.

use super::{
    TextComponent, TextComponentBase, TextContent,
    color::{Color, RGBColor},
    hover::HoverEvent,
};
use crate::translation::{Locale, get_translation};

const FLAME: [RGBColor; 3] = [
    RGBColor::new(255, 179, 26),
    RGBColor::new(255, 106, 0),
    RGBColor::new(240, 33, 15),
];
const EMBERS: [RGBColor; 2] = [RGBColor::new(255, 90, 31), RGBColor::new(212, 16, 26)];

/// For values that stand out from the text around them.
pub const SPARK: RGBColor = RGBColor::new(255, 224, 138);
/// For values that need attention.
pub const BLAZE: RGBColor = RGBColor::new(255, 145, 20);
/// For values that are too high.
pub const INFERNO: RGBColor = RGBColor::new(255, 42, 18);

/// More colours than this in one line can't be told apart.
const STEPS: usize = 48;

impl TextComponent {
    /// Paints every line from orange to red. RGB colours stay, named ones don't.
    #[must_use]
    pub fn flame(self) -> Self {
        self.paint(&FLAME)
    }

    /// Like [`Self::flame`] for errors: only the red end.
    #[must_use]
    pub fn embers(self) -> Self {
        self.paint(&EMBERS)
    }

    /// [`Self::flame`] for text that may come from a plugin or an admin: colours of its own stay.
    #[must_use]
    pub fn flame_if_plain(self) -> Self {
        if self.0.is_colored() {
            self
        } else {
            self.flame()
        }
    }

    fn paint(self, colors: &[RGBColor]) -> Self {
        let mut component = self.0.to_translated();
        Painter::paint_all(&mut component, colors);
        Self(component)
    }

    /// Puts in the English text for everything the client would translate, because a gradient
    /// can't go through text only the client knows.
    #[must_use]
    pub fn in_english(self) -> Self {
        Self(self.0.in_english())
    }
}

impl TextComponentBase {
    fn is_colored(&self) -> bool {
        let args: &[Self] = match &*self.content {
            TextContent::Text { text } if text.contains('§') => return true,
            TextContent::Translate { with, .. } | TextContent::Custom { with, .. } => with,
            _ => &[],
        };
        self.style.color.is_some() || args.iter().chain(&self.extra).any(Self::is_colored)
    }

    fn in_english(mut self) -> Self {
        let mut parts = Vec::new();
        match *self.content {
            TextContent::Translate {
                translate,
                bedrock_translate,
                with,
                fallback,
            } => {
                let with: Vec<_> = with.into_iter().map(Self::in_english).collect();
                let key = format!("minecraft:{translate}").to_lowercase();
                let english = get_translation(&key, Locale::EnUs);
                *self.content = if english == key {
                    TextContent::Translate {
                        translate,
                        bedrock_translate,
                        with,
                        fallback,
                    }
                } else {
                    let (text, slices) = Self::split_translation(&english, with);
                    parts = slices;
                    TextContent::Text { text: text.into() }
                };
            }
            content => *self.content = content,
        }
        parts.extend(self.extra.into_iter().map(Self::in_english));
        self.extra = parts;
        self
    }
}

struct Painter<'a> {
    colors: &'a [RGBColor],
    /// Characters in each line.
    lines: Vec<usize>,
    line: usize,
    column: usize,
}

impl Painter<'_> {
    fn paint_all(component: &mut TextComponentBase, colors: &[RGBColor]) {
        let mut painter = Painter {
            colors,
            lines: vec![0],
            line: 0,
            column: 0,
        };
        painter.measure(component);
        painter.paint(component, false);
    }

    fn measure(&mut self, component: &TextComponentBase) {
        match &*component.content {
            TextContent::Text { text } => {
                for character in text.chars() {
                    if character == '\n' {
                        self.lines.push(0);
                    } else if let Some(length) = self.lines.last_mut() {
                        *length += 1;
                    }
                }
            }
            TextContent::Translate { with, .. } => with.iter().for_each(|arg| self.measure(arg)),
            _ => {}
        }
        component.extra.iter().for_each(|part| self.measure(part));
    }

    /// `keep` tells that an RGB colour is inherited.
    fn paint(&mut self, component: &mut TextComponentBase, keep: bool) {
        let keep = match component.style.color {
            Some(Color::Rgb(_)) => true,
            Some(_) => false,
            None => keep,
        };
        if !keep {
            component.style.color = None;
        }
        if let Some(HoverEvent::ShowText { value }) = &mut component.style.hover_event {
            for text in value {
                Self::paint_all(text, self.colors);
            }
        }
        let mut pieces = Vec::new();
        match &mut *component.content {
            TextContent::Text { text } => {
                let painted = self.pieces(text);
                if !keep {
                    *text = "".into();
                    pieces = painted;
                }
            }
            content => {
                if !keep {
                    component.style.color = Some(Color::Rgb(self.color()));
                }
                if let TextContent::Translate { with, .. } = content {
                    for arg in with.iter_mut() {
                        self.paint(arg, keep);
                    }
                }
            }
        }
        for part in &mut component.extra {
            self.paint(part, keep);
        }
        component.extra.splice(0..0, pieces);
    }

    fn color(&self) -> RGBColor {
        let last = self.lines.get(self.line).copied().unwrap_or(0).max(2) - 1;
        RGBColor::blend(self.colors, self.column as f32 / last as f32)
    }

    /// Moves past `text` and returns it cut into pieces of one colour.
    fn pieces(&mut self, text: &str) -> Vec<TextComponentBase> {
        let mut pieces = Vec::new();
        let mut piece = String::new();
        let mut color = self.color();
        for character in text.chars() {
            let length = self.lines.get(self.line).copied().unwrap_or(0);
            if self.column.is_multiple_of(length.div_ceil(STEPS).max(1)) {
                if !piece.is_empty() {
                    let text = std::mem::take(&mut piece);
                    pieces.push(TextComponent::text(text).color_rgb(color).0);
                }
                color = self.color();
            }
            piece.push(character);
            if character == '\n' {
                self.line += 1;
                self.column = 0;
            } else {
                self.column += 1;
            }
        }
        if !piece.is_empty() {
            pieces.push(TextComponent::text(piece).color_rgb(color).0);
        }
        pieces
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::color::NamedColor;

    /// The visible text with the colour of each character.
    fn colors(component: &TextComponentBase, inherited: Option<Color>) -> Vec<(char, Color)> {
        let color = component.style.color.or(inherited);
        let mut found = Vec::new();
        match &*component.content {
            TextContent::Text { text } => {
                found.extend(text.chars().map(|character| (character, color.unwrap())));
            }
            TextContent::Translate { with, .. } => {
                found.push(('%', color.unwrap()));
                found.extend(with.iter().flat_map(|arg| colors(arg, color)));
            }
            _ => {}
        }
        found.extend(component.extra.iter().flat_map(|part| colors(part, color)));
        found
    }

    #[test]
    fn a_flame_goes_through_every_line_and_keeps_rgb_colors() {
        let value = TextComponent::text("20").color_rgb(SPARK);
        let text = TextComponent::text("TPS: ")
            .color_named(NamedColor::Green)
            .add_child(value)
            .add_child(TextComponent::text(" now\nab").color_named(NamedColor::Blue));
        let painted = text.flame();
        let found = colors(&painted.0, None);
        let line: String = found.iter().map(|(character, _)| character).collect();
        assert_eq!(line, "TPS: 20 now\nab");
        assert_eq!(found[0].1, Color::Rgb(FLAME[0]));
        assert_eq!(found[5].1, Color::Rgb(SPARK));
        assert_eq!(found[10].1, Color::Rgb(FLAME[2]));
        assert_eq!(found[12].1, Color::Rgb(FLAME[0]));
        assert_eq!(found[13].1, Color::Rgb(FLAME[2]));
        // Painting twice changes nothing
        assert_eq!(colors(&painted.embers().0, None), found);
    }

    #[test]
    fn translations_stay_translations_unless_the_client_is_english() {
        let name = TextComponent::text("Steve").color_named(NamedColor::White);
        #[allow(deprecated)]
        let joined = TextComponent::translate("multiplayer.player.joined", [name]);
        let painted = joined.clone().flame();
        assert!(matches!(*painted.0.content, TextContent::Translate { .. }));
        let found = colors(&painted.0, None);
        assert_eq!(found[0], ('%', Color::Rgb(FLAME[0])));
        assert_eq!(found[5], ('e', Color::Rgb(FLAME[2])));

        let found = colors(&joined.in_english().flame().0, None);
        let line: String = found.iter().map(|(character, _)| character).collect();
        assert_eq!(line, "Steve joined the game");
        assert_eq!(found[0].1, Color::Rgb(FLAME[0]));
        assert_eq!(found[20].1, Color::Rgb(FLAME[2]));
    }

    #[test]
    fn a_long_line_has_a_limited_number_of_pieces() {
        let painted = TextComponent::text("x".repeat(10_000)).flame();
        assert!(painted.0.extra.len() <= STEPS);
        assert_eq!(painted.get_text(), "x".repeat(10_000));
    }
}
