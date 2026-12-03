//! Theme tokens and the widget styles built from them.
//!
//! Every colour and size in the UI comes from [`Tokens`], so a theme file can
//! restyle the whole app. The format is documented in `docs/themes.md`.

use std::io;
use std::path::{Path, PathBuf};

use iced::widget::{button, container, text_input};
use iced::{Background, Border, Color, Font, Theme};
use serde::{Deserialize, Deserializer};

/// The theme format version this build understands.
pub const FORMAT: u32 = 1;

/// Roboto, Material's typeface, bundled so every platform renders the same.
/// It's a variable font, so one file covers every weight.
pub const FONT_BYTES: &[u8] = include_bytes!("../fonts/Roboto.ttf");
/// The interface font. Use this instead of `Font::DEFAULT`, which is the
/// system's sans-serif.
pub const FONT: Font = Font::with_name("Roboto");
/// [`FONT`] in bold.
pub const BOLD: Font = Font {
    weight: iced::font::Weight::Bold,
    ..FONT
};

const DEFAULT_THEME: &str = include_str!("../themes/material-dark.toml");
const DISCORD_THEME: &str = include_str!("../themes/discord-dark.toml");

#[derive(Debug, Clone, Deserialize)]
pub struct Tokens {
    pub name: String,
    pub format: u32,
    pub colors: Colors,
    pub shape: Shape,
    pub text: TextSizes,
    /// Optional, added after format 1: older themes get Material's layout.
    #[serde(default)]
    pub layout: Layout,
}

/// Which overall look the views follow: where things sit and their shapes.
/// Colours and sizes still come from the tokens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Variant {
    /// Material Design 3: a navigation rail and drawer, pills, chips.
    #[default]
    Material,
    /// As close to Discord's own client as we can get.
    Discord,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct Layout {
    #[serde(default)]
    pub variant: Variant,
}

/// Fixed sizes that differ between the two looks.
#[derive(Debug, Clone, Copy)]
pub struct Metrics {
    /// The bar above the messages.
    pub header_height: f32,
    /// The server or "Direct messages" title above the channel list.
    pub drawer_header: f32,
    /// A channel or DM row.
    pub drawer_item: f32,
    pub drawer_item_radius: f32,
    /// A category heading in the channel list.
    pub category_height: f32,
    /// Your name and buttons under the channel list.
    pub user_panel: f32,
    /// The message box.
    pub composer_height: f32,
    pub composer_radius: f32,
}

impl Variant {
    pub fn metrics(self) -> Metrics {
        match self {
            Self::Material => Metrics {
                header_height: 64.0,
                drawer_header: 56.0,
                drawer_item: 48.0,
                drawer_item_radius: 24.0,
                category_height: 40.0,
                user_panel: 64.0,
                composer_height: 56.0,
                composer_radius: 28.0,
            },
            Self::Discord => Metrics {
                header_height: 48.0,
                drawer_header: 48.0,
                drawer_item: 34.0,
                drawer_item_radius: 4.0,
                category_height: 28.0,
                user_panel: 52.0,
                composer_height: 44.0,
                composer_radius: 8.0,
            },
        }
    }

