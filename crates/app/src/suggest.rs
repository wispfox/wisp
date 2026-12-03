//! Suggestions above the message box while typing: `:emoji`, `@people` and
//! roles, and `#channels`.
//!
//! The message box is plain text, so a picked mention goes in as readable
//! text (`@friend`, `#general`) and the chat screen remembers what it stands
//! for (`<@id>`, `<#id>`). [`expand_mentions`] swaps those back when sending.

use std::collections::HashMap;

use iced::widget::{button, container, image, row, text, Column};
use iced::{Center, Element, Fill};
use wisp_core::cdn;
use wisp_core::model::ChannelKind;
use wisp_core::store::Store;
use wisp_core::text::clean;

use crate::app::Message;
use crate::chat::{Msg, AVATAR_FETCH};
use crate::icons::{self, Icon};
use crate::images::Images;
use crate::picker::{self, Choice, MAX_SERVER_CHARS, MAX_SUGGESTIONS};
use crate::theme::{self, Tokens};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Suggestion {
    Emoji(Choice),
    Mention(Mention),
}

/// Someone or something that can be mentioned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    /// What goes into the message box, like `@friend` or `#general`.
    pub label: String,
    /// What it's sent as, like `<@123>`.
    pub markup: String,
    /// Shown dimmed on the right: a display name, "Role", a category.
    pub detail: String,
    pub kind: MentionKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MentionKind {
    /// With the avatar URL.
    User(String),
    Role,
    Channel,
    Everyone,
}

/// What the user is typing at the end of the draft that could be completed.
fn typed(draft: &str) -> Option<(char, &str)> {
    let word = &draft[picker::last_word_start(draft)..];
    let mut chars = word.chars();
    let sigil = chars.next().filter(|c| matches!(c, '@' | '#'))?;
    Some((sigil, chars.as_str()))
}

/// Suggestions for what's being typed at the end of `draft`.
pub fn suggestions(store: &Store, channel_id: &str, draft: &str) -> Vec<Suggestion> {
    match typed(draft) {
        Some(('@', query)) => people_and_roles(store, channel_id, query),
        Some(('#', query)) => channels(store, channel_id, query),
        _ => picker::suggestions(store, channel_id, draft)
            .into_iter()
            .map(Suggestion::Emoji)
            .collect(),
    }
}

/// How well `name` matches `query`: starting with it beats containing it.
/// `None` for no match.
fn rank(name: &str, query: &str) -> Option<u8> {
    let name = name.to_lowercase();
    if name.starts_with(query) {
        Some(0)
    } else if name.contains(query) {
        Some(1)
    } else {
        None
    }
}

fn people_and_roles(store: &Store, channel_id: &str, query: &str) -> Vec<Suggestion> {
    let query = query.to_lowercase();
    let mut found: Vec<(u8, Mention)> = Vec::new();
    for user in store.known_people(channel_id) {
        let display = user.global_name.as_deref().filter(|n| !n.is_empty());
        let best = [Some(user.username.as_str()), display]
            .into_iter()
            .flatten()
            .filter_map(|name| rank(name, &query))
            .min();
        if let Some(best) = best {
            found.push((
                best,
                Mention {
                    // Usernames are unique and have no spaces, unlike
                    // display names, so they make a safe label.
                    label: format!("@{}", user.username),
                    markup: format!("<@{}>", user.id),
                    detail: display.map(|n| clean(n).into_owned()).unwrap_or_default(),
                    kind: MentionKind::User(cdn::avatar_url(user, AVATAR_FETCH)),
                },
            ));
        }
    }
    for role in store.mentionable_roles(channel_id) {
        if let Some(rank) = rank(&role.name, &query) {
            found.push((
                rank,
                Mention {
                    label: format!("@{}", role.name),
                    markup: format!("<@&{}>", role.id),
                    detail: "Role".to_owned(),
                    kind: MentionKind::Role,
                },
            ));
        }
    }
    if store.can_mention_everyone(channel_id) {
        for (name, detail) in [
            ("everyone", "Everyone who can see this channel"),
            ("here", "Everyone online who can see this channel"),
        ] {
            if let Some(rank) = rank(name, &query) {
                found.push((
                    rank,
                    Mention {
                        label: format!("@{name}"),
                        // Sent as plain text; Discord reads it as a ping.
                        markup: format!("@{name}"),
                        detail: detail.to_owned(),
                        kind: MentionKind::Everyone,
                    },
                ));
            }
        }
    }
    // A stable sort keeps the store's order (recent people first) within a
    // rank.
    found.sort_by_key(|(rank, _)| *rank);
    found.truncate(MAX_SUGGESTIONS);
    found
        .into_iter()
        .map(|(_, m)| Suggestion::Mention(m))
        .collect()
}

