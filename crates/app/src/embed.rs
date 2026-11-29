//! Link previews and bot embeds, drawn as Material cards.

use std::rc::Rc;

use iced::widget::{button, column, container, image, row, text, Column, Space};
use iced::{Center, Color, Element, Fill, Padding};
use wisp_core::cdn;
use wisp_core::markdown::Block;
use wisp_core::model::{Embed, EmbedMedia};
use wisp_core::text::clean;

use crate::app::Message;
use crate::chat::Msg;
use crate::images::Images;
use crate::rich;
use crate::theme::{self, BOLD};

/// Discord's own limits. Discord enforces them too, but this is untrusted
/// input, so the layout never relies on that.
const MAX_TITLE: usize = 256;
const MAX_DESCRIPTION: usize = 4096;
const MAX_FIELDS: usize = 25;
const MAX_FIELD_NAME: usize = 256;
const MAX_FIELD_VALUE: usize = 1024;
const MAX_FOOTER: usize = 2048;
const INLINE_PER_ROW: usize = 3;

const CARD_WIDTH: f32 = 432.0;
const IMAGE_WIDTH: u32 = 400;
const IMAGE_HEIGHT: u32 = 300;
const THUMBNAIL: u32 = 80;
const ICON: u32 = 24;

/// The proxied images an embed shows, with the size each is drawn at.
#[derive(Debug, Default, PartialEq)]
pub struct Media {
    pub image: Option<(String, (u32, u32))>,
    pub thumbnail: Option<(String, (u32, u32))>,
    pub author_icon: Option<String>,
    pub footer_icon: Option<String>,
    /// Only an image (a link straight to a picture or GIF): drawn without
    /// the card around it.
    pub bare: bool,
}

impl Media {
    pub fn urls(&self) -> impl Iterator<Item = String> + '_ {
        [
            self.image.as_ref().map(|(url, _)| url.clone()),
            self.thumbnail.as_ref().map(|(url, _)| url.clone()),
            self.author_icon.clone(),
            self.footer_icon.clone(),
        ]
        .into_iter()
        .flatten()
    }
}

pub fn media(embed: &Embed) -> Media {
    let big = |m: &EmbedMedia| cdn::embed_media_url(m, IMAGE_WIDTH, IMAGE_HEIGHT);
    let kind = embed.kind.as_deref().unwrap_or("rich");
    let pictorial = matches!(kind, "image" | "gifv" | "video");
    let mut image = embed.image.as_ref().and_then(big);
    let mut thumbnail = None;
    if let Some(thumb) = &embed.thumbnail {
        // Link previews of pictures and videos put the picture in the
        // thumbnail; Discord shows it big.
        if image.is_none() && pictorial {
            image = big(thumb);
        } else {
            thumbnail = cdn::embed_media_url(thumb, THUMBNAIL, THUMBNAIL);
        }
    }
    let icon = |url: Option<&String>| url.and_then(|u| cdn::proxied_icon_url(u, ICON * 2));
    let has_text = embed.title.is_some()
        || embed.description.is_some()
        || embed.author.is_some()
        || !embed.fields.is_empty();
    Media {
        bare: matches!(kind, "image" | "gifv") && !has_text && image.is_some(),
        image,
        thumbnail,
        author_icon: icon(
            embed
                .author
                .as_ref()
                .and_then(|a| a.proxy_icon_url.as_ref()),
        ),
        footer_icon: icon(
            embed
                .footer
                .as_ref()
                .and_then(|f| f.proxy_icon_url.as_ref()),
        ),
    }
}

/// Whether an embed would show anything at all. Discord sends some (for
/// example videos it couldn't proxy) with nothing we can draw.
pub fn is_visible(embed: &Embed, media: &Media) -> bool {
    media.image.is_some()
        || embed.title.is_some()
        || embed.description.is_some()
        || embed.author.is_some()
        || embed.provider.as_ref().is_some_and(|p| p.name.is_some())
        || !embed.fields.is_empty()
}

/// What [`view`] needs from the chat screen.
pub struct Context<'a, 'b> {
    pub rich: &'b rich::Context<'a>,
    pub images: &'b Images,
    /// Parses embed markdown, cached under the given key.
    pub parse: &'b dyn Fn(String, &str) -> Rc<Vec<Block>>,
    /// Links the message shows as plain URLs (see
    /// `markdown::visible_links`). Only these open without asking first.
    pub visible_links: &'b [&'b str],
}

