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

/// Discord's names for some emoji differ from the GitHub list the `emojis`
/// crate uses. These map Discord's name to GitHub's.
const DISCORD_NAMES: &[(&str, &str)] = &[
    ("slight_smile", "slightly_smiling_face"),
    ("slight_frown", "slightly_frowning_face"),
    ("upside_down", "upside_down_face"),
    ("hugging", "hugs"),
    ("nerd", "nerd_face"),
    ("zipper_mouth", "zipper_mouth_face"),
    ("money_mouth", "money_mouth_face"),
    ("head_bandage", "face_with_head_bandage"),
    ("thermometer_face", "face_with_thermometer"),
    ("cowboy", "cowboy_hat_face"),
    ("skull_crossbones", "skull_and_crossbones"),
];

/// The emoji for a shortcode name (without colons), like `sob`.
pub fn from_shortcode(name: &str) -> Option<&'static str> {
    let name = DISCORD_NAMES
        .iter()
        .find(|(discord, _)| *discord == name)
        .map_or(name, |(_, github)| github);
    emojis::get_by_shortcode(name).map(|emoji| emoji.as_str())
}

/// Replaces `:name:` shortcodes with emoji, the way Discord's client does
/// before sending. `custom` gets the first say, for server emoji the user may
/// use, and should return their `<:name:id>` markup. Code, links, existing
/// `<...>` markup and `\:escaped:` text are left alone, as are unknown names.
pub fn expand_shortcodes(text: &str, custom: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if let Some(len) = literal_len(rest) {
            out.push_str(&rest[..len]);
            rest = &rest[len..];
            continue;
        }
        if c == '\\' {
            let escaped = rest[1..].chars().next().map_or(0, char::len_utf8);
            out.push_str(&rest[..1 + escaped]);
            rest = &rest[1 + escaped..];
            continue;
        }
        if c == ':' {
            if let Some(end) = rest[1..].find(':') {
                let name = &rest[1..1 + end];
                if is_shortcode_name(name) {
                    let replacement =
                        custom(name).or_else(|| from_shortcode(name).map(str::to_owned));
                    if let Some(replacement) = replacement {
                        out.push_str(&replacement);
                        rest = &rest[end + 2..];
                        continue;
                    }
                }
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

fn is_shortcode_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'+')
}

/// How much of `rest` must be copied as it is: a code block, inline code, a
/// link, or `<...>` markup like mentions and custom emoji.
fn literal_len(rest: &str) -> Option<usize> {
    if let Some(body) = rest.strip_prefix("```") {
        return Some(body.find("```").map_or(rest.len(), |end| end + 6));
    }
    if let Some(body) = rest.strip_prefix("``") {
        return body.find("``").map(|end| end + 4);
    }
    if let Some(body) = rest.strip_prefix('`') {
        return body.find('`').map(|end| end + 2);
    }
    if rest.starts_with("https://") || rest.starts_with("http://") {
        return Some(rest.find(char::is_whitespace).unwrap_or(rest.len()));
    }
    if rest.starts_with('<') {
        // Byte search, not a slice at 128, which could fail inside a
        // multi-byte character and let the `:name:` inside get expanded (#8).
        let end = rest.bytes().take(128).position(|b| b == b'>')?;
        let inner = &rest[1..end];
        return (!inner.is_empty() && !inner.contains(char::is_whitespace)).then_some(end + 1);
    }
    None
}

pub use emojis::Group;

/// An emoji and the shortcode name to show for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub emoji: &'static str,
    pub name: &'static str,
}

/// The emoji in a group, in Unicode's order, for browsing.
pub fn group(group: Group) -> impl Iterator<Item = Entry> {
    group.emojis().filter_map(|emoji| {
        Some(Entry {
            emoji: emoji.as_str(),
            name: emoji.shortcode()?,
        })
    })
}

