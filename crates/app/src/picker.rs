//! The emoji picker and `:` autocomplete in the message box.

use iced::widget::operation::{self, AbsoluteOffset, RelativeOffset};
use iced::widget::scrollable::Viewport;
use iced::widget::Id;
use iced::widget::{
    button, column, container, image, row, scrollable, text, text_input, Column, Space,
};
use iced::{Center, Element, Fill, Task};
use wisp_core::cdn;
use wisp_core::emoji::{self, Group};
use wisp_core::store::Store;
use wisp_core::text::clean;

use crate::app::Message;
use crate::chat::Msg;
use crate::images::Images;
use crate::theme::{self, Tokens};

/// Emoji per row in the picker.
const PER_ROW: usize = 9;
/// Search results shown at most, so a broad search stays quick.
const MAX_RESULTS: usize = 300;
/// Emoji cell size and category heading height in the picker list.
const CELL: f32 = 40.0;
const HEADING_HEIGHT: f32 = 32.0;
/// Extra height built above and below the visible part of the list.
const OVERSCAN: f32 = 200.0;
const GRID: &str = "emoji-grid";
/// Suggestions while typing `:name`.
const MAX_SUGGESTIONS: usize = 8;
/// Characters after `:` before suggestions show, like Discord.
const MIN_QUERY: usize = 2;
const CUSTOM_FETCH: u16 = 48;
/// Size of the picker popup, close to Discord's.
const PICKER_WIDTH: f32 = 440.0;
const PICKER_HEIGHT: f32 = 440.0;

use crate::theme::BOLD;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Server,
    Unicode(Group),
}

const TABS: [(Tab, &str); 10] = [
    (Tab::Server, "Server"),
    (Tab::Unicode(Group::SmileysAndEmotion), "Smileys"),
    (Tab::Unicode(Group::PeopleAndBody), "People"),
    (Tab::Unicode(Group::AnimalsAndNature), "Nature"),
    (Tab::Unicode(Group::FoodAndDrink), "Food"),
    (Tab::Unicode(Group::Activities), "Activities"),
    (Tab::Unicode(Group::TravelAndPlaces), "Travel"),
    (Tab::Unicode(Group::Objects), "Objects"),
    (Tab::Unicode(Group::Symbols), "Symbols"),
    (Tab::Unicode(Group::Flags), "Flags"),
];

pub struct Picker {
    pub open: bool,
    pub search: String,
    /// Scroll position and height of the emoji list, for jumping between
    /// categories and only building what's on screen.
    pub offset: f32,
    pub viewport: f32,
    /// The emoji under the mouse, for the footer preview.
    pub hovered: Option<Choice>,
}

impl Default for Picker {
    fn default() -> Self {
        Self {
            open: false,
            search: String::new(),
            offset: 0.0,
            viewport: 0.0,
            hovered: None,
        }
    }
}

/// One emoji the user can pick, from the picker or a suggestion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    Unicode {
        emoji: &'static str,
        name: &'static str,
    },
    Custom {
        id: String,
        name: String,
    },
}

impl Choice {
    /// What goes into the message box. Custom emoji go in as `:name:` and are
    /// turned into `<:name:id>` when sending, which also rechecks that the
    /// user may still use them.
    pub fn text(&self) -> String {
        match self {
            Self::Unicode { emoji, .. } => (*emoji).to_owned(),
            Self::Custom { name, .. } => format!(":{name}:"),
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Unicode { name, .. } => name,
            Self::Custom { name, .. } => name,
        }
    }

    fn image_url(&self) -> Option<String> {
        match self {
            Self::Custom { id, .. } => cdn::emoji_url(id, CUSTOM_FETCH),
            Self::Unicode { .. } => None,
        }
    }
}

/// The `:name` the user is typing at the end of the draft, without the colon.
pub fn typed_query(draft: &str) -> Option<&str> {
    let start = draft.rfind(char::is_whitespace).map_or(0, |i| i + 1);
    let token = draft[start..].strip_prefix(':')?;
    let is_name = token
        .chars()
        .all(|c| c.is_alphanumeric() || "_-+".contains(c));
    (token.chars().count() >= MIN_QUERY && is_name).then_some(token)
}

/// Replaces the `:name` being typed with the chosen emoji.
pub fn accept(draft: &str, choice: &Choice) -> String {
    let start = draft.rfind(char::is_whitespace).map_or(0, |i| i + 1);
    format!("{}{} ", &draft[..start], choice.text())
}

