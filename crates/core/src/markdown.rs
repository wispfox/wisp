//! Discord's flavour of markdown.
//!
//! [`parse`] turns message text into blocks (paragraphs, headings, quotes,
//! code blocks) made of styled [`Span`]s, which a frontend can render
//! directly. The rules follow what Discord's client does, which differs from
//! CommonMark in places: `_` only italicises at word boundaries, `__` is
//! underline, `||` is a spoiler, and there are no images or tables.
//!
//! The input comes from other users, so the parser never panics, never
//! recurses deeper than a fixed limit, and treats anything it can't match as
//! plain text.

use crate::model::Id;

/// Nesting deeper than this is shown as plain text.
const MAX_DEPTH: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// Normal text. Line breaks are kept as `\n` inside spans.
    Text(Vec<Span>),
    /// `#`, `##` or `###` at the start of a line.
    Heading { level: u8, spans: Vec<Span> },
    /// `-#` at the start of a line: small, muted text.
    Subtext(Vec<Span>),
    /// `>` lines or everything after `>>>`. Quotes don't nest.
    Quote(Vec<Block>),
    /// A fenced code block. `lang` is the word after the opening fence.
    Code { lang: Option<String>, code: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    /// What to show. For mentions, emoji and timestamps this is the raw
    /// markup, for frontends that can't resolve the id.
    pub text: String,
    pub style: Style,
    pub kind: SpanKind,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub code: bool,
    /// Which spoiler in the message this belongs to, counting from 0, so a
    /// frontend can reveal them one at a time.
    pub spoiler: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpanKind {
    Text,
    /// A plain URL or a `[masked](link)`. For masked links `text` is the
    /// label, which can differ from where the link goes.
    Link {
        url: String,
        masked: bool,
    },
    User(Id),
    Role(Id),
    Channel(Id),
    Everyone,
    Here,
    Emoji {
        name: String,
        id: Id,
        animated: bool,
    },
    /// Seconds since the Unix epoch and Discord's style letter (`t`, `T`,
    /// `d`, `D`, `f`, `F` or `R`; `f` if none was given).
    Timestamp {
        unix: i64,
        style: char,
    },
}

/// The targets of links the reader can actually see in `blocks`: plain URLs
/// outside spoilers. A masked link's target is hidden behind its label, so
/// it isn't included.
pub fn visible_links(blocks: &[Block]) -> Vec<&str> {
    let mut links = Vec::new();
    let mut stack: Vec<&Block> = blocks.iter().collect();
    while let Some(block) = stack.pop() {
        let spans = match block {
            Block::Text(spans) | Block::Subtext(spans) | Block::Heading { spans, .. } => spans,
            Block::Quote(inner) => {
                stack.extend(inner);
                continue;
            }
            Block::Code { .. } => continue,
        };
        for span in spans {
            if let SpanKind::Link { url, masked: false } = &span.kind {
                if span.style.spoiler.is_none() {
                    links.push(url.as_str());
                }
            }
        }
    }
    links
}

pub fn parse(input: &str) -> Vec<Block> {
    let mut parser = Parser { spoilers: 0 };
    let mut blocks = Vec::new();
    for segment in split_code_blocks(input) {
        match segment {
            Segment::Code { lang, code } => blocks.push(Block::Code { lang, code }),
            Segment::Text(text) => parser.lines(text, true, &mut blocks),
        }
    }
    blocks
}

enum Segment<'a> {
    Text(&'a str),
    Code { lang: Option<String>, code: String },
}

/// Splits out ```fenced``` code blocks, which Discord allows anywhere, even
/// mid-line. An unclosed fence is plain text.
fn split_code_blocks(input: &str) -> Vec<Segment<'_>> {
    let mut segments = Vec::new();
    let mut rest = input;
    while let Some(open) = rest.find("```") {
        let after_open = &rest[open + 3..];
        let Some(close) = after_open.find("```") else {
            break;
        };
        let inner = &after_open[..close];
        if inner.trim().is_empty() {
            // "``````" isn't a code block in Discord either.
            break;
        }
        if open > 0 {
            segments.push(Segment::Text(&rest[..open]));
        }
        segments.push(code_segment(inner));
        rest = &after_open[close + 3..];
    }
    if !rest.is_empty() {
        segments.push(Segment::Text(rest));
    }
    segments
}

