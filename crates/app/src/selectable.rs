//! Rich text that can be selected with the mouse and copied.
//!
//! iced 0.14 can only select text inside inputs, so this replaces
//! `rich_text` for message text. It keeps one paragraph per `\n`-separated
//! line and stacks them itself: iced's `hit_test` only reports a byte offset
//! within a line, so knowing which line was hit has to come from our own
//! layout. The selection is drawn by splitting spans at its edges and
//! filling the selected pieces' bounds, the same way iced draws span
//! backgrounds.

use std::time::{Duration, Instant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::text::{self, Paragraph as _, Renderer as _};
use iced::advanced::widget::{tree, Tree, Widget};
use iced::advanced::{clipboard, mouse, renderer, Clipboard, Shell};
use iced::keyboard::{self, Key};
use iced::widget::text::{LineHeight, Shaping, Span, Wrapping};
use iced::{
    alignment, Color, Element, Event, Font, Length, Pixels, Point, Rectangle, Size, Vector,
};
use unicode_segmentation::UnicodeSegmentation;

type Renderer = iced::Renderer;
type Paragraph = <Renderer as text::Renderer>::Paragraph;
type Spans<Link> = Vec<Span<'static, Link, Font>>;

/// Two clicks closer together than this count as a double click.
const MULTI_CLICK: Duration = Duration::from_millis(400);

/// A position in the text: a line and a byte offset within it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
struct Pos {
    line: usize,
    byte: usize,
}

pub struct Selectable<'a, Link, Message> {
    lines: Vec<Vec<Span<'a, Link, Font>>>,
    size: f32,
    color: Color,
    selection: Color,
    on_link: Option<Box<dyn Fn(Link) -> Message + 'a>>,
}

impl<'a, Link: Clone + 'static, Message> Selectable<'a, Link, Message> {
    pub fn new(spans: Vec<Span<'a, Link, Font>>) -> Self {
        Self {
            lines: split_lines(spans),
            size: 16.0,
            color: Color::WHITE,
            selection: Color::from_rgba(0.5, 0.5, 1.0, 0.35),
            on_link: None,
        }
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// The colour of text whose span doesn't set one.
    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    /// The colour drawn behind selected text.
    pub fn selection(mut self, color: Color) -> Self {
        self.selection = color;
        self
    }

    pub fn on_link(mut self, on_link: impl Fn(Link) -> Message + 'a) -> Self {
        self.on_link = Some(Box::new(on_link));
        self
    }
}

struct Line<Link> {
    /// The spans as given, to notice when the text changes.
    base: Vec<Span<'static, Link, Font>>,
    /// The spans laid out, split at the selection edges.
    shown: Vec<Span<'static, Link, Font>>,
    /// For each shown span: the base span it came from, and whether it's
    /// selected.
    origin: Vec<(usize, bool)>,
    selected: Option<(usize, usize)>,
    paragraph: Paragraph,
    top: f32,
    height: f32,
}

struct State<Link> {
    lines: Vec<Line<Link>>,
    /// Where the drag started, and where it is now.
    anchor: Pos,
    focus: Pos,
    dragging: bool,
    pressed_link: Option<(usize, usize)>,
    hovered_link: Option<(usize, usize)>,
    last_click: Option<(Instant, Pos, u8)>,
}

impl<Link> State<Link> {
    fn has_selection(&self) -> bool {
        self.anchor != self.focus
    }

    fn range(&self) -> (Pos, Pos) {
        (self.anchor.min(self.focus), self.anchor.max(self.focus))
    }

    fn text(&self, line: usize) -> String {
        self.lines[line]
            .base
            .iter()
            .map(|s| s.text.as_ref())
            .collect()
    }

    fn end(&self) -> Pos {
        let line = self.lines.len().saturating_sub(1);
        Pos {
            line,
            byte: if self.lines.is_empty() {
                0
            } else {
                self.text(line).len()
            },
        }
    }