fn custom_matches(store: &Store, channel_id: &str, query: &str) -> Vec<Choice> {
    let query = query.to_lowercase();
    let mut found: Vec<(bool, Choice)> = store
        .usable_emojis(channel_id)
        .into_iter()
        .filter(|(_, e)| e.name.to_lowercase().contains(&query))
        .map(|(_, e)| {
            let starts = e.name.to_lowercase().starts_with(&query);
            (
                !starts,
                Choice::Custom {
                    id: e.id.clone(),
                    name: e.name.clone(),
                },
            )
        })
        .collect();
    found.sort_by_key(|(contains_only, choice)| (*contains_only, choice.name().len()));
    found.into_iter().map(|(_, choice)| choice).collect()
}

fn unicode_matches(query: &str, limit: usize) -> Vec<Choice> {
    emoji::search(query, limit)
        .into_iter()
        .map(|e| Choice::Unicode {
            emoji: e.emoji,
            name: e.name,
        })
        .collect()
}

/// Suggestions for what's being typed: server emoji first, like Discord.
pub fn suggestions(store: &Store, channel_id: &str, draft: &str) -> Vec<Choice> {
    let Some(query) = typed_query(draft) else {
        return Vec::new();
    };
    let mut choices = custom_matches(store, channel_id, query);
    choices.truncate(MAX_SUGGESTIONS / 2);
    let room = MAX_SUGGESTIONS - choices.len();
    choices.extend(unicode_matches(query, room));
    choices
}

/// One line of the picker's list: a category heading or a row of emoji.
enum Line {
    Heading { label: String, tab: Option<Tab> },
    Row(Vec<Choice>),
}

impl Line {
    fn height(&self) -> f32 {
        match self {
            Self::Heading { .. } => HEADING_HEIGHT,
            Self::Row(_) => CELL,
        }
    }
}

fn tab_choices(store: &Store, channel_id: &str, tab: Tab) -> Vec<Choice> {
    match tab {
        Tab::Server => store
            .usable_emojis(channel_id)
            .into_iter()
            .map(|(_, e)| Choice::Custom {
                id: e.id.clone(),
                name: e.name.clone(),
            })
            .collect(),
        Tab::Unicode(group) => emoji::group(group)
            .map(|e| Choice::Unicode {
                emoji: e.emoji,
                name: e.name,
            })
            .collect(),
    }
}

/// The whole list: every category one after another, like Discord, or the
/// search results when searching.
fn lines(store: &Store, channel_id: &str, picker: &Picker) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut push = |label: String, tab: Option<Tab>, choices: Vec<Choice>| {
        lines.push(Line::Heading { label, tab });
        lines.extend(choices.chunks(PER_ROW).map(|row| Line::Row(row.to_vec())));
    };
    let search = picker.search.trim();
    if !search.is_empty() {
        let mut found = custom_matches(store, channel_id, search);
        found.extend(unicode_matches(search, MAX_RESULTS));
        found.truncate(MAX_RESULTS);
        push("SEARCH RESULTS".into(), None, found);
        return lines;
    }
    for (tab, label) in TABS {
        let choices = tab_choices(store, channel_id, tab);
        // No server emoji to use here: leave the section out, like Discord.
        if choices.is_empty() && tab == Tab::Server {
            continue;
        }
        let label = match tab {
            Tab::Server => "SERVER EMOJI".to_owned(),
            Tab::Unicode(_) => label.to_uppercase(),
        };
        push(label, Some(tab), choices);
    }
    lines
}

/// Where each line starts, from the top of the list.
fn tops(lines: &[Line]) -> Vec<f32> {
    let mut y = 0.0;
    lines
        .iter()
        .map(|line| {
            let top = y;
            y += line.height();
            top
        })
        .collect()
}

/// Lines worth building: the visible ones plus a margin, since iced has to
/// lay out every widget it's given and the full list is ~1,900 emoji.
fn visible(tops: &[f32], lines: &[Line], offset: f32, viewport: f32) -> std::ops::Range<usize> {
    let viewport = if viewport > 0.0 { viewport } else { 400.0 };
    let (from, to) = (offset - OVERSCAN, offset + viewport + OVERSCAN);
    let start = tops
        .iter()
        .zip(lines)
        .position(|(top, line)| top + line.height() >= from)
        .unwrap_or(lines.len());
    let end = tops.iter().position(|top| *top > to).unwrap_or(lines.len());
    start..end.max(start)
}