fn code_segment(inner: &str) -> Segment<'static> {
    let (lang, code) = match inner.split_once('\n') {
        Some((first, body))
            if !first.is_empty()
                && first
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-#._".contains(c)) =>
        {
            (Some(first.to_owned()), body)
        }
        _ => (None, inner),
    };
    let code = code.strip_prefix('\n').unwrap_or(code);
    let code = code.strip_suffix('\n').unwrap_or(code);
    Segment::Code {
        lang,
        code: code.to_owned(),
    }
}

struct Parser {
    spoilers: u16,
}

#[derive(Clone, Default)]
struct Context {
    style: Style,
    link: Option<String>,
}

impl Parser {
    /// Block-level parsing of text without code fences.
    fn lines(&mut self, text: &str, allow_quotes: bool, blocks: &mut Vec<Block>) {
        let mut paragraph = String::new();
        let mut quote: Vec<&str> = Vec::new();
        let mut lines = text.split('\n').peekable();

        while let Some(line) = lines.next() {
            if allow_quotes {
                if let Some(rest) = line.strip_prefix(">>> ") {
                    self.flush(&mut paragraph, blocks);
                    self.flush_quote(&mut quote, blocks);
                    let mut all = rest.to_owned();
                    for line in lines.by_ref() {
                        all.push('\n');
                        all.push_str(line);
                    }
                    let mut inner = Vec::new();
                    self.lines(&all, false, &mut inner);
                    blocks.push(Block::Quote(inner));
                    return;
                }
                if let Some(rest) = line
                    .strip_prefix("> ")
                    .or_else(|| (line == ">").then_some(""))
                {
                    self.flush(&mut paragraph, blocks);
                    quote.push(rest);
                    continue;
                }
                self.flush_quote(&mut quote, blocks);
            }

            if let Some((level, rest)) = heading(line) {
                self.flush(&mut paragraph, blocks);
                let spans = self.inline(rest);
                blocks.push(Block::Heading { level, spans });
            } else if let Some(rest) = line.strip_prefix("-# ") {
                self.flush(&mut paragraph, blocks);
                let spans = self.inline(rest);
                blocks.push(Block::Subtext(spans));
            } else {
                if !paragraph.is_empty() {
                    paragraph.push('\n');
                }
                paragraph.push_str(&list_item(line));
            }
        }
        self.flush_quote(&mut quote, blocks);
        self.flush(&mut paragraph, blocks);
    }

    fn flush(&mut self, paragraph: &mut String, blocks: &mut Vec<Block>) {
        let text = paragraph.trim_matches('\n');
        if !text.is_empty() {
            let spans = self.inline(text);
            blocks.push(Block::Text(spans));
        }
        paragraph.clear();
    }

    fn flush_quote(&mut self, quote: &mut Vec<&str>, blocks: &mut Vec<Block>) {
        if quote.is_empty() {
            return;
        }
        let mut inner = Vec::new();
        self.lines(&quote.join("\n"), false, &mut inner);
        blocks.push(Block::Quote(inner));
        quote.clear();
    }

    fn inline(&mut self, text: &str) -> Vec<Span> {
        let mut spans = Vec::new();
        self.inline_into(text, &Context::default(), 0, &mut spans);
        merge(spans)
    }

    fn inline_into(&mut self, text: &str, ctx: &Context, depth: usize, out: &mut Vec<Span>) {
        let mut plain = String::new();
        let mut i = 0;
        while i < text.len() {
            let rest = &text[i..];
            let previous = text[..i].chars().next_back();
            if depth < MAX_DEPTH {
                if let Some(consumed) = self.rule(rest, previous, ctx, depth, &mut plain, out) {
                    i += consumed;
                    continue;
                }
            }
            let Some(c) = rest.chars().next() else { break };
            plain.push(c);
            i += c.len_utf8();
        }
        push_text(&mut plain, ctx, out);
    }