    /// The text position under `point` (relative to the widget), clamped
    /// into the text.
    fn hit(&self, point: Point) -> Pos {
        if self.lines.is_empty() || point.y < 0.0 {
            return Pos::default();
        }
        let Some(line) = self.lines.iter().position(|l| point.y < l.top + l.height) else {
            return self.end();
        };
        let l = &self.lines[line];
        let local = Point::new(point.x.max(0.0), point.y - l.top);
        let byte = match l.paragraph.hit_test(local) {
            Some(text::Hit::CharOffset(byte)) => byte,
            None => 0,
        };
        let text = self.text(line);
        Pos {
            line,
            byte: floor_boundary(&text, byte.min(text.len())),
        }
    }

    fn link_at(&self, point: Point) -> Option<(usize, usize)> {
        let line = self
            .lines
            .iter()
            .position(|l| point.y >= l.top && point.y < l.top + l.height)?;
        let l = &self.lines[line];
        let shown = l.paragraph.hit_span(Point::new(point.x, point.y - l.top))?;
        let (base, _) = *l.origin.get(shown)?;
        l.base.get(base)?.link.as_ref()?;
        Some((line, base))
    }

    fn selected_text(&self) -> String {
        let lines: Vec<String> = (0..self.lines.len()).map(|i| self.text(i)).collect();
        let (start, end) = self.range();
        selected_text(&lines, start, end)
    }
}