    /// The built-in theme for this look.
    fn builtin_theme(self) -> &'static str {
        match self {
            Self::Material => DEFAULT_THEME,
            Self::Discord => DISCORD_THEME,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Colors {
    #[serde(deserialize_with = "hex")]
    pub rail: Color,
    #[serde(deserialize_with = "hex")]
    pub sidebar: Color,
    #[serde(deserialize_with = "hex")]
    pub user_panel: Color,
    #[serde(deserialize_with = "hex")]
    pub chat: Color,
    #[serde(deserialize_with = "hex")]
    pub input: Color,
    #[serde(deserialize_with = "hex")]
    pub hover: Color,
    #[serde(deserialize_with = "hex")]
    pub selected: Color,
    #[serde(deserialize_with = "hex")]
    pub text: Color,
    #[serde(deserialize_with = "hex")]
    pub text_strong: Color,
    #[serde(deserialize_with = "hex")]
    pub text_muted: Color,
    #[serde(deserialize_with = "hex")]
    pub accent: Color,
    #[serde(deserialize_with = "hex")]
    pub accent_text: Color,
    #[serde(deserialize_with = "hex")]
    pub danger: Color,
    #[serde(deserialize_with = "hex")]
    pub warning: Color,
    #[serde(deserialize_with = "hex")]
    pub success: Color,
    #[serde(deserialize_with = "hex")]
    pub qr_cell: Color,
    #[serde(deserialize_with = "hex")]
    pub qr_background: Color,
    // Added after format 1 was released, so they're optional to keep older
    // theme files working.
    #[serde(deserialize_with = "hex", default = "defaults::link")]
    pub link: Color,
    #[serde(deserialize_with = "hex", default = "defaults::mention")]
    pub mention: Color,
    #[serde(deserialize_with = "hex", default = "defaults::mention_background")]
    pub mention_background: Color,
    /// Lines under headers and between panels.
    #[serde(deserialize_with = "hex", default = "defaults::divider")]
    pub divider: Color,
    /// Outlines of text fields and chips.
    #[serde(deserialize_with = "hex", default = "defaults::outline")]
    pub outline: Color,
    /// Behind the message under the mouse.
    #[serde(deserialize_with = "hex", default = "defaults::message_hover")]
    pub message_hover: Color,
    /// Not a colour: the layout variant, copied here after loading so the
    /// style functions (which only get `Colors`) can follow it.
    #[serde(skip)]
    pub variant: Variant,
}

mod defaults {
    use iced::Color;

    pub fn link() -> Color {
        Color::from_rgb8(0x00, 0xa8, 0xfc)
    }

    pub fn mention() -> Color {
        Color::from_rgb8(0xc9, 0xcd, 0xfb)
    }

    pub fn mention_background() -> Color {
        Color::from_rgba8(0x58, 0x65, 0xf2, 0.3)
    }

    pub fn divider() -> Color {
        Color::from_rgb8(0x1f, 0x20, 0x23)
    }

    pub fn outline() -> Color {
        Color::from_rgb8(0x93, 0x8f, 0x99)
    }

    pub fn message_hover() -> Color {
        Color::from_rgb8(0x2e, 0x30, 0x35)
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Shape {
    pub radius: f32,
    pub server_icon: f32,
    pub rail_width: f32,
    pub sidebar_width: f32,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct TextSizes {
    pub size: f32,
    pub small: f32,
    pub header: f32,
}

fn hex<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Color, D::Error> {
    let raw = String::deserialize(deserializer)?;
    parse_hex(&raw).ok_or_else(|| serde::de::Error::custom(format!("invalid colour {raw:?}")))
}

/// Parses `#rrggbb` or `#rrggbbaa`.
fn parse_hex(raw: &str) -> Option<Color> {
    let digits = raw.strip_prefix('#')?;
    if !digits.is_ascii() || !matches!(digits.len(), 6 | 8) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    let (r, g, b) = (byte(0)?, byte(2)?, byte(4)?);
    let a = if digits.len() == 8 { byte(6)? } else { 255 };
    Some(Color::from_rgba8(r, g, b, f32::from(a) / 255.0))
}

impl Tokens {
    /// The built-in theme for a look.
    pub fn builtin(variant: Variant) -> Self {
        Self::parse(variant.builtin_theme()).expect("the built-in themes are valid")
    }

    /// Loads `theme.toml` from the config folder if there is one, otherwise
    /// the built-in theme for `variant`. Returns a warning when the file
    /// can't be used.
    pub fn load(variant: Variant) -> (Self, Option<String>) {
        let Some(path) = user_theme_path() else {
            return (Self::builtin(variant), None);
        };
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return (Self::builtin(variant), None)
            }
            Err(err) => {
                let warning = format!("couldn't read {}: {err}", path.display());
                return (Self::builtin(variant), Some(warning));
            }
        };
        match Self::parse(&raw) {
            Ok(tokens) => (tokens, None),
            Err(err) => (
                Self::builtin(variant),
                Some(format!("{} isn't a valid theme: {err}", path.display())),
            ),
        }
    }

    /// Sizes for this theme's layout variant.
    pub fn metrics(&self) -> Metrics {
        self.layout.variant.metrics()
    }

    fn parse(raw: &str) -> Result<Self, String> {
        let mut tokens: Self = toml::from_str(raw).map_err(|e| e.to_string())?;
        tokens.colors.variant = tokens.layout.variant;
        if tokens.format != FORMAT {
            return Err(format!(
                "format {} isn't supported, this version reads format {FORMAT}",
                tokens.format
            ));
        }
        tokens.check_sizes()?;
        Ok(tokens)
    }

    /// TOML allows `nan` and `inf`, and nothing stops a size of 0 or 100000,
    /// any of which can break iced's layout. Reject them up front.
    fn check_sizes(&self) -> Result<(), String> {
        let s = &self.shape;
        let t = &self.text;
        let checks = [
            ("shape.radius", s.radius, 0.0, 64.0),
            ("shape.server_icon", s.server_icon, 16.0, 128.0),
            ("shape.rail_width", s.rail_width, 32.0, 200.0),
            ("shape.sidebar_width", s.sidebar_width, 120.0, 600.0),
            ("text.size", t.size, 8.0, 48.0),
            ("text.small", t.small, 8.0, 48.0),
            ("text.header", t.header, 8.0, 64.0),
        ];
        for (name, value, min, max) in checks {
            if !(min..=max).contains(&value) {
                return Err(format!(
                    "{name} is {value}, it has to be between {min} and {max}"
                ));
            }
        }
        Ok(())
    }

    /// The iced theme, so widgets we don't style ourselves still match.
    pub fn iced_theme(&self) -> Theme {
        let c = &self.colors;
        Theme::custom(
            self.name.clone(),
            iced::theme::Palette {
                background: c.chat,
                text: c.text,
                primary: c.accent,
                success: c.success,
                warning: c.warning,
                danger: c.danger,
            },
        )
    }
}

pub fn user_theme_path() -> Option<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "wisp")?;
    // The project was called Wispcord up to 0.3.1.
    if let Some(old) = directories::ProjectDirs::from("", "", "wispcord") {
        match migrate_config_dir(old.config_dir(), dirs.config_dir()) {
            Ok(true) => tracing::info!("moved the config folder from its old Wispcord location"),
            Ok(false) => {}
            Err(err) => tracing::warn!(%err, "couldn't move the old Wispcord config folder"),
        }
    }
    Some(dirs.config_dir().join("theme.toml"))
}

/// Moves the old config folder to the new location, once. Does nothing if
/// the new folder already exists or there's no old one. Returns whether it
/// moved anything.
fn migrate_config_dir(old: &Path, new: &Path) -> io::Result<bool> {
    if new.exists() || !old.is_dir() {
        return Ok(false);
    }
    if let Some(parent) = new.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(old, new)?;
    // On Windows the config folder sits inside a per-app folder
    // (`%APPDATA%\wispcord\config`). Remove that one too if it's now empty,
    // but never touch a parent that isn't ours (like `~/.config`).
    if let Some(parent) = old.parent() {
        if parent.file_name().is_some_and(|name| name == "wispcord") {
            let _ = std::fs::remove_dir(parent);
        }
    }
    Ok(true)
}

pub fn panel(background: Color, text: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(background)),
        text_color: Some(text),
        ..container::Style::default()
    }
}