    /// Tries every rule at the start of `rest`. Returns how many bytes were
    /// consumed, after pushing the result to `out` (or `plain` for escapes).
    fn rule(
        &mut self,
        rest: &str,
        previous: Option<char>,
        ctx: &Context,
        depth: usize,
        plain: &mut String,
        out: &mut Vec<Span>,
    ) -> Option<usize> {
        let first = rest.as_bytes()[0];
        match first {
            b'\\' => {
                let escaped = rest[1..].chars().next()?;
                if !escaped.is_ascii_punctuation() {
                    return None;
                }
                plain.push(escaped);
                Some(1 + escaped.len_utf8())
            }
            b'`' => {
                let (code, consumed) = inline_code(rest)?;
                push_text(plain, ctx, out);
                let mut style = ctx.style;
                style.code = true;
                out.push(Span {
                    text: code.to_owned(),
                    style,
                    kind: ctx.link_kind(),
                });
                Some(consumed)
            }
            b'<' => {
                let (kind, consumed) = angle(rest)?;
                push_text(plain, ctx, out);
                let text = match &kind {
                    SpanKind::Link { url, .. } => url.clone(),
                    _ => rest[..consumed].to_owned(),
                };
                out.push(Span {
                    text,
                    style: ctx.style,
                    kind,
                });
                Some(consumed)
            }
            b'@' => {
                let (kind, len) = if rest.starts_with("@everyone") {
                    (SpanKind::Everyone, 9)
                } else if rest.starts_with("@here") {
                    (SpanKind::Here, 5)
                } else {
                    return None;
                };
                push_text(plain, ctx, out);
                out.push(Span {
                    text: rest[..len].to_owned(),
                    style: ctx.style,
                    kind,
                });
                Some(len)
            }
            b'[' if ctx.link.is_none() => {
                let (label, url, consumed) = masked_link(rest)?;
                push_text(plain, ctx, out);
                let inner = Context {
                    style: ctx.style,
                    link: Some(url.to_owned()),
                };
                self.inline_into(label, &inner, depth + 1, out);
                Some(consumed)
            }
            b'h' if ctx.link.is_none() && !previous.is_some_and(char::is_alphanumeric) => {
                let url = autolink(rest)?;
                push_text(plain, ctx, out);
                out.push(Span {
                    text: url.to_owned(),
                    style: ctx.style,
                    kind: SpanKind::Link {
                        url: url.to_owned(),
                        masked: false,
                    },
                });
                Some(url.len())
            }
            b'*' if rest.starts_with("**") => {
                self.delimited(rest, "**", ctx, depth, plain, out, |s| s.bold = true)
            }
            b'_' if rest.starts_with("__") => {
                self.delimited(rest, "__", ctx, depth, plain, out, |s| s.underline = true)
            }
            b'~' if rest.starts_with("~~") => {
                self.delimited(rest, "~~", ctx, depth, plain, out, |s| {
                    s.strikethrough = true
                })
            }
            b'|' if rest.starts_with("||") => {
                let index = self.spoilers;
                let consumed = self.delimited(rest, "||", ctx, depth, plain, out, |s| {
                    s.spoiler = Some(index)
                })?;
                self.spoilers = self.spoilers.saturating_add(1);
                Some(consumed)
            }
            b'*' => {
                let content = italic_star(rest)?;
                self.styled(content, 2 + content.len(), ctx, depth, plain, out, |s| {
                    s.italic = true
                })
            }
            b'_' if !previous.is_some_and(char::is_alphanumeric) => {
                let content = italic_underscore(rest)?;
                self.styled(content, 2 + content.len(), ctx, depth, plain, out, |s| {
                    s.italic = true
                })
            }
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn delimited(
        &mut self,
        rest: &str,
        marker: &str,
        ctx: &Context,
        depth: usize,
        plain: &mut String,
        out: &mut Vec<Span>,
        apply: impl Fn(&mut Style),
    ) -> Option<usize> {
        let content = closing(rest, marker)?;
        let consumed = marker.len() * 2 + content.len();
        self.styled(content, consumed, ctx, depth, plain, out, apply)
    }

    #[allow(clippy::too_many_arguments)]
    fn styled(
        &mut self,
        content: &str,
        consumed: usize,
        ctx: &Context,
        depth: usize,
        plain: &mut String,
        out: &mut Vec<Span>,
        apply: impl Fn(&mut Style),
    ) -> Option<usize> {
        push_text(plain, ctx, out);
        let mut inner = ctx.clone();
        apply(&mut inner.style);
        self.inline_into(content, &inner, depth + 1, out);
        Some(consumed)
    }
}

impl Context {
    fn link_kind(&self) -> SpanKind {
        match &self.link {
            Some(url) => SpanKind::Link {
                url: url.clone(),
                masked: true,
            },
            None => SpanKind::Text,
        }
    }
}

fn push_text(plain: &mut String, ctx: &Context, out: &mut Vec<Span>) {
    if plain.is_empty() {
        return;
    }
    out.push(Span {
        text: std::mem::take(plain),
        style: ctx.style,
        kind: ctx.link_kind(),
    });
}

/// Joins neighbouring spans that look the same, so frontends draw fewer pieces.
fn merge(spans: Vec<Span>) -> Vec<Span> {
    let mut merged: Vec<Span> = Vec::with_capacity(spans.len());
    for span in spans {
        match merged.last_mut() {
            Some(last)
                if last.style == span.style
                    && last.kind == span.kind
                    && span.kind == SpanKind::Text =>
            {
                last.text.push_str(&span.text);
            }
            Some(last)
                if last.style == span.style
                    && matches!(&last.kind, SpanKind::Link { masked: true, .. })
                    && last.kind == span.kind =>
            {
                last.text.push_str(&span.text);
            }
            _ => merged.push(span),
        }
    }
    merged
}

fn heading(line: &str) -> Option<(u8, &str)> {
    for (prefix, level) in [("### ", 3), ("## ", 2), ("# ", 1)] {
        if let Some(rest) = line.strip_prefix(prefix) {
            return Some((level, rest));
        }
    }
    None
}

/// `- item` and `* item` become bullets, keeping indentation for nesting.
fn list_item(line: &str) -> String {
    let trimmed = line.trim_start_matches(' ');
    let indent = line.len() - trimmed.len();
    match trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
    {
        Some(rest) => format!("{}\u{2022} {rest}", " ".repeat(indent)),
        None => line.to_owned(),
    }
}

/// Finds the content between `marker` at the start and its closing marker.
/// A run like `***` closes at its end, so `***x***` is bold around italic.
fn closing<'a>(rest: &'a str, marker: &str) -> Option<&'a str> {
    let body = &rest[marker.len()..];
    let mut from = 0;
    while let Some(found) = body[from..].find(marker) {
        let mut at = from + found;
        let run_char = marker.as_bytes()[0];
        while body.as_bytes().get(at + marker.len()) == Some(&run_char) {
            at += 1;
        }
        if at > 0 {
            return Some(&body[..at]);
        }
        from = at + marker.len();
    }
    None
}

