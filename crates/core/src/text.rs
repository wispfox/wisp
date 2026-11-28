//! Making text from Discord safe to display.

use std::borrow::Cow;

/// Removes control characters (keeping newlines and tabs) and bidirectional
/// overrides.
///
/// Text from Discord comes from other users. Control characters can be
/// terminal escape sequences, and bidi overrides can make text display in a
/// misleading order (`file\u{202E}gnp.exe` shows as `fileexe.png`). Returns
/// the input unchanged when there's nothing to remove.
pub fn clean(text: &str) -> Cow<'_, str> {
    if text.chars().all(is_safe) {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(text.chars().filter(|&c| is_safe(c)).collect())
    }
}

fn is_safe(c: char) -> bool {
    let control = c.is_control() && c != '\n' && c != '\t';
    let bidi = matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    !control && !bidi
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_terminal_escapes() {
        // Sets the terminal title, then writes to the clipboard (OSC 52).
        let evil = "hi\u{1b}]0;pwned\u{7}\u{1b}]52;c;ZXZpbA==\u{7} there";
        let safe = clean(evil);
        assert!(!safe.contains('\u{1b}') && !safe.contains('\u{7}'));
        assert!(safe.starts_with("hi") && safe.ends_with(" there"));
    }

    #[test]
    fn keeps_normal_text_borrowed() {
        let text = "a\nb\tc é 日本";
        assert!(matches!(clean(text), Cow::Borrowed(t) if t == text));
    }

    #[test]
    fn strips_c1_controls_and_bidi_overrides() {
        assert_eq!(clean("a\u{9b}31mb"), "a31mb");
        assert_eq!(clean("file\u{202E}gnp.exe"), "filegnp.exe");
    }
}
