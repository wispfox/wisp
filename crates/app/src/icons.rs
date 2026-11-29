//! Interface icons: Google's Material Symbols (Rounded), Apache 2.0, bundled
//! from `crates/app/icons` (see the README there). They're single-colour and
//! tinted with a theme colour when shown.

use std::sync::LazyLock;

use iced::widget::svg::{self, Handle};
use iced::widget::Svg;
use iced::{Color, Element};

use crate::app::Message;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Hash,
    Speaker,
    ChevronDown,
    ChevronRight,
    Mic,
    Headphones,
    Gear,
    Smile,
    PlusCircle,
    Chat,
}

const ALL: [(Icon, &[u8]); 10] = [
    (Icon::Hash, include_bytes!("../icons/hash.svg")),
    (Icon::Speaker, include_bytes!("../icons/speaker.svg")),
    (
        Icon::ChevronDown,
        include_bytes!("../icons/chevron-down.svg"),
    ),
    (
        Icon::ChevronRight,
        include_bytes!("../icons/chevron-right.svg"),
    ),
    (Icon::Mic, include_bytes!("../icons/mic.svg")),
    (Icon::Headphones, include_bytes!("../icons/headphones.svg")),
    (Icon::Gear, include_bytes!("../icons/settings.svg")),
    (Icon::Smile, include_bytes!("../icons/smile.svg")),
    (Icon::PlusCircle, include_bytes!("../icons/add-circle.svg")),
    (Icon::Chat, include_bytes!("../icons/chat.svg")),
];

/// Built once; iced caches the rasterised icon per handle.
static HANDLES: LazyLock<Vec<(Icon, Handle)>> = LazyLock::new(|| {
    ALL.iter()
        .map(|&(icon, bytes)| (icon, Handle::from_memory(bytes)))
        .collect()
});

fn handle(icon: Icon) -> Handle {
    HANDLES
        .iter()
        .find(|(i, _)| *i == icon)
        .map(|(_, handle)| handle.clone())
        // Every icon is in ALL, which the test below checks.
        .expect("every icon is bundled")
}

pub fn icon<'a>(icon: Icon, size: f32, color: Color) -> Element<'a, Message> {
    Svg::new(handle(icon))
        .width(size)
        .height(size)
        .style(move |_, _| svg::Style { color: Some(color) })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_bundled_and_plain() {
        for (icon, bytes) in ALL {
            let svg = std::str::from_utf8(bytes).unwrap();
            assert!(
                svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"),
                "{icon:?}"
            );
            assert!(!svg.contains("script"), "{icon:?}");
            let _ = handle(icon);
        }
    }
}