fn inline_code(rest: &str) -> Option<(&str, usize)> {
    let ticks = if rest.starts_with("``") { 2 } else { 1 };
    let body = &rest[ticks..];
    let close = body.find(&"``"[..ticks])?;
    let code = &body[..close];
    if code.is_empty() {
        return None;
    }
    let code = if ticks == 2 {
        code.trim_matches(' ')
    } else {
        code
    };
    Some((code, ticks * 2 + close))
}

fn italic_star(rest: &str) -> Option<&str> {
    let body = &rest[1..];
    if body.starts_with(|c: char| c.is_whitespace() || c == '*') {
        return None;
    }
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'*' {
            if bytes.get(i + 1) == Some(&b'*') {
                i += 2;
                continue;
            }
            let before = body[..i].chars().next_back();
            if i > 0 && !before.is_some_and(char::is_whitespace) {
                return Some(&body[..i]);
            }
        }
        i += 1;
    }
    None
}

fn italic_underscore(rest: &str) -> Option<&str> {
    let body = &rest[1..];
    if body.starts_with(|c: char| c.is_whitespace() || c == '_') {
        return None;
    }
    for (i, c) in body.char_indices() {
        if c != '_' || i == 0 {
            continue;
        }
        let after = body[i + 1..].chars().next();
        let before = body[..i].chars().next_back();
        if !after.is_some_and(|a| a.is_alphanumeric() || a == '_')
            && !before.is_some_and(char::is_whitespace)
        {
            return Some(&body[..i]);
        }
    }
    None
}