impl<Link, Message> Widget<Message, iced::Theme, Renderer> for Selectable<'_, Link, Message>
where
    Link: Clone + PartialEq + 'static,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State<Link>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::<Link> {
            lines: Vec::new(),
            anchor: Pos::default(),
            focus: Pos::default(),
            dragging: false,
            pressed_link: None,
            hovered_link: None,
            last_click: None,
        })
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State<Link>>();
        let max = limits.max();
        let size = Pixels(self.size);
        let line_height = LineHeight::default();

        // New text (an edit) drops the old selection, which may not fit it.
        let changed = state.lines.len() != self.lines.len()
            || state
                .lines
                .iter()
                .zip(&self.lines)
                .any(|(old, new)| old.base != *new);
        if changed {
            state.lines = self
                .lines
                .iter()
                .map(|spans| Line {
                    base: spans.iter().cloned().map(Span::to_static).collect(),
                    shown: Vec::new(),
                    origin: Vec::new(),
                    selected: None,
                    paragraph: Paragraph::default(),
                    top: 0.0,
                    height: 0.0,
                })
                .collect();
            state.anchor = Pos::default();
            state.focus = Pos::default();
            state.dragging = false;
        }

        let (start, end) = state.range();
        let has_selection = state.has_selection();
        let mut top = 0.0;
        let mut width: f32 = 0.0;
        for (index, line) in state.lines.iter_mut().enumerate() {
            let len: usize = line.base.iter().map(|s| s.text.len()).sum();
            let selected = if has_selection {
                line_range(index, len, start, end)
            } else {
                None
            };
            if changed || selected != line.selected || line.shown.is_empty() {
                let (shown, origin) = split_at_selection(&line.base, selected);
                line.paragraph =
                    Paragraph::with_spans(text_of(shown.as_slice(), max.width, size, line_height));
                line.shown = shown;
                line.origin = origin;
                line.selected = selected;
            } else if line
                .paragraph
                .compare(text_of((), max.width, size, line_height))
                != text::Difference::None
            {
                line.paragraph = Paragraph::with_spans(text_of(
                    line.shown.as_slice(),
                    max.width,
                    size,
                    line_height,
                ));
            }
            let bounds = line.paragraph.min_bounds();
            line.top = top;
            // An empty line still takes up a line.
            line.height = bounds.height.max(line_height.to_absolute(size).0);
            top += line.height;
            width = width.max(bounds.width);
        }
        layout::Node::new(limits.resolve(Length::Shrink, Length::Shrink, Size::new(width, top)))
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if !bounds.intersects(viewport) {
            return;
        }
        let state = tree.state.downcast_ref::<State<Link>>();
        for (line_index, line) in state.lines.iter().enumerate() {
            let origin = bounds.position() + Vector::new(0.0, line.top);
            let translation = origin - Point::ORIGIN;
            for (index, span) in line.shown.iter().enumerate() {
                let (base, selected) = line.origin[index];
                let hovered = state.hovered_link == Some((line_index, base));
                if span.highlight.is_none()
                    && !selected
                    && !span.underline
                    && !span.strikethrough
                    && !hovered
                {
                    continue;
                }
                let regions = line.paragraph.span_bounds(index);
                if let Some(highlight) = span.highlight {
                    for region in &regions {
                        let padded = Rectangle::new(
                            region.position() - Vector::new(span.padding.left, span.padding.top),
                            region.size() + Size::new(span.padding.x(), span.padding.y()),
                        );
                        renderer::Renderer::fill_quad(
                            renderer,
                            renderer::Quad {
                                bounds: padded + translation,
                                border: highlight.border,
                                ..renderer::Quad::default()
                            },
                            highlight.background,
                        );
                    }
                }
                if selected {
                    for region in &regions {
                        renderer::Renderer::fill_quad(
                            renderer,
                            renderer::Quad {
                                bounds: *region + translation,
                                ..renderer::Quad::default()
                            },
                            self.selection,
                        );
                    }
                }
                if span.underline || span.strikethrough || hovered {
                    let size = span.size.map_or(self.size, |s| s.0);
                    let line_height = LineHeight::default().to_absolute(Pixels(size)).0;
                    let color = span.color.unwrap_or(self.color);
                    let baseline = size + (line_height - size) / 2.0;
                    for region in &regions {
                        let mut mark = |y: f32| {
                            renderer::Renderer::fill_quad(
                                renderer,
                                renderer::Quad {
                                    bounds: Rectangle::new(
                                        region.position() + translation + Vector::new(0.0, y),
                                        Size::new(region.width, 1.0),
                                    ),
                                    ..renderer::Quad::default()
                                },
                                color,
                            );
                        };
                        if span.underline || hovered {
                            mark(baseline - size * 0.08);
                        }
                        if span.strikethrough {
                            mark(baseline - size / 2.0);
                        }
                    }
                }
            }
            renderer.fill_paragraph(&line.paragraph, origin, self.color, *viewport);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State<Link>>();
        let bounds = layout.bounds();
        let local = cursor
            .position()
            .map(|p| p - Vector::new(bounds.x, bounds.y));
        let inside = cursor.is_over(bounds);

        match event {
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let hovered = local.filter(|_| inside).and_then(|p| state.link_at(p));
                if hovered != state.hovered_link {
                    state.hovered_link = hovered;
                    shell.request_redraw();
                }
                if state.dragging {
                    if let Some(point) = local {
                        let focus = state.hit(point);
                        if focus != state.focus {
                            state.focus = focus;
                            shell.invalidate_layout();
                            shell.request_redraw();
                        }
                    }
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let Some(point) = local.filter(|_| inside) else {
                    // A click anywhere else drops this selection, so only
                    // one piece of text is ever selected.
                    if state.has_selection() {
                        state.anchor = state.focus;
                        shell.invalidate_layout();
                        shell.request_redraw();
                    }
                    return;
                };
                let pos = state.hit(point);
                let now = Instant::now();
                let clicks = match state.last_click {
                    Some((at, last, n)) if now - at < MULTI_CLICK && last == pos => n % 3 + 1,
                    _ => 1,
                };
                state.last_click = Some((now, pos, clicks));
                state.pressed_link = state.link_at(point);
                match clicks {
                    2 => {
                        let (start, end) = word_at(&state.text(pos.line), pos.byte);
                        state.anchor = Pos {
                            line: pos.line,
                            byte: start,
                        };
                        state.focus = Pos {
                            line: pos.line,
                            byte: end,
                        };
                        state.dragging = false;
                    }
                    3 => {
                        state.anchor = Pos::default();
                        state.focus = state.end();
                        state.dragging = false;
                    }
                    _ => {
                        state.anchor = pos;
                        state.focus = pos;
                        state.dragging = true;
                    }
                }
                shell.invalidate_layout();
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.dragging = false;
                let pressed = state.pressed_link.take();
                // A click on a link opens it; a drag that starts on one
                // selects instead.
                if let (Some(pressed), false) = (pressed, state.has_selection()) {
                    if local.filter(|_| inside).and_then(|p| state.link_at(p)) == Some(pressed) {
                        let link = state.lines[pressed.0].base[pressed.1].link.clone();
                        if let (Some(link), Some(on_link)) = (link, &self.on_link) {
                            shell.publish(on_link(link));
                        }
                    }
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. })
                if modifiers.command()
                    && matches!(key.as_ref(), Key::Character("c"))
                    && state.has_selection() =>
            {
                clipboard.write(clipboard::Kind::Standard, state.selected_text());
                shell.capture_event();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<State<Link>>();
        if state.hovered_link.is_some() {
            mouse::Interaction::Pointer
        } else if cursor.is_over(layout.bounds()) || state.dragging {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::None
        }
    }
}

impl<'a, Link, Message> From<Selectable<'a, Link, Message>> for Element<'a, Message>
where
    Link: Clone + PartialEq + 'static,
    Message: 'a,
{
    fn from(widget: Selectable<'a, Link, Message>) -> Self {
        Element::new(widget)
    }
}

fn text_of<T>(
    content: T,
    width: f32,
    size: Pixels,
    line_height: LineHeight,
) -> text::Text<T, Font> {
    text::Text {
        content,
        bounds: Size::new(width, f32::INFINITY),
        size,
        line_height,
        font: crate::theme::FONT,
        align_x: text::Alignment::Default,
        align_y: alignment::Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::Word,
    }
}

/// Splits spans into lines at `\n`, dropping the newlines.
fn split_lines<'a, Link: Clone>(
    spans: Vec<Span<'a, Link, Font>>,
) -> Vec<Vec<Span<'a, Link, Font>>> {
    let mut lines = vec![Vec::new()];
    for span in spans {
        if !span.text.contains('\n') {
            lines.last_mut().expect("never empty").push(span);
            continue;
        }
        let parts: Vec<String> = span.text.split('\n').map(str::to_owned).collect();
        for (i, part) in parts.into_iter().enumerate() {
            if i > 0 {
                lines.push(Vec::new());
            }
            if !part.is_empty() {
                let mut piece = span.clone();
                piece.text = part.into();
                lines.last_mut().expect("never empty").push(piece);
            }
        }
    }
    lines
}

