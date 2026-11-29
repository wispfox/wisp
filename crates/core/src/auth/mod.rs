//! Logging in: QR code ([`remote`]) or a pasted token ([`Token::new`]).

pub mod captcha;
pub mod remote;
pub mod storage;

use std::fmt;

/// A Discord user token.
///
/// `Debug` never prints the value, so a token can't leak through logs or
/// error messages by accident. Use [`Token::expose`] only where the raw value
/// is actually sent to Discord.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    /// Wraps a token, trimming whitespace and surrounding quotes (both
    /// commonly sneak in when copying it from browser dev tools).
    pub fn new(raw: impl AsRef<str>) -> Self {
        Self(raw.as_ref().trim().trim_matches('"').to_owned())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_is_redacted() {
        let token = Token::new("secret");
        assert!(!format!("{token:?}").contains("secret"));
    }

    #[test]
    fn trims_pasted_quotes() {
        assert_eq!(Token::new("  \"abc\"\n").expose(), "abc");
    }
}