/// The category the list is scrolled to, for highlighting it.
fn current_tab(lines: &[Line], tops: &[f32], offset: f32) -> Option<Tab> {
    lines
        .iter()
        .zip(tops)
        .filter(|(_, top)| **top <= offset + 1.0)
        .filter_map(|(line, _)| match line {
            Line::Heading { tab, .. } => *tab,
            Line::Row(_) => None,
        })
        .next_back()
}

/// Scrolls the list so a category's heading is at the top.
pub fn jump_to(store: &Store, channel_id: &str, picker: &mut Picker, tab: Tab) -> Task<Message> {
    picker.search.clear();
    let lines = lines(store, channel_id, picker);
    let tops = tops(&lines);
    let target = lines
        .iter()
        .zip(&tops)
        .find_map(|(line, top)| match line {
            Line::Heading { tab: Some(t), .. } if *t == tab => Some(*top),
            _ => None,
        })
        .unwrap_or(0.0);
    picker.offset = target;
    operation::scroll_to(Id::new(GRID), AbsoluteOffset { x: 0.0, y: target })
}

/// Back to the top, for when the search changes what's listed.
pub fn reset_scroll(picker: &mut Picker) -> Task<Message> {
    picker.offset = 0.0;
    operation::snap_to(Id::new(GRID), RelativeOffset::START)
}

pub fn scrolled(picker: &mut Picker, viewport: Viewport) {
    picker.offset = viewport.absolute_offset().y;
    picker.viewport = viewport.bounds().height;
}

/// Custom emoji images the picker or suggestions need. Only what's on screen
/// in the picker, not every server emoji.
pub fn wanted_images(store: &Store, channel_id: &str, picker: &Picker, draft: &str) -> Vec<String> {
    let mut choices = suggestions(store, channel_id, draft);
    if picker.open {
        let lines = lines(store, channel_id, picker);
        let tops = tops(&lines);
        for line in &lines[visible(&tops, &lines, picker.offset, picker.viewport)] {
            if let Line::Row(row) = line {
                choices.extend(row.iter().cloned());
            }
        }
    }
    choices.iter().filter_map(Choice::image_url).collect()
}

fn cell<'a>(
    choice: &Choice,
    images: &Images,
    tokens: &'a Tokens,
    size: f32,
) -> Element<'a, Message> {
    match choice {
        Choice::Unicode { emoji, .. } => text(*emoji).size(size * 0.75).into(),
        Choice::Custom { name, .. } => {
            match choice.image_url().and_then(|url| images.get(&url).cloned()) {
                Some(handle) => image(handle).width(size * 0.8).height(size * 0.8).into(),
                None => text(format!(":{}:", clean(name)))
                    .size(tokens.text.small - 3.0)
                    .color(tokens.colors.text_muted)
                    .into(),
            }
        }
    }
}

