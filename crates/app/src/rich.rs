//! Turning parsed markdown into iced widgets.

use std::collections::HashSet;

use iced::font::{Style as FontStyle, Weight};
use iced::widget::text::Span;
use iced::widget::{column, container, Column};
use iced::{Background, Border, Element, Fill, Font, Padding};
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use wisp_core::markdown::{Block, Span as MdSpan, SpanKind};
use wisp_core::model::Id;
use wisp_core::store::Store;
use wisp_core::text::clean;

use crate::app::Message;
use crate::chat::Msg;
use crate::selectable::Selectable;
use crate::theme::Tokens;

/// Something clickable inside a message.
#[derive(Debug, Clone, PartialEq)]
pub enum Link {
    Url { url: String, masked: bool },
    Spoiler(u16),
    Channel(Id),
}

/// What the renderer needs to know about the message being drawn.
pub struct Context<'a> {
    pub store: &'a Store,
    pub tokens: &'a Tokens,
    pub guild_id: Option<&'a str>,
    pub message_id: &'a str,
    /// Spoilers the user clicked open, as (message id, spoiler index).
    pub revealed: &'a HashSet<(Id, u16)>,
}

pub fn blocks<'a>(blocks: &[Block], ctx: &Context<'_>) -> Element<'a, Message> {
    let mut col = Column::new().spacing(4).width(Fill);
    for block in blocks {
        col = col.push(block_view(block, ctx));
    }
    col.into()
}

fn block_view<'a>(block: &Block, ctx: &Context<'_>) -> Element<'a, Message> {
    let t = ctx.tokens;
    let c = t.colors;
    let radius = t.shape.radius / 2.0;
    match block {
        Block::Text(spans) => paragraph(spans, ctx, t.text.size, c.text, false),
        Block::Heading { level, spans } => {
            let size = match level {
                1 => t.text.header * 1.5,
                2 => t.text.header * 1.25,
                _ => t.text.header * 1.1,
            };
            paragraph(spans, ctx, size, c.text_strong, true)
        }
        Block::Subtext(spans) => paragraph(spans, ctx, t.text.small - 1.0, c.text_muted, false),
        Block::Quote(inner) => {
            let mut col = column![].spacing(4);
            for block in inner {
                col = col.push(block_view(block, ctx));
            }
            container(col)
                .padding(Padding {
                    top: 2.0,
                    right: 8.0,
                    bottom: 2.0,
                    left: 12.0,
                })
                .width(Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(iced::Color { a: 0.5, ..c.input })),
                    border: Border {
                        width: 0.0,
                        radius: radius.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                })
                .into()
        }
        Block::Code { code, .. } => container(
            Selectable::<Link, Message>::new(vec![
                Span::new(clean(code).into_owned()).font(Font::MONOSPACE)
            ])
            .size(t.text.small)
            .color(c.text)
            .selection(selection_color(c)),
        )
        .padding(10)
        .width(Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(c.rail)),
            border: Border::default().rounded(radius),
            ..container::Style::default()
        })
        .into(),
    }
}

fn paragraph<'a>(
    spans: &[MdSpan],
    ctx: &Context<'_>,
    size: f32,
    color: iced::Color,
    bold: bool,
) -> Element<'a, Message> {
    let message_id = ctx.message_id.to_owned();
    let rendered: Vec<Span<'static, Link>> = spans
        .iter()
        .map(|span| render_span(span, ctx, size, color, bold))
        .collect();
    Selectable::new(rendered)
        .size(size)
        .color(color)
        .selection(selection_color(ctx.tokens.colors))
        .on_link(move |link| {
            Message::Chat(Msg::LinkClicked {
                message_id: message_id.clone(),
                link,
            })
        })
        .into()
}

/// Behind selected text: the accent colour, see-through.
fn selection_color(c: crate::theme::Colors) -> iced::Color {
    iced::Color {
        a: 0.35,
        ..c.accent
    }
}