/// `<@id>`, `<@!id>`, `<@&id>`, `<#id>`, `<:name:id>`, `<a:name:id>`,
/// `<t:unix>`, `<t:unix:style>` and `<https://...>`.
fn angle(rest: &str) -> Option<(SpanKind, usize)> {
    // Everything we match is short; don't scan a whole message for '>'.
    // Searching bytes is safe because '>' is ASCII, and unlike slicing at
    // 512 it can't fail inside a multi-byte character (#8).
    let close = rest.bytes().take(512).position(|b| b == b'>')?;
    let inner = &rest[1..close];
    let consumed = close + 1;
    let digits = |s: &str| !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit());

    let kind = if let Some(id) = inner.strip_prefix("@&") {
        digits(id).then(|| SpanKind::Role(id.to_owned()))?
    } else if let Some(id) = inner.strip_prefix("@!").or_else(|| inner.strip_prefix('@')) {
        digits(id).then(|| SpanKind::User(id.to_owned()))?
    } else if let Some(id) = inner.strip_prefix('#') {
        digits(id).then(|| SpanKind::Channel(id.to_owned()))?
    } else if let Some(time) = inner.strip_prefix("t:") {
        let (unix, style) = match time.split_once(':') {
            Some((unix, style)) => (unix, style),
            None => (time, "f"),
        };
        let style = match style {
            "t" | "T" | "d" | "D" | "f" | "F" | "R" => style.chars().next()?,
            _ => return None,
        };
        SpanKind::Timestamp {
            unix: unix.parse().ok()?,
            style,
        }
    } else if inner.starts_with(':') || inner.starts_with("a:") {
        let animated = inner.starts_with('a');
        let rest = inner
            .strip_prefix("a:")
            .or_else(|| inner.strip_prefix(':'))?;
        let (name, id) = rest.split_once(':')?;
        let valid_name = !name.is_empty()
            && name.len() <= 32
            && name.chars().all(|c| c.is_alphanumeric() || c == '_');
        if !valid_name || !digits(id) {
            return None;
        }
        SpanKind::Emoji {
            name: name.to_owned(),
            id: id.to_owned(),
            animated,
        }
    } else if is_web_url(inner) && !inner.contains(char::is_whitespace) {
        SpanKind::Link {
            url: inner.to_owned(),
            masked: false,
        }
    } else {
        return None;
    };
    Some((kind, consumed))
}

/// `[label](https://...)`. Only http and https targets count as links.
fn masked_link(rest: &str) -> Option<(&str, &str, usize)> {
    let label_end = rest.find("](")?;
    let label = &rest[1..label_end];
    if label.is_empty() || label.contains(['\n', '[', ']']) {
        return None;
    }
    let after = &rest[label_end + 2..];
    let url_end = after.find(')')?;
    let url = &after[..url_end];
    if !is_web_url(url) || url.contains(char::is_whitespace) {
        return None;
    }
    Some((label, url, label_end + 2 + url_end + 1))
}

fn is_web_url(text: &str) -> bool {
    let rest = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"));
    rest.is_some_and(|r| !r.is_empty())
}