pub fn view<'a>(
    store: &Store,
    channel_id: &str,
    picker: &'a Picker,
    images: &Images,
    tokens: &'a Tokens,
) -> Element<'a, Message> {
    let c = tokens.colors;
    let s = tokens.shape;
    let searching = !picker.search.trim().is_empty();
    let lines = lines(store, channel_id, picker);
    let tops = tops(&lines);
    let current = current_tab(&lines, &tops, picker.offset);
    let has_server_emoji = lines.iter().any(|line| {
        matches!(
            line,
            Line::Heading {
                tab: Some(Tab::Server),
                ..
            }
        )
    });

    // Categories down the left, shown as an emoji like Discord's sidebar.
    // Clicking one scrolls the list to it; the one in view is highlighted.
    let mut categories = Column::new().spacing(4).padding([8, 6]).align_x(Center);
    for (tab, label) in TABS {
        if tab == Tab::Server && !has_server_emoji {
            continue;
        }
        let selected = !searching && current == Some(tab);
        let face: Element<'a, Message> = match tab {
            Tab::Server => crate::icons::icon(crate::icons::Icon::Chat, 20.0, c.text_muted),
            Tab::Unicode(group) => text(group_emoji(group)).size(20).into(),
        };
        categories = categories.push(iced::widget::tooltip(
            button(container(face).center(Fill))
                .width(36)
                .height(36)
                .padding(0)
                .style(theme::nav_button(c, 18.0, selected))
                .on_press(Message::Chat(Msg::PickerTab(tab))),
            container(text(label).size(tokens.text.small))
                .padding([4, 8])
                .style(theme::tooltip(c)),
            iced::widget::tooltip::Position::Right,
        ));
    }

    // Only the lines near the visible area are built; spacers above and below
    // keep the list its full height, so the scrollbar stays right.
    let range = visible(&tops, &lines, picker.offset, picker.viewport);
    let total: f32 = lines.iter().map(Line::height).sum();
    let above = tops.get(range.start).copied().unwrap_or(total);
    let below = total - tops.get(range.end).copied().unwrap_or(total);
    let mut grid = Column::new().spacing(0).padding([0, 8]);
    grid = grid.push(Space::new().height(above));
    for line in &lines[range] {
        grid = grid.push(match line {
            Line::Heading { label, .. } => Element::from(
                container(text(label.clone()).size(12).font(BOLD).color(c.text_muted))
                    .height(HEADING_HEIGHT)
                    .padding([0, 4])
                    .align_y(iced::alignment::Vertical::Bottom),
            ),
            Line::Row(row_choices) => {
                let mut line = row![].spacing(0).height(CELL);
                for choice in row_choices {
                    line = line.push(
                        iced::widget::mouse_area(
                            button(container(cell(choice, images, tokens, CELL)).center(Fill))
                                .width(CELL)
                                .height(CELL)
                                .padding(0)
                                .style(theme::nav_button(c, s.radius / 2.0, false))
                                .on_press(Message::Chat(Msg::PickEmoji(choice.clone()))),
                        )
                        .on_enter(Message::Chat(Msg::PickerHover(choice.clone()))),
                    );
                }
                line.into()
            }
        });
    }
    grid = grid.push(Space::new().height(below));
    if searching && lines.len() <= 1 {
        grid = grid.push(
            container(
                text("No emoji found.")
                    .size(tokens.text.small)
                    .color(c.text_muted),
            )
            .padding([8, 4]),
        );
    }

    // Shows what's under the mouse, like Discord's footer.
    let footer: Element<'a, Message> = match &picker.hovered {
        Some(choice) => row![
            container(cell(choice, images, tokens, 32.0)).center(32),
            text(format!(":{}:", clean(choice.name())))
                .size(tokens.text.size)
                .font(BOLD)
                .color(c.text_strong),
        ]
        .spacing(10)
        .align_y(Center)
        .into(),
        None => text("Pick an emoji")
            .size(tokens.text.small)
            .color(c.text_muted)
            .into(),
    };

    container(column![
        container(
            text_input("Find the perfect emoji", &picker.search)
                .on_input(|value| Message::Chat(Msg::PickerSearch(value)))
                .padding([10, 16])
                .size(tokens.text.small + 1.0)
                .style(theme::search_bar(c)),
        )
        .padding(12),
        container(Space::new().width(Fill).height(1)).style(theme::panel(c.divider, c.text)),
        row![
            container(scrollable(categories).height(Fill))
                .width(48)
                .height(Fill)
                .style(theme::panel(c.user_panel, c.text)),
            scrollable(grid)
                .id(Id::new(GRID))
                .on_scroll(|viewport| Message::Chat(Msg::PickerScrolled(viewport)))
                .height(Fill)
                .width(Fill),
        ]
        .height(Fill),
        container(footer)
            .height(48)
            .padding([0, 12])
            .align_y(Center)
            .width(Fill)
            .style(theme::panel(c.user_panel, c.text)),
    ])
    .width(PICKER_WIDTH)
    .height(PICKER_HEIGHT)
    .clip(true)
    .style(theme::elevated(c, c.sidebar, s.radius))
    .into()
}

/// A representative emoji for each category, as Discord's picker shows.
fn group_emoji(group: Group) -> &'static str {
    match group {
        Group::SmileysAndEmotion => "\u{1F600}",
        Group::PeopleAndBody => "\u{1F44B}",
        Group::AnimalsAndNature => "\u{1F43B}",
        Group::FoodAndDrink => "\u{1F354}",
        Group::Activities => "\u{26BD}",
        Group::TravelAndPlaces => "\u{1F697}",
        Group::Objects => "\u{1F4A1}",
        Group::Symbols => "\u{2764}\u{FE0F}",
        Group::Flags => "\u{1F3C1}",
    }
}