/// The selected byte range within line `index` of length `len`.
fn line_range(index: usize, len: usize, start: Pos, end: Pos) -> Option<(usize, usize)> {
    if index < start.line || index > end.line {
        return None;
    }
    let from = if index == start.line { start.byte } else { 0 };
    let to = if index == end.line { end.byte } else { len };
    (from < to).then_some((from, to.min(len)))
}

/// Splits `spans` at the edges of `selected`, returning the pieces and, for
/// each, the span it came from and whether it's selected.
fn split_at_selection<Link: Clone>(
    spans: &[Span<'static, Link, Font>],
    selected: Option<(usize, usize)>,
) -> (Spans<Link>, Vec<(usize, bool)>) {
    let Some((from, to)) = selected else {
        return (
            spans.to_vec(),
            (0..spans.len()).map(|i| (i, false)).collect(),
        );
    };
    let mut shown = Vec::new();
    let mut origin = Vec::new();
    let mut offset = 0;
    for (index, span) in spans.iter().enumerate() {
        let text = span.text.as_ref();
        let (start, end) = (offset, offset + text.len());
        offset = end;
        let cuts = [start, from.clamp(start, end), to.clamp(start, end), end];
        for (piece, window) in cuts.windows(2).enumerate() {
            let (a, b) = (window[0] - start, window[1] - start);
            if a < b {
                let mut part = span.clone();
                part.text = text[a..b].to_owned().into();
                shown.push(part);
                origin.push((index, piece == 1));
            }
        }
    }
    (shown, origin)
}

fn selected_text(lines: &[String], start: Pos, end: Pos) -> String {
    let mut out = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if index < start.line || index > end.line {
            continue;
        }
        let from = if index == start.line {
            start.byte.min(line.len())
        } else {
            0
        };
        let to = if index == end.line {
            end.byte.min(line.len())
        } else {
            line.len()
        };
        out.push(line.get(from..to.max(from)).unwrap_or_default());
    }
    out.join("\n")
}