fn channels(store: &Store, channel_id: &str, query: &str) -> Vec<Suggestion> {
    let Some(guild) = store.channel(channel_id).and_then(|c| c.guild_id.clone()) else {
        return Vec::new();
    };
    let query = query.to_lowercase();
    let all = store.guild_channels(&guild);
    let categories: HashMap<&str, String> = all
        .iter()
        .filter(|c| c.kind == ChannelKind::Category)
        .map(|c| (c.id.as_str(), clean(&c.label()).into_owned()))
        .collect();
    let category = |id: Option<&str>| {
        id.and_then(|id| categories.get(id))
            .cloned()
            .unwrap_or_default()
    };
    let mut found: Vec<(u8, Mention)> = all
        .iter()
        .filter(|c| c.kind.is_text() || c.kind == ChannelKind::GuildVoice)
        .filter(|c| store.can_view(&c.id))
        .filter_map(|c| {
            let name = c.name.as_deref()?;
            let rank = rank(name, &query)?;
            Some((
                rank,
                Mention {
                    label: format!("#{name}"),
                    markup: format!("<#{}>", c.id),
                    detail: category(c.parent_id.as_deref()),
                    kind: MentionKind::Channel,
                },
            ))
        })
        .collect();
    found.sort_by_key(|(rank, _)| *rank);
    found.truncate(MAX_SUGGESTIONS);
    found
        .into_iter()
        .map(|(_, m)| Suggestion::Mention(m))
        .collect()
}

/// The draft with the word being typed replaced by `suggestion`, and the
/// label to remember with its markup for a mention.
pub fn accept(draft: &str, suggestion: &Suggestion) -> (String, Option<(String, String)>) {
    match suggestion {
        Suggestion::Emoji(choice) => (picker::accept(draft, choice), None),
        Suggestion::Mention(mention) => {
            let start = picker::last_word_start(draft);
            (
                format!("{}{} ", &draft[..start], mention.label),
                Some((mention.label.clone(), mention.markup.clone())),
            )
        }
    }
}

/// Replaces picked mentions' labels with their markup, outside code. Only
/// whole labels count: `@friend` in `@friendly` stays as it is.
pub fn expand_mentions(text: &str, picked: &HashMap<String, String>) -> String {
    if picked.is_empty() {
        return text.to_owned();
    }
    // Longest first, so `@Mod Team` wins over `@Mod`.
    let mut labels: Vec<(&String, &String)> = picked.iter().collect();
    labels.sort_by_key(|(label, _)| std::cmp::Reverse(label.len()));
    let mut out = String::with_capacity(text.len());
    // Splitting on backticks alternates outside and inside code, for both
    // inline code and fenced blocks.
    for (i, part) in text.split('`').enumerate() {
        if i > 0 {
            out.push('`');
        }
        if i % 2 == 1 {
            out.push_str(part);
        } else {
            out.push_str(&expand_part(part, &labels));
        }
    }
    out
}