pub fn rounded_panel(
    background: Color,
    text: Color,
    radius: f32,
) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(background)),
        text_color: Some(text),
        border: Border::default().rounded(radius),
        ..container::Style::default()
    }
}

/// A panel with square corners on the left, for sitting against a coloured
/// strip (embeds).
pub fn side_card(
    background: Color,
    text: Color,
    radius: f32,
) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(background)),
        text_color: Some(text),
        border: Border::default().rounded(iced::border::Radius {
            top_left: 0.0,
            top_right: radius,
            bottom_right: radius,
            bottom_left: 0.0,
        }),
        ..container::Style::default()
    }
}

/// Material's state layers: hovering and pressing put a translucent wash of
/// the content colour over whatever is underneath.
const HOVER_LAYER: f32 = 0.08;
const PRESS_LAYER: f32 = 0.12;
/// Material buttons are 40 px tall with fully rounded ends.
const PILL: f32 = 20.0;

/// `overlay` at `opacity` on top of `base` (or on its own over nothing).
fn layer(base: Option<Color>, overlay: Color, opacity: f32) -> Color {
    match base {
        Some(base) => Color {
            r: base.r + (overlay.r - base.r) * opacity,
            g: base.g + (overlay.g - base.g) * opacity,
            b: base.b + (overlay.b - base.b) * opacity,
            a: base.a,
        },
        None => Color {
            a: opacity,
            ..overlay
        },
    }
}

fn state_layer(base: Option<Color>, content: Color, status: button::Status) -> Option<Color> {
    match status {
        button::Status::Hovered => Some(layer(base, content, HOVER_LAYER)),
        button::Status::Pressed => Some(layer(base, content, PRESS_LAYER)),
        button::Status::Active | button::Status::Disabled => base,
    }
}

