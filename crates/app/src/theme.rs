//! Theme tokens and the widget styles built from them.
//!
//! Every colour and size in the UI comes from [`Tokens`], so a theme file can
//! restyle the whole app. The format is documented in `docs/themes.md`.

use std::io;
use std::path::{Path, PathBuf};

use iced::widget::{button, container, text_input};
use iced::{Background, Border, Color, Theme};
use serde::{Deserialize, Deserializer};

/// The theme format version this build understands.
pub const FORMAT: u32 = 1;

const DEFAULT_THEME: &str = include_str!("../themes/discord-dark.toml");

#[derive(Debug, Clone, Deserialize)]
pub struct Tokens {
    pub name: String,
    pub format: u32,
    pub colors: Colors,
    pub shape: Shape,
    pub text: TextSizes,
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
    pub fn builtin() -> Self {
        toml::from_str(DEFAULT_THEME).expect("the built-in theme is valid")
    }

    /// Loads `theme.toml` from the config folder if there is one. Returns the
    /// built-in theme plus a warning when the file can't be used.
    pub fn load() -> (Self, Option<String>) {
        let Some(path) = user_theme_path() else {
            return (Self::builtin(), None);
        };
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return (Self::builtin(), None)
            }
            Err(err) => {
                let warning = format!("couldn't read {}: {err}", path.display());
                return (Self::builtin(), Some(warning));
            }
        };
        match Self::parse(&raw) {
            Ok(tokens) => (tokens, None),
            Err(err) => (
                Self::builtin(),
                Some(format!("{} isn't a valid theme: {err}", path.display())),
            ),
        }
    }

    fn parse(raw: &str) -> Result<Self, String> {
        let tokens: Self = toml::from_str(raw).map_err(|e| e.to_string())?;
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

/// Sidebar entries and server icons: transparent until hovered or selected.
pub fn nav_button(
    colors: Colors,
    radius: f32,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let background = match (selected, status) {
            (true, _) => Some(colors.selected),
            (false, button::Status::Hovered | button::Status::Pressed) => Some(colors.hover),
            _ => None,
        };
        let text_color = if selected || matches!(status, button::Status::Hovered) {
            colors.text_strong
        } else {
            colors.text_muted
        };
        button::Style {
            background: background.map(Background::Color),
            text_color,
            border: Border::default().rounded(radius),
            ..button::Style::default()
        }
    }
}

/// Round server icons that turn into the accent colour when active.
pub fn server_button(
    colors: Colors,
    size: f32,
    radius: f32,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let active =
            selected || matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if active {
                colors.accent
            } else {
                colors.chat
            })),
            text_color: if active {
                colors.accent_text
            } else {
                colors.text
            },
            // Discord shows round icons that become rounded squares when active.
            border: Border::default().rounded(if active { radius * 2.0 } else { size / 2.0 }),
            ..button::Style::default()
        }
    }
}

pub fn primary_button(
    colors: Colors,
    radius: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let background = match status {
            button::Status::Disabled => colors.selected,
            button::Status::Hovered | button::Status::Pressed => darken(colors.accent, 0.1),
            button::Status::Active => colors.accent,
        };
        button::Style {
            background: Some(Background::Color(background)),
            text_color: colors.accent_text,
            border: Border::default().rounded(radius),
            ..button::Style::default()
        }
    }
}

pub fn link_button(colors: Colors) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| button::Style {
        background: None,
        text_color: match status {
            button::Status::Hovered | button::Status::Pressed => colors.text_strong,
            _ => colors.text_muted,
        },
        ..button::Style::default()
    }
}

pub fn input(
    colors: Colors,
    radius: f32,
) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, _| text_input::Style {
        background: Background::Color(colors.input),
        border: Border::default().rounded(radius),
        icon: colors.text_muted,
        placeholder: colors.text_muted,
        value: colors.text,
        selection: Color {
            a: 0.4,
            ..colors.accent
        },
    }
}

fn darken(color: Color, amount: f32) -> Color {
    Color {
        r: (color.r - amount).max(0.0),
        g: (color.g - amount).max(0.0),
        b: (color.b - amount).max(0.0),
        a: color.a,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_theme_parses() {
        let tokens = Tokens::builtin();
        assert_eq!(tokens.format, FORMAT);
        assert!(Tokens::parse(DEFAULT_THEME).is_ok());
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
            let theme = DEFAULT_THEME.replace("size = 15.0", &format!("size = {bad}"));
            let err = Tokens::parse(&theme).unwrap_err();
            assert!(err.contains("text.size"), "{bad}: {err}");
        }
        let wide = DEFAULT_THEME.replace("rail_width = 72.0", "rail_width = 5000.0");
        assert!(Tokens::parse(&wide)
            .unwrap_err()
            .contains("shape.rail_width"));
    }

    #[test]
    fn older_themes_without_new_tokens_still_load() {
        let old: String = DEFAULT_THEME
            .lines()
            .filter(|l| !l.starts_with("link") && !l.starts_with("mention"))
            .collect::<Vec<_>>()
            .join("\n");
        let tokens = Tokens::parse(&old).expect("format 1 themes from 0.3.0 must keep working");
        assert_eq!(tokens.colors.link, Tokens::builtin().colors.link);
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