pub fn view<'a>(embed: &Embed, index: usize, ctx: &Context<'_, '_>) -> Element<'a, Message> {
    let tokens = ctx.rich.tokens;
    let c = tokens.colors;
    let media = media(embed);

    let image_view = media.image.as_ref().map(|(url, (w, h))| {
        let (w, h) = (*w as f32, *h as f32);
        let picture: Element<'a, Message> = match ctx.images.get(url) {
            Some(handle) => image(handle.clone())
                .width(w)
                .height(h)
                .border_radius(tokens.shape.radius / 2.0)
                .into(),
            None => container(Space::new().width(w).height(h))
                .style(theme::rounded_panel(
                    c.rail,
                    c.text_muted,
                    tokens.shape.radius / 2.0,
                ))
                .into(),
        };
        let target = embed
            .url
            .as_ref()
            .or_else(|| embed.image.as_ref().and_then(|i| i.url.as_ref()))
            .or_else(|| embed.thumbnail.as_ref().and_then(|t| t.url.as_ref()));
        link_or_text(picture, target, ctx)
    });
    if media.bare {
        return image_view.unwrap_or_else(|| Space::new().into());
    }

    let mut body = Column::new().spacing(8).width(Fill);
    if let Some(name) = embed.provider.as_ref().and_then(|p| p.name.as_deref()) {
        body = body.push(
            text(capped(name, MAX_TITLE))
                .size(tokens.text.small - 2.0)
                .color(c.text_muted),
        );
    }
    if let Some(author) = embed.author.as_ref().filter(|a| !a.name.is_empty()) {
        let mut line = row![].spacing(8).align_y(Center);
        if let Some(handle) = media.author_icon.as_ref().and_then(|u| ctx.images.get(u)) {
            line = line.push(
                image(handle.clone())
                    .width(ICON as f32)
                    .height(ICON as f32)
                    .border_radius(ICON as f32 / 2.0),
            );
        }
        let name = text(capped(&author.name, MAX_TITLE))
            .size(tokens.text.small)
            .font(BOLD)
            .color(c.text_strong);
        line = line.push(link_or_text(name.into(), author.url.as_ref(), ctx));
        body = body.push(line);
    }
    if let Some(title) = embed.title.as_deref().filter(|t| !t.trim().is_empty()) {
        let title = text(capped(title, MAX_TITLE))
            .font(BOLD)
            .color(if embed.url.is_some() {
                c.link
            } else {
                c.text_strong
            });
        body = body.push(link_or_text(title.into(), embed.url.as_ref(), ctx));
    }
    if let Some(description) = embed
        .description
        .as_deref()
        .filter(|d| !d.trim().is_empty())
    {
        body = body.push(markdown(
            format!("{}#e{index}", ctx.rich.message_id),
            &capped(description, MAX_DESCRIPTION),
            ctx,
        ));
    }
    if !embed.fields.is_empty() {
        body = body.push(fields(embed, index, ctx));
    }

    let mut top = row![body].spacing(16);
    if let Some((url, (w, h))) = &media.thumbnail {
        if let Some(handle) = ctx.images.get(url) {
            top = top.push(
                image(handle.clone())
                    .width(*w as f32)
                    .height(*h as f32)
                    .border_radius(tokens.shape.radius / 2.0),
            );
        }
    }

    let mut card = column![top].spacing(12);
    if let Some(image) = image_view {
        card = card.push(image);
    }
    if let Some(footer) = embed.footer.as_ref().filter(|f| !f.text.trim().is_empty()) {
        let mut line = row![].spacing(8).align_y(Center);
        if let Some(handle) = media.footer_icon.as_ref().and_then(|u| ctx.images.get(u)) {
            line = line.push(image(handle.clone()).width(20).height(20).border_radius(10));
        }
        card = card.push(
            line.push(
                text(capped(&footer.text, MAX_FOOTER))
                    .size(tokens.text.small - 2.0)
                    .color(c.text_muted),
            ),
        );
    }

    // The embed's colour, as a strip down the left edge like Discord's: the
    // card sits 4 px into a container of that colour. (A `Fill`-height strip
    // in a row would make the row, and the card, fill the whole list.)
    let stripe = embed
        .color
        .filter(|&rgb| rgb != 0)
        .map(|rgb| Color::from_rgb8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8))
        .unwrap_or(c.outline);
    let radius = tokens.shape.radius;
    container(
        container(card)
            .padding([12, 16])
            .width(Fill)
            .style(theme::side_card(c.user_panel, c.text, radius)),
    )
    .padding(Padding {
        left: 4.0,
        ..Padding::ZERO
    })
    .max_width(CARD_WIDTH)
    .style(theme::rounded_panel(stripe, c.text, radius))
    .into()
}

/// Inline fields share a row, up to three at a time; the others get one each.
fn fields<'a>(embed: &Embed, index: usize, ctx: &Context<'_, '_>) -> Element<'a, Message> {
    let tokens = ctx.rich.tokens;
    let c = tokens.colors;
    let mut rows = Column::new().spacing(8).width(Fill);
    let mut current = row![].spacing(16);
    let mut in_row = 0;
    for (n, field) in embed.fields.iter().take(MAX_FIELDS).enumerate() {
        let cell = column![
            text(capped(&field.name, MAX_FIELD_NAME))
                .size(tokens.text.small)
                .font(BOLD)
                .color(c.text_strong),
            markdown(
                format!("{}#e{index}f{n}", ctx.rich.message_id),
                &capped(&field.value, MAX_FIELD_VALUE),
                ctx,
            ),
        ]
        .spacing(2)
        .width(Fill);
        if (!field.inline || in_row == INLINE_PER_ROW) && in_row > 0 {
            rows = rows.push(current);
            current = row![].spacing(16);
            in_row = 0;
        }
        current = current.push(cell);
        in_row += 1;
        if !field.inline {
            rows = rows.push(current);
            current = row![].spacing(16);
            in_row = 0;
        }
    }
    if in_row > 0 {
        rows = rows.push(current);
    }
    rows.into()
}