/// Navigation drawer items and similar lists: the active one gets the
/// secondary container, the rest only a state layer.
pub fn nav_button(
    colors: Colors,
    radius: f32,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let (base, content) = if selected {
            (Some(colors.selected), colors.text_strong)
        } else {
            (None, colors.text_muted)
        };
        // The theme's `hover` colour is the hover state for unselected items,
        // so themes can tune it; everything else uses computed state layers.
        let background = match (selected, status) {
            (false, button::Status::Hovered) => Some(colors.hover),
            (false, button::Status::Pressed) => {
                Some(layer(Some(colors.hover), content, HOVER_LAYER))
            }
            _ => state_layer(base, content, status),
        };
        button::Style {
            background: background.map(Background::Color),
            text_color: if selected || !matches!(status, button::Status::Active) {
                colors.text_strong
            } else {
                content
            },
            border: Border::default().rounded(radius),
            ..button::Style::default()
        }
    }
}

/// Navigation rail destinations for servers: a round avatar, which becomes
/// a rounded square on the secondary container when active.
pub fn server_button(
    colors: Colors,
    size: f32,
    radius: f32,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let active =
            selected || matches!(status, button::Status::Hovered | button::Status::Pressed);
        if colors.variant == Variant::Discord {
            // Discord fills the open or hovered server with its accent and
            // morphs it into a 16 px rounded square.
            let (background, content) = if active {
                (colors.accent, colors.accent_text)
            } else {
                (colors.chat, colors.text)
            };
            return button::Style {
                background: Some(Background::Color(background)),
                text_color: content,
                border: Border::default().rounded(if active { 16.0 } else { size / 2.0 }),
                ..button::Style::default()
            };
        }
        let (base, content) = if selected {
            (colors.selected, colors.text_strong)
        } else {
            (colors.user_panel, colors.text)
        };
        button::Style {
            background: state_layer(Some(base), content, status).map(Background::Color),
            text_color: content,
            border: Border::default().rounded(if active { radius + 4.0 } else { size / 2.0 }),
            ..button::Style::default()
        }
    }
}

/// Discord's server indicator: a bar on the left edge, rounded on the right.
pub fn edge_pill(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(color)),
        border: Border::default().rounded(iced::border::Radius {
            top_left: 0.0,
            top_right: 4.0,
            bottom_right: 4.0,
            bottom_left: 0.0,
        }),
        ..container::Style::default()
    }
}

/// Material's fully round corners, or Discord's small ones.
fn corners(colors: Colors, discord: f32) -> f32 {
    match colors.variant {
        Variant::Material => PILL,
        Variant::Discord => discord,
    }
}

/// Material's filled button.
pub fn primary_button(
    colors: Colors,
    _radius: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let (background, text_color) = match status {
            button::Status::Disabled => (
                Color {
                    a: 0.12,
                    ..colors.text
                },
                Color {
                    a: 0.38,
                    ..colors.text
                },
            ),
            _ => (
                state_layer(Some(colors.accent), colors.accent_text, status)
                    .unwrap_or(colors.accent),
                colors.accent_text,
            ),
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color,
            border: Border::default().rounded(corners(colors, 3.0)),
            ..button::Style::default()
        }
    }
}

/// Material's filled tonal button, for less important actions.
pub fn tonal_button(colors: Colors) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| button::Style {
        background: state_layer(Some(colors.selected), colors.text_strong, status)
            .map(Background::Color),
        text_color: colors.text_strong,
        border: Border::default().rounded(corners(colors, 3.0)),
        ..button::Style::default()
    }
}

/// Material's text button: primary-coloured text with a state layer.
pub fn link_button(colors: Colors) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| button::Style {
        background: state_layer(None, colors.accent, status).map(Background::Color),
        text_color: colors.accent,
        border: Border::default().rounded(corners(colors, 3.0)),
        ..button::Style::default()
    }
}

/// A button that's only text, muted until hovered, like Discord's category
/// headings.
pub fn quiet_button(colors: Colors) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| button::Style {
        background: None,
        text_color: match status {
            button::Status::Hovered | button::Status::Pressed => colors.text_strong,
            _ => colors.text_muted,
        },
        ..button::Style::default()
    }
}