/// A bare URL, without trailing punctuation that's usually part of the
/// sentence (`see https://example.com.`).
fn autolink(rest: &str) -> Option<&str> {
    if !rest.starts_with("http://") && !rest.starts_with("https://") {
        return None;
    }
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '<')
        .unwrap_or(rest.len());
    let mut url = &rest[..end];
    loop {
        let trimmed = url.trim_end_matches(['.', ',', ':', ';', '!', '?', '"', '\'']);
        let trimmed = if trimmed.ends_with(')')
            && trimmed.matches('(').count() < trimmed.matches(')').count()
        {
            &trimmed[..trimmed.len() - 1]
        } else {
            trimmed
        };
        if trimmed.len() == url.len() {
            break;
        }
        url = trimmed;
    }
    is_web_url(url).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_parse_before_long_non_ascii_text() {
        // Byte 512 used to land inside a character and skip the rule (#8).
        for filler in ["\u{65e5}", "\u{e9}", "\u{1F600}"] {
            let input = format!("<@123> {}", filler.repeat(300));
            let spans = only_text_block(&input);
            assert_eq!(spans[0].kind, SpanKind::User("123".into()), "{filler}");
        }
    }

    #[test]
    fn only_shown_links_are_visible() {
        let blocks = parse(
            "see https://a.example and [docs](https://hidden.example)\n\
             > quoted https://b.example\n\
             ||https://spoiler.example||\n\
             ```\nhttps://code.example\n```",
        );
        let mut links = visible_links(&blocks);
        links.sort_unstable();
        assert_eq!(links, vec!["https://a.example", "https://b.example"]);
    }

    fn text(spans: &[Span]) -> String {
        spans.iter().map(|s| s.text.as_str()).collect()
    }

    fn only_text_block(input: &str) -> Vec<Span> {
        match parse(input).as_slice() {
            [Block::Text(spans)] => spans.clone(),
            other => panic!("expected one text block, got {other:?}"),
        }
    }

    fn styled(input: &str, needle: &str) -> Style {
        only_text_block(input)
            .into_iter()
            .find(|s| s.text == needle)
            .unwrap_or_else(|| panic!("no span {needle:?} in {input:?}"))
            .style
    }

    #[test]
    fn plain_text_is_one_span() {
        let spans = only_text_block("hello there");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].text, "hello there");
        assert_eq!(spans[0].style, Style::default());
    }

    #[test]
    fn basic_styles() {
        assert!(styled("a **b** c", "b").bold);
        assert!(styled("a *b* c", "b").italic);
        assert!(styled("a _b_ c", "b").italic);
        assert!(styled("a __b__ c", "b").underline);
        assert!(styled("a ~~b~~ c", "b").strikethrough);
        assert_eq!(styled("a ||b|| c", "b").spoiler, Some(0));
        assert!(styled("a `b` c", "b").code);
    }

    #[test]
    fn nested_styles() {
        let style = styled("***both***", "both");
        assert!(style.bold && style.italic);
        let style = styled("**bold __and underline__**", "and underline");
        assert!(style.bold && style.underline);
    }

    #[test]
    fn underscores_inside_words_stay_text() {
        let spans = only_text_block("snake_case_name and_this");
        assert_eq!(spans.len(), 1);
        assert_eq!(text(&spans), "snake_case_name and_this");
    }

    #[test]
    fn unclosed_markers_stay_text() {
        for input in ["**not bold", "a * b", "||open", "`tick", "~~x", "x *y *"] {
            let spans = only_text_block(input);
            assert_eq!(text(&spans), input, "{input}");
            assert!(spans.iter().all(|s| s.style == Style::default()), "{input}");
        }
    }

    #[test]
    fn escapes() {
        let spans = only_text_block(r"\*not italic\*");
        assert_eq!(text(&spans), "*not italic*");
        assert!(!spans[0].style.italic);
    }

    #[test]
    fn code_is_literal() {
        let spans = only_text_block("`**not bold**`");
        assert_eq!(spans[0].text, "**not bold**");
        assert!(spans[0].style.code && !spans[0].style.bold);
        let spans = only_text_block("``has ` tick``");
        assert_eq!(spans[0].text, "has ` tick");
    }

    #[test]
    fn code_blocks() {
        let blocks = parse("before\n```rust\nfn main() {}\n```\nafter");
        assert_eq!(blocks.len(), 3);
        assert_eq!(
            blocks[1],
            Block::Code {
                lang: Some("rust".into()),
                code: "fn main() {}".into()
            }
        );
        let blocks = parse("```no lang here```");
        assert_eq!(
            blocks[0],
            Block::Code {
                lang: None,
                code: "no lang here".into()
            }
        );
        // Unclosed fences are text.
        assert!(matches!(parse("```open").as_slice(), [Block::Text(_)]));
    }

    #[test]
    fn quotes_and_headings() {
        let blocks = parse("# Title\n> quoted\n> more\nnormal\n-# small");
        assert!(matches!(&blocks[0], Block::Heading { level: 1, .. }));
        match &blocks[1] {
            Block::Quote(inner) => match inner.as_slice() {
                [Block::Text(spans)] => assert_eq!(text(spans), "quoted\nmore"),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
        assert!(matches!(&blocks[2], Block::Text(_)));
        assert!(matches!(&blocks[3], Block::Subtext(_)));

        let blocks = parse("hi\n>>> everything\n> after\nis quoted");
        match &blocks[1] {
            Block::Quote(inner) => match inner.as_slice() {
                [Block::Text(spans)] => assert_eq!(text(spans), "everything\n> after\nis quoted"),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn lists_become_bullets() {
        let spans = only_text_block("- one\n  - nested\n* two");
        assert_eq!(
            text(&spans),
            "\u{2022} one\n  \u{2022} nested\n\u{2022} two"
        );
    }

    #[test]
    fn mentions_emoji_and_timestamps() {
        let spans =
            only_text_block("<@123> <@!45> <@&6> <#7> <:blob:8> <a:wave:9> <t:1700000000:R> <t:5>");
        let kinds: Vec<&SpanKind> = spans
            .iter()
            .map(|s| &s.kind)
            .filter(|k| **k != SpanKind::Text)
            .collect();
        assert_eq!(
            kinds,
            [
                &SpanKind::User("123".into()),
                &SpanKind::User("45".into()),
                &SpanKind::Role("6".into()),
                &SpanKind::Channel("7".into()),
                &SpanKind::Emoji {
                    name: "blob".into(),
                    id: "8".into(),
                    animated: false
                },
                &SpanKind::Emoji {
                    name: "wave".into(),
                    id: "9".into(),
                    animated: true
                },
                &SpanKind::Timestamp {
                    unix: 1_700_000_000,
                    style: 'R'
                },
                &SpanKind::Timestamp {
                    unix: 5,
                    style: 'f'
                },
            ]
        );
        let spans = only_text_block("@everyone and @here");
        assert_eq!(spans[0].kind, SpanKind::Everyone);
        assert_eq!(spans[2].kind, SpanKind::Here);
    }

    #[test]
    fn bad_angle_markup_stays_text() {
        for input in [
            "<@abc>",
            "<t:99:Z>",
            "<:no id:>",
            "<javascript:alert(1)>",
            "a < b > c",
        ] {
            let spans = only_text_block(input);
            assert!(spans.iter().all(|s| s.kind == SpanKind::Text), "{input}");
        }
    }

    #[test]
    fn links() {
        let spans = only_text_block("see https://example.com/a_(b). ok");
        assert_eq!(
            spans[1].kind,
            SpanKind::Link {
                url: "https://example.com/a_(b)".into(),
                masked: false
            }
        );
        assert_eq!(spans[2].text, ". ok");

        let spans = only_text_block("[**click**](https://example.com)");
        assert_eq!(spans[0].text, "click");
        assert!(spans[0].style.bold);
        assert_eq!(
            spans[0].kind,
            SpanKind::Link {
                url: "https://example.com".into(),
                masked: true
            }
        );

        // Only web links, so labels can't hide other schemes.
        let spans = only_text_block("[x](javascript:alert(1)) [y](file:///etc/passwd)");
        assert!(spans.iter().all(|s| s.kind == SpanKind::Text));

        let spans = only_text_block("<https://no-embed.example>");
        assert_eq!(spans[0].text, "https://no-embed.example");
    }

    #[test]
    fn urls_keep_underscores_and_stars() {
        let spans = only_text_block("https://example.com/a_b_c*d*");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].text, "https://example.com/a_b_c*d*");
    }

    #[test]
    fn spoilers_are_numbered() {
        let spans = only_text_block("||a|| and ||b||");
        let ids: Vec<Option<u16>> = spans
            .iter()
            .map(|s| s.style.spoiler)
            .filter(Option::is_some)
            .collect();
        assert_eq!(ids, [Some(0), Some(1)]);
    }

    #[test]
    fn deep_nesting_is_bounded() {
        let evil = "**__".repeat(500) + "x" + &"__**".repeat(500);
        let blocks = parse(&evil);
        assert!(!blocks.is_empty());
    }

    #[test]
    fn never_panics_on_odd_input() {
        let inputs = [
            "",
            "\n\n",
            "*",
            "**",
            "***",
            "_",
            "__",
            "`",
            "``",
            "```",
            "||",
            "<",
            ">",
            ">>>",
            "\\",
            "\\\u{e9}",
            "[",
            "[a](",
            "[a](https://",
            "<t:",
            "<@",
            "é*é*é",
            "日本**語**",
            "- ",
            "# ",
            "-#",
            "> ",
            "*é",
            "_é_",
            "~~é~~",
            "https://",
            "http://)",
        ];
        for input in inputs {
            let _ = parse(input);
        }
    }
}