fn markdown<'a>(key: String, source: &str, ctx: &Context<'_, '_>) -> Element<'a, Message> {
    let blocks = (ctx.parse)(key.clone(), source);
    // Spoilers are remembered per (id, index); a key of its own keeps an
    // embed's spoilers apart from the message's.
    let inner = rich::Context {
        message_id: &key,
        ..*ctx.rich
    };
    rich::blocks(&blocks, &inner)
}

fn link_or_text<'a>(
    label: Element<'a, Message>,
    url: Option<&String>,
    ctx: &Context<'_, '_>,
) -> Element<'a, Message> {
    match url.filter(|u| rich::is_openable(u)) {
        Some(url) => button(label)
            .padding(0)
            .style(theme::link_button(ctx.rich.tokens.colors))
            .on_press(open(url, ctx))
            .into(),
        None => label,
    }
}

/// Whether opening `url` from an embed should ask first.
fn needs_confirmation(url: &str, visible_links: &[&str]) -> bool {
    !visible_links.contains(&url)
}

fn open(url: &str, ctx: &Context<'_, '_>) -> Message {
    Message::Chat(Msg::LinkClicked {
        message_id: ctx.rich.message_id.to_owned(),
        link: rich::Link::Url {
            url: url.to_owned(),
            // A link the message showed as a plain URL was already visible;
            // anything else could point anywhere, even one hidden behind a
            // masked link's label in the message (#6).
            masked: needs_confirmation(url, ctx.visible_links),
        },
    })
}

/// Cleaned and cut to at most `max` characters.
fn capped(source: &str, max: usize) -> String {
    let cleaned = clean(source);
    match cleaned.char_indices().nth(max) {
        Some((end, _)) => format!("{}...", &cleaned[..end]),
        None => cleaned.into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wisp_core::model::EmbedMedia;

    fn proxied(width: u32, height: u32) -> EmbedMedia {
        EmbedMedia {
            url: Some("https://example.com/pic.png".into()),
            proxy_url: Some("https://images-ext-1.discordapp.net/external/a/pic.png".into()),
            width: Some(width),
            height: Some(height),
        }
    }

    #[test]
    fn picture_links_show_bare_and_big() {
        let embed = Embed {
            kind: Some("image".into()),
            url: Some("https://example.com/pic.png".into()),
            thumbnail: Some(proxied(800, 600)),
            ..Embed::default()
        };
        let media = media(&embed);
        assert!(media.bare);
        assert_eq!(
            media.image.as_ref().map(|(_, size)| *size),
            Some((400, 300))
        );
        assert!(media.thumbnail.is_none());
    }

    #[test]
    fn articles_keep_a_small_thumbnail() {
        let embed = Embed {
            kind: Some("article".into()),
            title: Some("News".into()),
            thumbnail: Some(proxied(400, 400)),
            ..Embed::default()
        };
        let media = media(&embed);
        assert!(!media.bare);
        assert!(media.image.is_none());
        assert_eq!(
            media.thumbnail.as_ref().map(|(_, size)| *size),
            Some((80, 80))
        );
    }

    #[test]
    fn unproxied_images_are_never_fetched() {
        let embed = Embed {
            image: Some(EmbedMedia {
                proxy_url: None,
                ..proxied(100, 100)
            }),
            thumbnail: Some(EmbedMedia {
                proxy_url: Some("https://example.com/pic.png".into()),
                ..proxied(100, 100)
            }),
            ..Embed::default()
        };
        let media = media(&embed);
        assert_eq!(media.urls().count(), 0);
        assert!(!is_visible(&embed, &media));
    }

    #[test]
    fn hidden_links_still_ask_first() {
        use wisp_core::markdown;
        let evil = "https://evil.example/login";
        // The URL is in the raw text, but only as a masked link's target (#6).
        let blocks = markdown::parse(&format!("[docs.rs]({evil})"));
        assert!(needs_confirmation(evil, &markdown::visible_links(&blocks)));
        let blocks = markdown::parse(&format!("look: {evil}"));
        assert!(!needs_confirmation(evil, &markdown::visible_links(&blocks)));
        let blocks = markdown::parse(&format!("`{evil}`"));
        assert!(needs_confirmation(evil, &markdown::visible_links(&blocks)));
    }

    #[test]
    fn text_is_capped_and_cleaned() {
        assert_eq!(capped("abc", 5), "abc");
        assert_eq!(capped("abcdef", 3), "abc...");
        assert_eq!(capped("a\u{202e}b", 5), capped("ab", 5));
        let long = "\u{e9}".repeat(5000);
        assert_eq!(
            capped(&long, MAX_DESCRIPTION).chars().count(),
            MAX_DESCRIPTION + 3
        );
    }
}