/// Emoji whose shortcode matches `query` (with or without colons), best
/// first: exact names, then names starting with it, then names containing
/// it, shorter names before longer ones.
pub fn search(query: &str, limit: usize) -> Vec<Entry> {
    let query = query.trim().trim_matches(':').to_ascii_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let rank = |name: &str| {
        if name == query {
            Some(0)
        } else if name.starts_with(&query) {
            Some(1)
        } else if name.contains(&query) {
            Some(2)
        } else {
            None
        }
    };

    let mut found: Vec<(u8, Entry)> = Vec::new();
    for emoji in emojis::iter() {
        let best = emoji
            .shortcodes()
            .filter_map(|name| Some((rank(name)?, name)))
            .min_by_key(|(rank, name)| (*rank, name.len()));
        if let Some((rank, name)) = best {
            found.push((
                rank,
                Entry {
                    emoji: emoji.as_str(),
                    name,
                },
            ));
        }
    }
    for (discord, github) in DISCORD_NAMES {
        if let (Some(rank), Some(emoji)) = (rank(discord), from_shortcode(github)) {
            found.push((
                rank,
                Entry {
                    emoji,
                    name: discord,
                },
            ));
        }
    }
    found.sort_by_key(|(rank, entry)| (*rank, entry.name.len(), entry.name));
    let mut seen = std::collections::HashSet::new();
    found
        .into_iter()
        .map(|(_, entry)| entry)
        .filter(|entry| seen.insert(entry.emoji))
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOB: &str = "\u{1F62D}";

    #[test]
    fn custom_emoji_markup_survives_long_non_ascii_text() {
        // Byte 128 used to land inside a character, so the markup wasn't
        // copied as-is and its `:sob:` got expanded (#8).
        let input = format!("<:sob:123> {}", "\u{e9}".repeat(100));
        assert_eq!(expand_shortcodes(&input, |_| None), input);
    }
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

    fn no_custom(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn shortcodes_become_emoji() {
        assert_eq!(from_shortcode("sob"), Some(SOB));
        assert_eq!(
            from_shortcode("slight_smile"),
            Some("\u{1F642}"),
            "Discord's name"
        );
        assert_eq!(from_shortcode("not_an_emoji"), None);

        assert_eq!(
            expand_shortcodes("crying :sob:", no_custom),
            format!("crying {SOB}")
        );
        assert_eq!(
            expand_shortcodes(":sob::sob:", no_custom),
            format!("{SOB}{SOB}")
        );
        assert_eq!(
            expand_shortcodes("at 10:30:sob:", no_custom),
            format!("at 10:30{SOB}")
        );
        assert_eq!(
            expand_shortcodes(":unknown: stays", no_custom),
            ":unknown: stays"
        );
    }

    #[test]
    fn code_links_and_markup_are_left_alone() {
        for text in [
            "`:sob:`",
            "``a :sob: b``",
            "```\nlet x = \":sob:\";\n```",
            "https://example.com/:sob:/x",
            "<:sob:123>",
            "<@123>",
            r"\:sob:",
            "unclosed `:sob:",
        ] {
            let expanded = expand_shortcodes(text, no_custom);
            if text == "unclosed `:sob:" {
                // A lone backtick isn't code, so this one does convert.
                assert_eq!(expanded, format!("unclosed `{SOB}"));
            } else {
                assert_eq!(expanded, text, "{text:?}");
            }
        }
    }

    #[test]
    fn custom_emoji_win_over_standard_ones() {
        let custom = |name: &str| (name == "sob").then(|| "<:sob:42>".to_owned());
        assert_eq!(
            expand_shortcodes(":sob: :joy:", custom),
            "<:sob:42> \u{1F602}"
        );
    }

    #[test]
    fn search_ranks_exact_then_prefix_then_contains() {
        let names =
            |query: &str| -> Vec<&str> { search(query, 50).iter().map(|e| e.name).collect() };
        assert_eq!(search("sob", 5)[0].emoji, SOB);
        assert_eq!(search(":sob:", 5)[0].emoji, SOB, "colons are ignored");
        let smile = names("smil");
        assert!(smile.iter().all(|n| n.contains("smil")));
        let first_contains = smile
            .iter()
            .position(|n| !n.starts_with("smil"))
            .unwrap_or(smile.len());
        assert!(smile[..first_contains]
            .iter()
            .all(|n| n.starts_with("smil")));
        assert!(
            names("slight_sm").contains(&"slight_smile"),
            "Discord names are searchable"
        );
        assert!(search("", 10).is_empty());
        assert_eq!(search("e", 7).len(), 7, "respects the limit");
    }

    #[test]
    fn groups_list_emoji_in_order() {
        let smileys: Vec<Entry> = group(Group::SmileysAndEmotion).collect();
        assert!(smileys.len() > 50);
        assert_eq!(smileys[0].name, "grinning");
    }

    #[test]
    fn odd_input_never_panics() {
        for text in [
            ":",
            "::",
            ":::",
            "\\",
            "\\\u{e9}",
            "`",
            "```",
            "<",
            "<>",
            ":\u{e9}:",
            "\u{e9}:sob:",
        ] {
            let _ = expand_shortcodes(text, no_custom);
        }
    }
}