pub fn suggestions_view<'a>(
    choices: &[Choice],
    images: &Images,
    tokens: &'a Tokens,
) -> Element<'a, Message> {
    let c = tokens.colors;
    let mut list = Column::new().spacing(2);
    for (i, choice) in choices.iter().enumerate() {
        let hint = if i == 0 { "Enter" } else { "" };
        list = list.push(
            button(
                row![
                    container(cell(choice, images, tokens, 28.0)).center(28),
                    text(format!(":{}:", clean(choice.name())))
                        .size(tokens.text.small)
                        .width(Fill),
                    text(hint).size(tokens.text.small - 2.0).color(c.text_muted),
                ]
                .spacing(8)
                .align_y(Center),
            )
            .width(Fill)
            .padding([4, 12])
            .style(theme::nav_button(c, 20.0, i == 0))
            .on_press(Message::Chat(Msg::AcceptSuggestion(choice.clone()))),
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
    fn finds_the_name_being_typed() {
        assert_eq!(typed_query("hello :so"), Some("so"));
        assert_eq!(typed_query(":thumbs"), Some("thumbs"));
        assert_eq!(typed_query("hello :s"), None, "needs two characters");
        assert_eq!(typed_query("hello :sob: "), None, "finished already");
        assert_eq!(typed_query("10:30"), None, "not at a word start");
        assert_eq!(typed_query("see :so x"), None, "cursor moved on");
    }

    fn headings(lines: &[Line]) -> Vec<Option<Tab>> {
        lines
            .iter()
            .filter_map(|line| match line {
                Line::Heading { tab, .. } => Some(*tab),
                Line::Row(_) => None,
            })
            .collect()
    }

    #[test]
    fn categories_follow_each_other_in_one_list() {
        let store = Store::new();
        let lines = lines(&store, "1", &Picker::default());
        let expected: Vec<Option<Tab>> = TABS
            .iter()
            .filter(|(tab, _)| *tab != Tab::Server)
            .map(|(tab, _)| Some(*tab))
            .collect();
        assert_eq!(
            headings(&lines),
            expected,
            "no server section without server emoji"
        );
        let tops = tops(&lines);
        assert!(tops.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn jumping_and_highlighting_agree() {
        let store = Store::new();
        let mut picker = Picker::default();
        let people = Tab::Unicode(Group::PeopleAndBody);
        let _ = jump_to(&store, "1", &mut picker, people);
        assert!(picker.offset > 0.0);
        let lines = lines(&store, "1", &picker);
        let tops = tops(&lines);
        assert_eq!(current_tab(&lines, &tops, picker.offset), Some(people));
        assert_eq!(
            current_tab(&lines, &tops, 0.0),
            Some(Tab::Unicode(Group::SmileysAndEmotion))
        );
    }

    #[test]
    fn only_lines_near_the_view_are_built() {
        let store = Store::new();
        let lines = lines(&store, "1", &Picker::default());
        let tops = tops(&lines);
        let top = visible(&tops, &lines, 0.0, 300.0);
        assert_eq!(top.start, 0);
        assert!(
            top.end < lines.len() / 4,
            "a small window, not all {} lines",
            lines.len()
        );
        let further = visible(&tops, &lines, 2000.0, 300.0);
        assert!(further.start > 0 && further.end > further.start);
    }

    #[test]
    fn searching_shows_one_results_section() {
        let store = Store::new();
        let picker = Picker {
            search: "sob".into(),
            ..Picker::default()
        };
        let lines = lines(&store, "1", &picker);
        assert_eq!(headings(&lines), [None]);
        assert!(
            matches!(&lines[1], Line::Row(row) if row[0] == Choice::Unicode { emoji: "\u{1F62D}", name: "sob" })
        );
    }

    #[test]
    fn accepting_replaces_only_the_query() {
        let sob = Choice::Unicode {
            emoji: "\u{1F62D}",
            name: "sob",
        };
        assert_eq!(accept("why :so", &sob), "why \u{1F62D} ");
        let blob = Choice::Custom {
            id: "1".into(),
            name: "blob".into(),
        };
        assert_eq!(accept(":bl", &blob), ":blob: ");
    }
}