fn expand_part(text: &str, labels: &[(&String, &String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let at_start = out.chars().next_back().is_none_or(char::is_whitespace);
        let found = at_start
            .then(|| {
                labels.iter().find(|(label, _)| {
                    rest.starts_with(label.as_str())
                        && rest[label.len()..]
                            .chars()
                            .next()
                            .is_none_or(|next| !(next.is_alphanumeric() || next == '_'))
                })
            })
            .flatten();
        if let Some((label, markup)) = found {
            out.push_str(markup);
            rest = &rest[label.len()..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

/// Images the suggestions show: custom emoji and avatars.
pub fn wanted_images(suggestions: &[Suggestion]) -> Vec<String> {
    suggestions
        .iter()
        .filter_map(|s| match s {
            Suggestion::Emoji(choice) => choice.image_url(),
            Suggestion::Mention(Mention {
                kind: MentionKind::User(avatar),
                ..
            }) => Some(avatar.clone()),
            Suggestion::Mention(_) => None,
        })
        .collect()
}

/// The suggestion list above the message box. `selected` is the one Tab or
/// Enter takes, moved with the arrow keys.
pub fn view<'a>(
    suggestions: &[Suggestion],
    selected: usize,
    images: &Images,
    tokens: &'a Tokens,
) -> Element<'a, Message> {
    let c = tokens.colors;
    let mut list = Column::new().spacing(2);
    for (i, suggestion) in suggestions.iter().enumerate() {
        let (leading, label, detail): (Element<'a, Message>, String, String) = match suggestion {
            Suggestion::Emoji(choice) => (
                picker::cell(choice, images, tokens, 28.0),
                format!(":{}:", clean(choice.name())),
                match choice {
                    Choice::Custom { server, .. } => {
                        picker::short(&clean(server), MAX_SERVER_CHARS)
                    }
                    Choice::Unicode { .. } => String::new(),
                },
            ),
            Suggestion::Mention(mention) => {
                let leading: Element<'a, Message> = match &mention.kind {
                    MentionKind::User(avatar) => match images.get(avatar) {
                        Some(handle) => image(handle.clone())
                            .width(24)
                            .height(24)
                            .border_radius(12)
                            .into(),
                        None => container(iced::widget::Space::new().width(24).height(24))
                            .style(theme::rounded_panel(c.input, c.text, 12.0))
                            .into(),
                    },
                    MentionKind::Channel => icons::icon(Icon::Hash, 20.0, c.text_muted),
                    MentionKind::Role | MentionKind::Everyone => {
                        text("@").size(tokens.text.size).color(c.text_muted).into()
                    }
                };
                (
                    leading,
                    clean(&mention.label).into_owned(),
                    picker::short(&mention.detail, MAX_SERVER_CHARS),
                )
            }
        };
        list = list.push(
            button(
                row![
                    container(leading).center(28),
                    text(label).size(tokens.text.small).width(Fill),
                    text(detail)
                        .size(tokens.text.small - 2.0)
                        .color(c.text_muted)
                        .wrapping(iced::widget::text::Wrapping::None),
                ]
                .spacing(8)
                .align_y(Center),
            )
            .width(Fill)
            .padding([4, 12])
            .style(theme::nav_button(c, 20.0, i == selected))
            .on_press(Message::Chat(Msg::AcceptSuggestion(suggestion.clone()))),
        );
    }
    container(list)
        .padding(8)
        .width(Fill)
        .style(theme::elevated(c, c.sidebar, tokens.shape.radius))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_is_being_typed() {
        assert_eq!(typed("hey @fri"), Some(('@', "fri")));
        assert_eq!(typed("@"), Some(('@', "")));
        assert_eq!(typed("see #gen"), Some(('#', "gen")));
        assert_eq!(typed("mail a@b"), None, "only at the start of a word");
        assert_eq!(typed("hey @friend "), None, "done once a space follows");
        assert_eq!(typed("\u{3000}#gen"), Some(('#', "gen")));
    }

    fn mention(label: &str, markup: &str) -> Suggestion {
        Suggestion::Mention(Mention {
            label: label.into(),
            markup: markup.into(),
            detail: String::new(),
            kind: MentionKind::Role,
        })
    }

    #[test]
    fn accepting_inserts_the_label_and_remembers_it() {
        let (draft, picked) = accept("hi @fr", &mention("@friend", "<@5>"));
        assert_eq!(draft, "hi @friend ");
        assert_eq!(picked, Some(("@friend".into(), "<@5>".into())));
    }

    #[test]
    fn picked_mentions_expand_when_sending() {
        let picked: HashMap<String, String> = [
            ("@friend".to_owned(), "<@5>".to_owned()),
            ("@Mod".to_owned(), "<@&7>".to_owned()),
            ("@Mod Team".to_owned(), "<@&8>".to_owned()),
            ("#general".to_owned(), "<#11>".to_owned()),
        ]
        .into();
        assert_eq!(
            expand_mentions("@friend see #general, @Mod Team!", &picked),
            "<@5> see <#11>, <@&8>!"
        );
        assert_eq!(
            expand_mentions("@friendly", &picked),
            "@friendly",
            "whole labels only"
        );
        assert_eq!(
            expand_mentions("x@friend", &picked),
            "x@friend",
            "word start only"
        );
        assert_eq!(
            expand_mentions("`@friend` and ```\n@friend\n``` but @friend", &picked),
            "`@friend` and ```\n@friend\n``` but <@5>",
            "not inside code"
        );
        assert_eq!(expand_mentions("@friend", &HashMap::new()), "@friend");
    }
}