/// Material's standard icon button: round, with a state layer, and the
/// secondary container when toggled on.
pub fn icon_button(colors: Colors, on: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let base = on.then_some(colors.selected);
        let content = if on {
            colors.text_strong
        } else {
            colors.text_muted
        };
        button::Style {
            background: state_layer(base, content, status).map(Background::Color),
            text_color: content,
            border: Border::default().rounded(corners(colors, 4.0)),
            ..button::Style::default()
        }
    }
}

/// A choice card in Settings: a panel that lights up on hover, with an
/// accent border when it's the picked one.
pub fn option_card(
    colors: Colors,
    selected: bool,
    radius: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if hovered {
                colors.hover
            } else {
                colors.user_panel
            })),
            text_color: colors.text,
            border: Border {
                color: if selected {
                    colors.accent
                } else {
                    Color::TRANSPARENT
                },
                width: 2.0,
                radius: radius.into(),
            },
            ..button::Style::default()
        }
    }
}

/// Material's filter chip, for reactions: outlined, or filled with the
/// secondary container when selected.
pub fn chip(colors: Colors, selected: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        if colors.variant == Variant::Discord {
            // Discord's reaction: a dark pill, tinted with an accent border
            // when it's yours.
            return container::Style {
                background: Some(Background::Color(if selected {
                    Color {
                        a: 0.15,
                        ..colors.accent
                    }
                } else {
                    colors.sidebar
                })),
                text_color: Some(if selected {
                    colors.text_strong
                } else {
                    colors.text_muted
                }),
                border: Border {
                    color: if selected {
                        colors.accent
                    } else {
                        Color::TRANSPARENT
                    },
                    width: 1.0,
                    radius: 8.0.into(),
                },
                ..container::Style::default()
            };
        }
        material_chip(colors, selected)
    }
}

fn material_chip(colors: Colors, selected: bool) -> container::Style {
    container::Style {
        background: selected.then_some(Background::Color(colors.selected)),
        text_color: Some(if selected {
            colors.text_strong
        } else {
            colors.text_muted
        }),
        border: Border {
            color: if selected {
                Color::TRANSPARENT
            } else {
                colors.divider
            },
            width: 1.0,
            radius: 8.0.into(),
        },
        ..container::Style::default()
    }
}

/// Material's plain tooltip (inverse colours) or Discord's (the darkest
/// surface with bright text).
pub fn tooltip(colors: Colors) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let (background, text) = match colors.variant {
            Variant::Material => (colors.text, colors.rail),
            Variant::Discord => (colors.rail, colors.text_strong),
        };
        container::Style {
            background: Some(Background::Color(background)),
            text_color: Some(text),
            border: Border::default().rounded(4.0),
            shadow: iced::Shadow {
                color: Color::from_rgba8(0, 0, 0, 0.3),
                offset: iced::Vector::new(0.0, 2.0),
                blur_radius: 6.0,
            },
            ..container::Style::default()
        }
    }
}

/// A raised surface (menus, dialogs, popups) with Material's soft shadow.
pub fn elevated(
    colors: Colors,
    background: Color,
    radius: f32,
) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(background)),
        text_color: Some(colors.text),
        border: Border::default().rounded(radius),
        shadow: iced::Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.3),
            offset: iced::Vector::new(0.0, 4.0),
            blur_radius: 12.0,
        },
        ..container::Style::default()
    }
}

/// Material's search bar: a pill on the highest surface, no outline.
pub fn search_bar(colors: Colors) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, _| text_input::Style {
        background: Background::Color(colors.input),
        border: Border::default().rounded(corners(colors, 4.0)),
        icon: colors.text_muted,
        placeholder: colors.text_muted,
        value: colors.text,
        selection: Color {
            a: 0.4,
            ..colors.accent
        },
    }
}

/// A text input with no box of its own, for inside a styled container.
pub fn bare_input(colors: Colors) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, _| text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        icon: colors.text_muted,
        placeholder: colors.text_muted,
        value: colors.text,
        selection: Color {
            a: 0.4,
            ..colors.accent
        },
    }
}