/// The word around `byte`, by Unicode word boundaries.
fn word_at(text: &str, byte: usize) -> (usize, usize) {
    let mut last = (byte, byte);
    for (start, word) in text.split_word_bound_indices() {
        let end = start + word.len();
        last = (start, end);
        if byte < end {
            return last;
        }
    }
    last
}

fn floor_boundary(text: &str, mut byte: usize) -> usize {
    while byte > 0 && !text.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(text: &str) -> Span<'static, (), Font> {
        Span::new(text.to_owned())
    }

    fn texts<'a>(spans: &'a [Span<'static, (), Font>]) -> Vec<&'a str> {
        spans.iter().map(|s| s.text.as_ref()).collect()
    }

    #[test]
    fn lines_split_at_newlines() {
        let lines = split_lines(vec![span("one\ntwo "), span("three\n\nfive")]);
        let lines: Vec<Vec<&str>> = lines.iter().map(|l| texts(l)).collect();
        assert_eq!(
            lines,
            vec![vec!["one"], vec!["two ", "three"], vec![], vec!["five"]]
        );
    }

    #[test]
    fn selection_splits_spans_at_its_edges() {
        let spans = vec![span("hello "), span("world")];
        let (shown, origin) = split_at_selection(&spans, Some((3, 8)));
        assert_eq!(texts(&shown), vec!["hel", "lo ", "wo", "rld"]);
        assert_eq!(origin, vec![(0, false), (0, true), (1, true), (1, false)]);

        let (shown, origin) = split_at_selection(&spans, None);
        assert_eq!(texts(&shown), vec!["hello ", "world"]);
        assert!(origin.iter().all(|(_, selected)| !selected));
    }

    #[test]
    fn selection_ranges_per_line() {
        let start = Pos { line: 0, byte: 2 };
        let end = Pos { line: 2, byte: 3 };
        assert_eq!(line_range(0, 5, start, end), Some((2, 5)));
        assert_eq!(line_range(1, 4, start, end), Some((0, 4)));
        assert_eq!(line_range(2, 6, start, end), Some((0, 3)));
        assert_eq!(line_range(3, 6, start, end), None);
        assert_eq!(
            line_range(1, 0, start, end),
            None,
            "empty lines draw nothing"
        );
    }

    #[test]
    fn copied_text_keeps_line_breaks() {
        let lines = vec![
            "first line".to_owned(),
            "second".to_owned(),
            "third".to_owned(),
        ];
        let text = selected_text(&lines, Pos { line: 0, byte: 6 }, Pos { line: 2, byte: 3 });
        assert_eq!(text, "line\nsecond\nthi");
        let text = selected_text(&lines, Pos { line: 1, byte: 1 }, Pos { line: 1, byte: 4 });
        assert_eq!(text, "eco");
    }

    #[test]
    fn double_click_finds_the_word() {
        let text = "say hello, w\u{f6}rld";
        assert_eq!(word_at(text, 5), (4, 9));
        let (start, end) = word_at(text, 12);
        assert_eq!(&text[start..end], "w\u{f6}rld");
        assert_eq!(word_at("", 0), (0, 0));
    }
}