fn render_span(
    md: &MdSpan,
    ctx: &Context<'_>,
    size: f32,
    color: iced::Color,
    bold: bool,
) -> Span<'static, Link> {
    let c = ctx.tokens.colors;
    let radius = ctx.tokens.shape.radius / 3.0;
    let style = md.style;

    let mut font = crate::theme::FONT;
    if bold || style.bold {
        font.weight = Weight::Bold;
    }
    if style.italic {
        font.style = FontStyle::Italic;
    }
    if style.code {
        font.family = Font::MONOSPACE.family;
    }

    let (label, link, colour, background) = match &md.kind {
        SpanKind::Text => (md.text.clone(), None, color, None),
        SpanKind::Link { url, masked } => (
            md.text.clone(),
            Some(Link::Url {
                url: url.clone(),
                masked: *masked,
            }),
            c.link,
            None,
        ),
        SpanKind::User(id) => {
            let name = ctx.store.user(id).map_or_else(
                || "unknown-user".to_owned(),
                |u| u.display_name().to_owned(),
            );
            (
                format!("@{name}"),
                None,
                c.mention,
                Some(c.mention_background),
            )
        }
        SpanKind::Role(id) => {
            let name = ctx
                .guild_id
                .and_then(|g| ctx.store.guild(g))
                .and_then(|g| g.roles.get(id))
                .map_or_else(|| "unknown-role".to_owned(), |r| r.name.clone());
            (
                format!("@{name}"),
                None,
                c.mention,
                Some(c.mention_background),
            )
        }
        SpanKind::Channel(id) => {
            let (name, link) = match ctx.store.channel(id) {
                Some(channel) => (channel.label(), Some(Link::Channel(id.clone()))),
                None => ("unknown-channel".to_owned(), None),
            };
            (
                format!("#{name}"),
                link,
                c.mention,
                Some(c.mention_background),
            )
        }
        SpanKind::Everyone => (
            "@everyone".to_owned(),
            None,
            c.mention,
            Some(c.mention_background),
        ),
        SpanKind::Here => (
            "@here".to_owned(),
            None,
            c.mention,
            Some(c.mention_background),
        ),
        SpanKind::Emoji { name, .. } => (format!(":{name}:"), None, c.text_muted, None),
        SpanKind::Timestamp { unix, style } => {
            (format_timestamp(*unix, *style), None, color, Some(c.input))
        }
    };

    let hidden_spoiler = style
        .spoiler
        .is_some_and(|index| !ctx.revealed.contains(&(ctx.message_id.to_owned(), index)));
    let (colour, background, link) = match style.spoiler {
        // Hidden spoilers are a solid block until clicked.
        Some(index) if hidden_spoiler => (c.rail, Some(c.rail), Some(Link::Spoiler(index))),
        Some(_) => (colour, background.or(Some(c.input)), link),
        None => (colour, background, link),
    };
    let background = if style.code && !hidden_spoiler {
        Some(c.rail)
    } else {
        background
    };

    let mut span = Span::new(clean(&label).into_owned())
        .size(size)
        .font(font)
        .color(colour)
        .underline(style.underline || matches!(md.kind, SpanKind::Link { .. }) && !hidden_spoiler)
        .strikethrough(style.strikethrough);
    if let Some(background) = background {
        span = span
            .background(background)
            .border(Border::default().rounded(radius))
            .padding(Padding::from([0, 2]));
    }
    if let Some(link) = link {
        span = span.link(link);
    }
    span
}

/// Formats `<t:...>` timestamps the way Discord does, in local time.
pub fn format_timestamp(unix: i64, style: char) -> String {
    let Ok(timestamp) = Timestamp::from_second(unix) else {
        return "invalid date".to_owned();
    };
    let local = timestamp.to_zoned(TimeZone::system());
    match style {
        't' => local.strftime("%H:%M").to_string(),
        'T' => local.strftime("%H:%M:%S").to_string(),
        'd' => local.strftime("%Y-%m-%d").to_string(),
        'D' => local.strftime("%-d %B %Y").to_string(),
        'F' => local.strftime("%A, %-d %B %Y %H:%M").to_string(),
        'R' => relative(&local, &Zoned::now()),
        _ => local.strftime("%-d %B %Y %H:%M").to_string(),
    }
}

fn relative(time: &Zoned, now: &Zoned) -> String {
    let seconds = time.timestamp().as_second() - now.timestamp().as_second();
    let past = seconds < 0;
    let seconds = seconds.unsigned_abs();
    let (amount, unit) = match seconds {
        0..60 => (seconds, "second"),
        60..3_600 => (seconds / 60, "minute"),
        3_600..86_400 => (seconds / 3_600, "hour"),
        86_400..2_592_000 => (seconds / 86_400, "day"),
        2_592_000..31_536_000 => (seconds / 2_592_000, "month"),
        _ => (seconds / 31_536_000, "year"),
    };
    let unit = if amount == 1 {
        unit.to_owned()
    } else {
        format!("{unit}s")
    };
    if past {
        format!("{amount} {unit} ago")
    } else {
        format!("in {amount} {unit}")
    }
}

/// Only web links are opened; the parser already rejects other schemes, but
/// this is the last check before handing a URL to the OS.
pub fn is_openable(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://"))
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[cfg(test)]
mod tests {
    use jiff::ToSpan;

    use super::*;

    #[test]
    fn relative_times() {
        let now = Zoned::now();
        let later = now.checked_add(3.hours()).unwrap();
        let earlier = now.checked_sub(2.days()).unwrap();
        assert_eq!(relative(&later, &now), "in 3 hours");
        assert_eq!(relative(&earlier, &now), "2 days ago");
        let soon = now.checked_add(1.minute()).unwrap();
        assert_eq!(relative(&soon, &now), "in 1 minute");
    }

    #[test]
    fn timestamps_never_panic() {
        for style in ['t', 'T', 'd', 'D', 'f', 'F', 'R', 'x'] {
            assert!(!format_timestamp(1_700_000_000, style).is_empty());
        }
        assert_eq!(format_timestamp(i64::MAX, 'f'), "invalid date");
    }

    #[test]
    fn only_web_links_open() {
        assert!(is_openable("https://example.com/a?b=c"));
        assert!(is_openable("http://example.com"));
        assert!(!is_openable("file:///etc/passwd"));
        assert!(!is_openable("javascript:alert(1)"));
        assert!(!is_openable("https://example.com/\nfoo"));
        assert!(!is_openable("https://exa mple.com"));
    }
}