pub fn input(
    colors: Colors,
    radius: f32,
) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    // Material's outlined text field: a thin outline that turns primary and
    // thicker when focused.
    move |_, status| text_input::Style {
        background: Background::Color(colors.input),
        border: match status {
            text_input::Status::Focused { .. } => Border {
                color: colors.accent,
                width: 2.0,
                radius: radius.into(),
            },
            _ => Border {
                color: colors.outline,
                width: 1.0,
                radius: radius.into(),
            },
        },
        icon: colors.text_muted,
        placeholder: colors.text_muted,
        value: colors.text,
        selection: Color {
            a: 0.4,
            ..colors.accent
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_themes_match_their_layout() {
        for variant in [Variant::Material, Variant::Discord] {
            let tokens = Tokens::builtin(variant);
            assert_eq!(tokens.format, FORMAT);
            assert_eq!(tokens.layout.variant, variant);
            assert_eq!(tokens.colors.variant, variant, "copied for style functions");
        }
        assert_eq!(Tokens::builtin(Variant::Discord).name, "Discord Dark");
        assert!(
            Tokens::builtin(Variant::Discord).metrics().drawer_item
                < Tokens::builtin(Variant::Material).metrics().drawer_item
        );
    }

    #[test]
    fn themes_without_a_layout_get_material() {
        let old: String = DISCORD_THEME.split("[layout]").next().unwrap().to_owned();
        let tokens = Tokens::parse(&old).unwrap();
        assert_eq!(tokens.layout.variant, Variant::Material);
    }

    #[test]
    fn parses_hex_colours() {
        assert_eq!(parse_hex("#ff0000"), Some(Color::from_rgb8(255, 0, 0)));
        assert_eq!(parse_hex("#00000080").map(|c| c.a), Some(128.0 / 255.0));
        assert_eq!(parse_hex("ff0000"), None);
        assert_eq!(parse_hex("#ff00"), None);
        assert_eq!(parse_hex("#gg0000"), None);
        // Multi-byte input must not panic on slicing.
        assert_eq!(parse_hex("#ééé"), None);
    }

    #[test]
    fn rejects_unusable_sizes() {
        for bad in ["nan", "inf", "-1.0", "0.0", "100000.0"] {
            let theme = DEFAULT_THEME.replace("size = 16.0", &format!("size = {bad}"));
            let err = Tokens::parse(&theme).unwrap_err();
            assert!(err.contains("text.size"), "{bad}: {err}");
        }
        let wide = DEFAULT_THEME.replace("rail_width = 80.0", "rail_width = 5000.0");
        assert!(Tokens::parse(&wide)
            .unwrap_err()
            .contains("shape.rail_width"));
    }

    #[test]
    fn older_themes_without_new_tokens_still_load() {
        let optional = ["link", "mention", "divider", "outline", "message_hover"];
        let old: String = DEFAULT_THEME
            .lines()
            .filter(|l| !optional.iter().any(|token| l.starts_with(token)))
            .collect::<Vec<_>>()
            .join("\n");
        let tokens = Tokens::parse(&old).expect("format 1 themes from 0.3.0 must keep working");
        assert_eq!(tokens.colors.link, defaults::link());
        assert_eq!(tokens.colors.divider, defaults::divider());
        assert_eq!(tokens.colors.outline, defaults::outline());
        assert_eq!(tokens.colors.message_hover, defaults::message_hover());
    }

    fn scratch_dir(name: &str) -> PathBuf {
        let unique = format!(
            "wisp-test-{name}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        )
        .replace([':', ' ', '{', '}', ',', '.'], "_");
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn moves_the_old_config_folder_once() {
        let base = scratch_dir("migrate");
        let old = base.join("wispcord").join("config");
        let new = base.join("wisp").join("config");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("theme.toml"), "kept").unwrap();

        assert!(migrate_config_dir(&old, &new).unwrap());
        assert_eq!(
            std::fs::read_to_string(new.join("theme.toml")).unwrap(),
            "kept"
        );
        assert!(!old.exists());
        assert!(
            !base.join("wispcord").exists(),
            "empty old app folder is removed"
        );

        // A second run, or one where the new folder already exists, does nothing.
        std::fs::create_dir_all(&old).unwrap();
        assert!(!migrate_config_dir(&old, &new).unwrap());
        assert!(old.exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn migration_never_removes_a_foreign_parent() {
        let base = scratch_dir("foreign");
        let shared = base.join("dot-config");
        let old = shared.join("wispcord");
        let new = shared.join("wisp");
        std::fs::create_dir_all(&old).unwrap();

        assert!(migrate_config_dir(&old, &new).unwrap());
        assert!(shared.exists(), "a parent like ~/.config stays");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn rejects_other_formats() {
        let newer = DEFAULT_THEME.replace("format = 1", "format = 2");
        assert!(Tokens::parse(&newer).unwrap_err().contains("format 2"));
    }
}
