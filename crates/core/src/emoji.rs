//! Unicode emoji: telling them apart from other text.

use unicode_segmentation::UnicodeSegmentation;

/// Whether one grapheme (what shows as a single character) is an emoji,
/// including skin tones, flags and joined emoji like families.
pub fn is_emoji(grapheme: &str) -> bool {
    // Plain digits, `#` and `*` are listed as emoji bases (for keycaps, a
    // digit followed by U+FE0F U+20E3) but on their own they're just text.
    let plain = grapheme
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '#' || c == '*');
    !plain && emojis::get(grapheme).is_some()
}

/// Splits `text` into its emoji if it has nothing else but whitespace.
pub fn only_emoji(text: &str) -> Option<Vec<&str>> {
    let mut found = Vec::new();
    for grapheme in text.graphemes(true) {
        if grapheme.trim().is_empty() {
            continue;
        }
        if !is_emoji(grapheme) {
            return None;
        }
        found.push(grapheme);
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOB: &str = "\u{1F62D}";
    const THUMBS_UP_MEDIUM: &str = "\u{1F44D}\u{1F3FD}";
    const FAMILY: &str = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";

    #[test]
    fn recognises_emoji() {
        let flag = "\u{1F1F3}\u{1F1F1}";
        let heart = "\u{2764}\u{FE0F}";
        let bare_heart = "\u{2764}";
        let keycap_one = "1\u{FE0F}\u{20E3}";
        for emoji in [
            SOB,
            THUMBS_UP_MEDIUM,
            FAMILY,
            flag,
            heart,
            bare_heart,
            keycap_one,
        ] {
            assert!(is_emoji(emoji), "{emoji:?}");
        }
        for text in ["a", "1", "#", "*", "\u{e9}", "\u{65E5}"] {
            assert!(!is_emoji(text), "{text:?}");
        }
    }

    #[test]
    fn only_emoji_messages() {
        assert_eq!(only_emoji(SOB), Some(vec![SOB]));
        let spaced = format!(" {SOB} {THUMBS_UP_MEDIUM}\n");
        assert_eq!(only_emoji(&spaced), Some(vec![SOB, THUMBS_UP_MEDIUM]));
        assert_eq!(
            only_emoji(FAMILY),
            Some(vec![FAMILY]),
            "one family, not three people"
        );
        assert_eq!(only_emoji(&format!("hi {SOB}")), None);
        assert_eq!(only_emoji("1"), None);
        assert_eq!(only_emoji(""), Some(vec![]));
    }
}
