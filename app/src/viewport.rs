// SPDX-License-Identifier: GPL-2.0-only
//! The iced widget owns geometry and input hit testing. The application owns
//! the document. Layout keeps only visible logical lines and their wrapped
//! glyphs. iced retains weak references to paragraphs until the frame is drawn.
//!
//! Line numbers and offsets into the rope are zero-based scalar indices.
//! Within each shaped line cosmic-text uses UTF-8 bytes. Screen coordinates
//! are in logical pixels relative to the editor, including the gutter.
//! Pointer coordinates need the horizontal scroll offset exactly once.
//! Keyboard navigation already uses the unscrolled paragraph coordinates.
use super::{Colors, Document, Msg, Prefs};
use iced::advanced::{
    Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, renderer, text,
    text::{Paragraph as _, Renderer as _},
    widget::{Tree, tree},
};
use iced::{
    Color, Font, Length, Pixels, Point, Rectangle, Renderer, Size, Theme, alignment, keyboard,
};
use iced::{Event, event::Status};
use iced_graphics::text::{Paragraph, cosmic_text::Cursor};

pub struct Editor<'a> {
    pub doc: &'a Document,
    pub prefs: &'a Prefs,
    pub colors: &'a Colors,
    pub python: bool,
    pub active: bool,
}
fn highlight<'a>(s: &'a str, c: &Colors) -> Vec<text::Span<'a, ()>> {
    static TOKENS: std::sync::LazyLock<Option<regex::Regex>> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r##"#[^\n]*|'(?:\\.|[^'\\])*'|"(?:\\.|[^"\\])*""##).ok()
    });
    let Some(tokens) = TOKENS.as_ref() else {
        return vec![text::Span::new(s)];
    };
    let mut spans = Vec::new();
    let mut start = 0;
    for m in tokens.find_iter(s) {
        if m.start() > start {
            spans.push(text::Span::new(&s[start..m.start()]));
        }
        let color = if m.as_str().starts_with('#') {
            c.muted
        } else {
            c.accent
        };
        spans.push(text::Span::new(m.as_str()).color(color));
        start = m.end();
    }
    if start < s.len() {
        spans.push(text::Span::new(&s[start..]));
    }
    spans
}
// Tiny-skia clips by layer. Repainting an entire paragraph in selection
// ink would darken unselected words and scale poorly on wrapped lines.
fn selected_spans<'a>(
    s: &'a str,
    spans: Vec<text::Span<'a, ()>>,
    range: std::ops::Range<usize>,
    ink: Color,
) -> Vec<text::Span<'a, ()>> {
    let mut result = Vec::new();
    let mut offset = 0;
    for span in spans {
        let end = offset + span.text.len();
        let a = range.start.clamp(offset, end);
        let b = range.end.clamp(a, end);
        for (start, stop, color) in [
            (offset, a, span.color),
            (a, b, Some(ink)),
            (b, end, span.color),
        ] {
            if start < stop {
                let mut piece = text::Span::new(&s[start..stop]);
                piece.color = color;
                result.push(piece);
            }
        }
        offset = end;
    }
    result
}
/// Rich layout can split one LF-delimited rope line at Unicode paragraph
/// separators. Each rendered paragraph restarts its byte offsets at zero
/// and omits the separator. Keep this map only for affected lines.
struct SplitSource {
    text: String,
    starts: Vec<usize>,
}

impl SplitSource {
    fn new(text: String, p: &Paragraph) -> Self {
        let mut starts = Vec::with_capacity(p.buffer().lines.len());
        let mut start = 0;
        for line in &p.buffer().lines {
            starts.push(start);
            start = (start + line.text().len()).min(text.len());
            if let Some(separator) = text.get(start..).and_then(|s| s.chars().next()) {
                start += separator.len_utf8();
            }
        }
        Self { text, starts }
    }
}

/// One logical line, possibly covering several visual rows.
struct Line {
    revision: u64,
    end: usize,
    selected: std::ops::Range<usize>,
    n: usize,
    start: usize,
    // Most paragraphs already own the complete line. Keep a separate
    // source only if rich text split it at a Unicode paragraph separator.
    source: Option<std::sync::Arc<SplitSource>>,
    p: Paragraph,
    // Use a scalar offset and a point relative to this paragraph. Both
    // survive scrolling and edits before this line.
    caret_cache: std::cell::Cell<Option<(usize, Point)>>,
    // The paragraph is immutable. Verify visual cluster ordering once,
    // only for long lines that actually receive the caret.
    ordered: std::cell::Cell<Option<bool>>,
    y: f32,
    h: f32,
}
impl Line {
    /// Keep a cached row only if both scalar offsets still fit the document.
    fn shift(&mut self, delta: isize, limit: usize) -> bool {
        let (Some(start), Some(end)) = (
            self.start.checked_add_signed(delta),
            self.end.checked_add_signed(delta),
        ) else {
            return false;
        };
        if start > end || end > limit {
            return false;
        }
        self.start = start;
        self.end = end;
        true
    }

    fn text(&self) -> &str {
        self.source
            .as_ref()
            .map_or_else(|| Self::paragraph_text(&self.p), |s| s.text.as_str())
    }
    fn paragraph_text(p: &Paragraph) -> &str {
        p.buffer().lines.first().map_or("", |line| line.text())
    }
    fn byte(&self, offset: usize) -> usize {
        if offset >= self.end {
            return self.text().len();
        }
        let left = offset.saturating_sub(self.start);
        if self.end - self.start == self.text().len() {
            return left;
        }
        // Use the nearest end for a cache miss. nth_back(0) is the
        // beginning of the last scalar, one position before row.end.
        let right = self.end - offset - 1;
        if left.min(right) > 48 {
            return ropey::str_utils::char_to_byte_idx(self.text(), left);
        }
        let mut chars = self.text().char_indices();
        let boundary = if right < left {
            chars.nth_back(right)
        } else {
            chars.nth(left)
        };
        boundary.map_or(self.text().len(), |(i, _)| i)
    }
    fn cursor(&self, byte: usize) -> Cursor {
        let Some(source) = &self.source else {
            return Cursor::new(0, byte);
        };
        let Some(line) = source
            .starts
            .partition_point(|&start| start <= byte)
            .checked_sub(1)
        else {
            return Cursor::new(0, 0);
        };
        // A trailing separator can be omitted from the final paragraph.
        let index = (byte - source.starts[line]).min(self.p.buffer().lines[line].text().len());
        Cursor::new(line, index)
    }
    fn hit(&self, x: f32, y: f32) -> usize {
        // iced's hit_test drops the paragraph number. Retain it when
        // converting the renderer's local byte index back to a rope offset.
        let at = self
            .p
            .buffer()
            .hit(x.max(0.), (y - self.y).clamp(0., self.h - 0.1))
            .and_then(|hit| {
                let base = match &self.source {
                    Some(source) => *source.starts.get(hit.line)?,
                    None => 0,
                };
                base.checked_add(hit.index)
            })
            .filter(|&at| self.text().is_char_boundary(at))
            .unwrap_or(0);
        if self.end - self.start == self.text().len() {
            self.start + at
        } else if at > self.text().len() / 2 {
            self.end - self.text()[at..].chars().count()
        } else {
            self.start + self.text()[..at].chars().count()
        }
    }
    fn caret(&self, pos: usize) -> Point {
        let offset = pos.saturating_sub(self.start);
        let mut pt = match self.caret_cache.get() {
            Some((at, point)) if at == offset => point,
            _ => {
                let point = self.local_caret(self.byte(pos));
                self.caret_cache.set(Some((offset, point)));
                point
            }
        };
        pt.y += self.y;
        pt
    }
    fn local_caret(&self, b: usize) -> Point {
        if self.source.is_none() && self.text().len() >= 1024 {
            if let Some(point) = self.ordered_caret(b) {
                return point;
            }
        }
        self.scan_caret(b)
    }
    /// Reuse the renderer's run and glyph arrays as a search index.
    /// No second copy of positions is kept. Reject reordered or clipped
    /// runs and use the exact scan for gaps and end-of-line boundaries.
    fn ordered_caret(&self, b: usize) -> Option<Point> {
        let buffer = self.p.buffer();
        let [line] = buffer.lines.as_slice() else {
            return None;
        };
        let rows = line.layout_opt().as_ref()?;
        if !self.ordered.get().unwrap_or_else(|| {
            let mut last = 0;
            let mut runs = buffer.layout_runs();
            let sorted = rows.iter().all(|row| {
                !row.glyphs.is_empty()
                    && runs
                        .next()
                        .is_some_and(|run| std::ptr::eq(run.glyphs, row.glyphs.as_slice()))
                    && row.glyphs.iter().all(|g| {
                        let ok = g.end >= last;
                        last = g.end;
                        ok
                    })
            });
            self.ordered.set(Some(sorted));
            sorted
        }) {
            return None;
        }
        let i = rows.partition_point(|row| row.glyphs.last().is_some_and(|glyph| glyph.end <= b));
        let glyphs = &rows.get(i)?.glyphs;
        let g = glyphs.get(glyphs.partition_point(|g| g.end <= b))?;
        if g.start > b {
            return None;
        }
        let x = if g.level.is_rtl() { g.x + g.w } else { g.x };
        Some(Point::new(x, buffer.layout_runs().nth(i)?.line_top))
    }
    fn scan_caret(&self, b: usize) -> Point {
        let cursor = self.cursor(b);
        let b = cursor.index;
        let mut pt = Point::ORIGIN;
        for run in self.p.buffer().layout_runs() {
            if run.line_i != cursor.line {
                continue;
            }
            if run.glyphs.is_empty() {
                return Point::new(0., run.line_top);
            }
            for g in run.glyphs {
                let rtl = g.level.is_rtl();
                if (g.start..g.end).contains(&b) {
                    return Point::new(if rtl { g.x + g.w } else { g.x }, run.line_top);
                }
                if g.end == b {
                    pt = Point::new(if rtl { g.x } else { g.x + g.w }, run.line_top);
                }
            }
        }
        pt
    }
}
#[derive(PartialEq, Clone, Copy)]
enum Face {
    Mono,
    Sans,
    Serif,
}

impl Face {
    fn font(self) -> Font {
        match self {
            Self::Mono => Font::MONOSPACE,
            Self::Sans => Font::DEFAULT,
            Self::Serif => Font {
                family: iced::font::Family::Serif,
                ..Font::DEFAULT
            },
        }
    }
}

#[derive(PartialEq, Clone, Copy)]
struct StyleKey {
    width: f32,
    numbers: bool,
    wrap: bool,
    zoom: u16,
    face: Face,
    python: bool,
    ink: [u32; 3],
}
/// Inputs that affect *which* lines to draw. Plain cursor movement changes
/// the caret, but needs no new shaping or traversal of the visible rope.
#[derive(PartialEq)]
struct Region {
    revision: u64,
    chars: usize,
    selected: std::ops::Range<usize>,
    first: usize,
    skip: f32,
    height: f32,
}
#[derive(Default)]
struct Screen {
    region: Option<Region>,
    origin: u64,
    recent: std::collections::VecDeque<Line>,
    lines: std::collections::VecDeque<Line>,
    first: usize,
    skip: f32,
    x: f32,
    last: u64,
    width: f32,
    key: Option<StyleKey>,
    drag: bool,
    bar: bool,
    click: Option<mouse::Click>,
    shift: bool,
}
impl Screen {
    const CACHE_ROWS: usize = 6;

    /// Rows are consecutive. Only the two edges can be clipped, so
    /// checking the first and last complete rows also covers the interior.
    #[inline]
    fn fully_visible(&self, pos: usize, height: f32) -> bool {
        let mut rows = self.lines.iter();
        let Some(mut first) = rows.next() else {
            return false;
        };
        if first.y < 0. {
            let Some(next) = rows.next() else {
                return false;
            };
            first = next;
        }
        if first.y < 0. || pos < first.start || first.y + first.h > height {
            return false;
        }
        if pos <= first.end {
            return true;
        }
        let Some(mut last) = rows.next_back() else {
            return false;
        };
        if last.y + last.h > height {
            let Some(prev) = rows.next_back() else {
                return false;
            };
            last = prev;
        }
        pos <= last.end && last.y + last.h <= height
    }

    // A small scroll/undo cache. Never retain long lines or text from a
    // different document. The bounds also cap retained glyph buffers.
    fn keep(recent: &mut std::collections::VecDeque<Line>, row: Line) {
        if row.text().len() <= 256 && row.selected.is_empty() {
            if recent.len() == Self::CACHE_ROWS {
                recent.pop_back();
            }
            recent.push_front(row);
        }
    }
    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        let row = self
            .lines
            .iter()
            .find(|r| r.y + r.h > y)
            .or_else(|| self.lines.back())?;
        Some(row.hit(x, y))
    }
}
fn rect(renderer: &mut Renderer, bounds: Rectangle, color: Color) {
    if bounds.width > 0. && bounds.height > 0. {
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                ..Default::default()
            },
            color,
        );
    }
}
fn spec<T>(content: T, width: f32, size: f32, height: f32, font: Font) -> text::Text<T> {
    text::Text {
        content,
        bounds: Size::new(width, 1_500_000.),
        size: Pixels(size),
        line_height: text::LineHeight::Absolute(Pixels(height)),
        font,
        horizontal_alignment: alignment::Horizontal::Left,
        vertical_alignment: alignment::Vertical::Top,
        shaping: text::Shaping::Advanced,
        wrapping: if width.is_infinite() {
            text::Wrapping::None
        } else {
            text::Wrapping::WordOrGlyph
        },
    }
}
impl Editor<'_> {
    fn lh(&self) -> f32 {
        (self.prefs.zoom as f32 * 1.45).ceil()
    }
    fn gutter(&self) -> f32 {
        if self.prefs.numbers {
            (self.doc.now.text.len_lines().ilog10() + 1).max(3) as f32 * 8. + 30.
        } else {
            18.
        }
    }
    fn face(&self) -> Face {
        match self.prefs.font.as_str() {
            "Sans" => Face::Sans,
            "Serif" => Face::Serif,
            _ => Face::Mono,
        }
    }

    fn style(&self, size: Size) -> StyleKey {
        let zoom = self.prefs.zoom;
        let width = if self.prefs.wrap {
            (size.width - self.gutter() - 22.).max(40.)
        } else {
            f32::INFINITY
        };
        StyleKey {
            width,
            numbers: self.prefs.numbers,
            wrap: self.prefs.wrap,
            zoom,
            face: self.face(),
            python: self.python,
            ink: self.colors.span_ink,
        }
    }

    /// Reuse a paragraph when the same visible text shifts after an edit.
    /// Cloning an iced paragraph only increments its reference count.
    fn build_line(
        &self,
        n: usize,
        key: StyleKey,
        previous: Option<&Line>,
        neighbor: Option<&Line>,
        recent: &mut std::collections::VecDeque<Line>,
    ) -> Line {
        let now = &self.doc.now;
        // Handle a cache hit before entering the full paragraph builder.
        if now.pos == now.anchor {
            let matches = |r: &Line| r.revision == now.id && r.n == n;
            // A wheel reversal normally consumes the cache in order.
            let hit = if recent.front().is_some_and(matches) {
                recent.pop_front()
            } else {
                recent
                    .iter()
                    .position(matches)
                    .and_then(|i| recent.remove(i))
            };
            if let Some(row) = hit {
                return row;
            }
        }
        self.shape_line(n, key, previous, neighbor, recent)
    }

    fn shape_line(
        &self,
        n: usize,
        key: StyleKey,
        previous: Option<&Line>,
        neighbor: Option<&Line>,
        recent: &std::collections::VecDeque<Line>,
    ) -> Line {
        let now = &self.doc.now;
        // A validated edit already knows both scalar boundaries. Slice
        // once rather than looking up this line by number again.
        let (start, line) = if let Some(bounds) = self.doc.known_bounds(n) {
            (bounds.start, now.text.slice(bounds))
        } else {
            let start = now.text.line_to_char(n);
            let mut line = now.text.line(n);
            if n + 1 < now.text.len_lines() {
                line = line.slice(..line.len_chars() - 1);
            }
            (start, line)
        };
        let end = start + line.len_chars();
        let range = now.range();
        let selected = if range.is_empty() || range.end <= start || range.start >= end {
            0..0
        } else {
            line.char_to_byte(range.start.saturating_sub(start))
                ..line.char_to_byte(range.end.min(end) - start)
        };
        let matching = |r: &&Line| r.selected == selected && line == r.text();
        let (source, p) = if let Some(row) = previous
            .filter(matching)
            .or_else(|| neighbor.filter(matching))
            .or_else(|| recent.iter().find(|r| r.n == n && matching(r)))
        {
            (row.source.clone(), row.p.clone())
        } else {
            let content = std::borrow::Cow::<str>::from(line);
            let syntax = self.python && content.contains(['#', '\'', '"']);
            let zoom = key.zoom as f32;
            let p = if syntax || !selected.is_empty() {
                let mut spans = if syntax {
                    highlight(&content, self.colors)
                } else {
                    vec![text::Span::new(content.as_ref())]
                };
                if !selected.is_empty() {
                    spans = selected_spans(
                        &content,
                        spans,
                        selected.clone(),
                        self.colors.selected_text,
                    );
                }
                Paragraph::with_spans(spec(
                    spans.as_slice(),
                    key.width,
                    zoom,
                    self.lh(),
                    key.face.font(),
                ))
            } else {
                Paragraph::with_text(spec(
                    content.as_ref(),
                    key.width,
                    zoom,
                    self.lh(),
                    key.face.font(),
                ))
            };
            let source = (Line::paragraph_text(&p) != content.as_ref())
                .then(|| std::sync::Arc::new(SplitSource::new(content.into_owned(), &p)));
            (source, p)
        };
        let h = p.min_bounds().height.max(self.lh());
        Line {
            revision: now.id,
            n,
            start,
            end,
            selected,
            source,
            p,
            caret_cache: Default::default(),
            ordered: Default::default(),
            h,
            y: 0.,
        }
    }

    fn shape(&self, s: &mut Screen, size: Size, key: StyleKey) {
        if s.key != Some(key) || s.origin != self.doc.origin {
            s.origin = self.doc.origin;
            s.recent.clear();
            s.lines.clear();
            s.region = None;
            s.key = Some(key);
            s.skip = 0.;
        }
        let now = &self.doc.now;
        s.first = s.first.min(now.text.len_lines() - 1);
        let region = Region {
            revision: now.id,
            chars: now.text.len_chars(),
            selected: if now.pos == now.anchor {
                0..0
            } else {
                now.range()
            },
            first: s.first,
            skip: s.skip,
            height: size.height,
        };
        if s.region.as_ref() == Some(&region) {
            return;
        }
        let prior = s
            .region
            .as_ref()
            .filter(|old| old.revision == now.id)
            .map(|old| &old.selected);
        if prior == Some(&region.selected) {
            self.reposition(s, size, key);
            s.region = Some(region);
            return;
        }
        // Only a verified single-line edit can shift following rows in place.
        let local = s.region.as_ref().and_then(|old| {
            if !old.selected.is_empty() || !region.selected.is_empty() {
                return None;
            }
            let n = self.doc.changed_line(old.revision)?;
            Some((n, region.chars as isize - old.chars as isize))
        });
        // A single edit or history step with stable line height needs
        // just one paragraph swap and an offset adjustment. Check both
        // revision IDs above and leave a resize or scroll to the full pass.
        if let Some((edited, shift)) = local {
            if s.region.as_ref().is_some_and(|old| {
                old.height == region.height && old.first == region.first && old.skip == region.skip
            }) {
                if let Some(i) = edited.checked_sub(s.first).filter(|i| *i < s.lines.len()) {
                    let old = &s.lines[i];
                    let old_height = old.h;
                    // Undo and redo often exchange the same two short rows.
                    // A direct swap keeps both paragraph and caret caches
                    // without moving other entries or growing either deque.
                    if let Some(top) = s.recent.front_mut().filter(|r| {
                        old.text().len() <= 256
                            && r.revision == now.id
                            && r.n == edited
                            && r.h == old.h
                    }) {
                        top.y = old.y;
                        std::mem::swap(&mut s.lines[i], top);
                    } else {
                        let neighbor = i.checked_sub(1).map(|j| &s.lines[j]);
                        let mut next =
                            self.build_line(edited, key, Some(old), neighbor, &mut s.recent);
                        next.y = old.y;
                        let old = std::mem::replace(&mut s.lines[i], next);
                        Screen::keep(&mut s.recent, old);
                    }
                    // Height changes fall through to the normal reflow.
                    // The new row is already installed in either case.
                    if s.lines[i].h == old_height {
                        if s.lines.iter_mut().all(|row| {
                            if row.n > edited && !row.shift(shift, region.chars) {
                                return false;
                            }
                            row.revision = now.id;
                            true
                        }) {
                            s.region = Some(region);
                            return;
                        }
                        // A failed shift may leave a partially updated deque.
                        // Rebuild visible rows from the rope below.
                        s.lines.clear();
                        s.recent.clear();
                    }
                }
            }
        }
        let mut y = 10. - s.skip;
        // Keep one deque of consecutive visible lines. Wheel reversals have
        // already prepended measured rows. A jump above the window has no
        // measured prefix, so start a fresh run there.
        if s.lines.front().is_some_and(|r| r.n > s.first) {
            s.lines.clear();
        }
        while s.lines.front().is_some_and(|r| r.n < s.first) {
            let Some(row) = s.lines.pop_front() else {
                break;
            };
            Screen::keep(&mut s.recent, row);
        }
        let mut visible = 0;
        for n in s.first..now.text.len_lines() {
            if y >= size.height && n > s.first {
                break;
            }
            let reusable = s.lines.get_mut(visible).is_some_and(|row| {
                debug_assert_eq!(row.n, n);
                if let Some(prior) = prior {
                    // Selection ink is baked into the paragraph. Compare only
                    // the interval on this row, including when dragging backwards.
                    let clipped = |r: &std::ops::Range<usize>| {
                        let a = r.start.max(row.start);
                        let b = r.end.min(row.end);
                        (a < b).then_some((a, b))
                    };
                    clipped(prior) == clipped(&region.selected)
                } else {
                    row.revision == now.id
                        || local.is_some_and(|(edited, shift)| {
                            n < edited || (n > edited && row.shift(shift, region.chars))
                        })
                }
            });
            if !reusable {
                let neighbor = visible.checked_sub(1).map(|i| &s.lines[i]);
                let next = self.build_line(n, key, s.lines.get(visible), neighbor, &mut s.recent);
                if let Some(slot) = s.lines.get_mut(visible) {
                    let old = std::mem::replace(slot, next);
                    if !std::ptr::eq(old.p.buffer(), slot.p.buffer()) {
                        Screen::keep(&mut s.recent, old);
                    }
                } else {
                    s.lines.push_back(next);
                }
            }
            let row = &mut s.lines[visible];
            row.revision = now.id;
            row.y = y;
            y += row.h;
            visible += 1;
        }
        while s.lines.len() > visible {
            let Some(row) = s.lines.pop_back() else { break };
            Screen::keep(&mut s.recent, row);
        }
        s.region = Some(region);
    }

    // Only the viewport moved. Text, selection and shaping inputs match.
    // Keep outgoing top rows until incoming bottom rows have had a chance
    // to use the cache. Evicting first can force a reshape on every reversal.
    fn reposition(&self, s: &mut Screen, size: Size, key: StyleKey) {
        let leaving = match s.lines.front() {
            Some(row) if row.n <= s.first => (s.first - row.n).min(s.lines.len()),
            _ => {
                // A jump above the measured window has no reusable prefix.
                s.lines.clear();
                0
            }
        };
        // A large jump must not retain an extra screen of paragraphs.
        let discard = leaving.saturating_sub(Screen::CACHE_ROWS);
        s.lines.drain(..discard);
        let leaving = leaving - discard;
        let mut y = 10. - s.skip;
        let mut visible = 0;
        for row in s.lines.range_mut(leaving..) {
            if visible > 0 && y >= size.height {
                break;
            }
            row.y = y;
            y += row.h;
            visible += 1;
        }
        while s.lines.len() > leaving + visible {
            let Some(row) = s.lines.pop_back() else { break };
            Screen::keep(&mut s.recent, row);
        }
        let count = self.doc.now.text.len_lines();
        while (visible == 0 || y < size.height) && s.first + visible < count {
            let n = s.first + visible;
            let mut row = self.build_line(n, key, None, s.lines.back(), &mut s.recent);
            row.y = y;
            y += row.h;
            s.lines.push_back(row);
            visible += 1;
        }
        for row in s.lines.drain(..leaving) {
            Screen::keep(&mut s.recent, row);
        }
    }

    // A revision identifies both text and line count. If it and the
    // raw style inputs match, reuse the derived wrap width. This keeps
    // the common redraw path independent of Ropey and the gutter math.
    #[inline]
    fn current<'a>(&self, s: &'a Screen, size: Size) -> Option<(&'a StyleKey, &'a Region)> {
        let (key, region) = (s.key.as_ref()?, s.region.as_ref()?);
        (region.revision == self.doc.now.id
            && s.origin == self.doc.origin
            && s.width == size.width
            && region.height == size.height
            && key.zoom == self.prefs.zoom
            && key.wrap == self.prefs.wrap
            && key.numbers == self.prefs.numbers
            && key.python == self.python
            && key.ink == self.colors.span_ink
            && key.face == self.face())
        .then_some((key, region))
    }

    #[inline]
    fn prepare(&self, s: &mut Screen, size: Size) {
        if let Some((key, region)) = self.current(s, size) {
            if region.first == s.first && region.skip == s.skip {
                if s.last == self.doc.reveal {
                    return;
                }
                // A plain move inside a fully visible wrapped row
                // needs neither reshaping nor a rope line lookup.
                let now = &self.doc.now;
                if self.prefs.wrap
                    && now.pos == now.anchor
                    && region.selected.is_empty()
                    && s.fully_visible(now.pos, size.height)
                {
                    s.last = self.doc.reveal;
                    return;
                }
            } else if s.last == self.doc.reveal {
                self.shape(s, size, *key);
                return;
            }
        }
        self.prepare_changed(s, size);
    }

    fn prepare_changed(&self, s: &mut Screen, size: Size) {
        let key = self.style(size);
        let same = s.origin == self.doc.origin
            && s.key == Some(key)
            && s.width == size.width
            && s.last == self.doc.reveal;
        // Pure scrolling already updated the window in scroll(). No
        // lookup of an offscreen cursor is needed for an unchanged view.
        if same && s.region.as_ref().is_some_and(|r| r.height == size.height) {
            self.shape(s, size, key);
            return;
        }
        let n = self.doc.cursor_line();
        let changed = !same
            || s.region
                .as_ref()
                .is_some_and(|r| r.height != size.height && s.lines.iter().any(|row| row.n == n));
        s.last = self.doc.reveal;
        s.width = size.width;
        let count = (size.height / self.lh()) as usize;
        if changed && (n < s.first || n > s.first + count) {
            s.first = n.saturating_sub(count / 2);
            s.skip = 0.;
        }
        self.shape(s, size, key);
        if self.prefs.wrap {
            s.x = 0.;
        }
        if !changed {
            return;
        }
        if s.lines.back().is_none_or(|r| r.n < n) {
            s.first = n;
            s.skip = 0.;
            self.shape(s, size, key);
        }
        if let Some(line) = n.checked_sub(s.first).and_then(|i| s.lines.get(i)) {
            // Every caret in a fully visible wrapped paragraph is visible.
            if self.prefs.wrap && line.y >= 0. && line.y + line.h <= size.height {
                return;
            }
            let caret = line.caret(self.doc.now.pos);
            let right = (size.width - self.gutter() - 22.).max(20.);
            if !self.prefs.wrap {
                s.x = s.x.clamp((caret.x - right).max(0.), caret.x.max(0.));
            }
            if caret.y < 0. || caret.y + self.lh() > size.height {
                let above = caret.y < 0.;
                let mut skip = (s.skip + caret.y
                    - if above {
                        10.
                    } else {
                        size.height - self.lh() - 8.
                    })
                .max(0.);
                for r in &s.lines {
                    if skip < r.h || r.n == n {
                        break;
                    }
                    skip -= r.h;
                    s.first += 1;
                }
                s.skip = skip;
                self.shape(s, size, key)
            }
        }
    }
    /// Apply a wheel delta in one pass. Downward movement consumes the
    /// measured heights already on screen. Upward movement only measures
    /// newly exposed rows, which the final layout immediately reuses.
    fn scroll(&self, s: &mut Screen, dy: f32, size: Size) {
        // A scrollbar drag can change first before the next layout. Finish
        // pending jumps and selection changes before using measured rows.
        // On an unchanged viewport prepare returns immediately.
        self.prepare(s, size);
        let Some(key) = s.key else { return };
        if dy > 0. {
            let Some(bottom) = s.lines.back() else { return };
            let delta = if bottom.n + 1 == self.doc.now.text.len_lines() {
                dy.min((bottom.y + bottom.h + 10. - size.height).max(0.))
            } else {
                dy
            };
            let mut skip = s.skip + delta;
            for r in &s.lines {
                if skip < r.h || r.n + 1 == self.doc.now.text.len_lines() {
                    break;
                }
                skip -= r.h;
                s.first += 1;
            }
            s.skip = skip;
        } else {
            let mut skip = s.skip + dy;
            while skip < 0. && s.first > 0 {
                s.first -= 1;
                let row = self.build_line(s.first, key, None, s.lines.front(), &mut s.recent);
                skip += row.h;
                s.lines.push_front(row);
            }
            s.skip = skip.max(0.);
        }
        self.shape(s, size, key);
    }
}
impl Widget<Msg, Theme, Renderer> for Editor<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Screen>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(Screen::default())
    }
    fn layout(&self, tree: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.prepare(tree.state.downcast_mut(), limits.max());
        layout::Node::new(limits.max())
    }
    fn draw(
        &self,
        tree: &Tree,
        r: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Rectangle,
    ) {
        let s = tree.state.downcast_ref::<Screen>();
        let b = layout.bounds();
        let c = self.colors;
        let gutter = self.gutter();
        let clip = Rectangle {
            x: b.x + gutter,
            width: (b.width - gutter - 12.).max(0.),
            ..b
        };
        let now = &self.doc.now;
        let sel = now.range();
        let lh = self.lh();
        rect(r, b, c.base);
        r.with_layer(b, |r| {
            for row in &s.lines {
                let y = b.y + row.y;
                let x = clip.x - s.x;
                let current = (row.start..=row.end).contains(&now.pos);
                if current {
                    rect(
                        r,
                        Rectangle {
                            x: b.x,
                            y,
                            width: b.width,
                            height: row.h,
                        },
                        Color {
                            a: 0.065,
                            ..c.accent
                        },
                    );
                }
                if self.prefs.numbers {
                    let mut label = spec((row.n + 1).to_string(), gutter, 13., lh, Font::MONOSPACE);
                    label.horizontal_alignment = alignment::Horizontal::Right;
                    r.fill_text(
                        label,
                        Point::new(clip.x - 18., y),
                        if current { c.accent } else { c.muted },
                        b,
                    );
                }

                if !sel.is_empty() && sel.start <= row.end && sel.end > row.start {
                    let a = row.cursor(row.selected.start);
                    let end = row.cursor(row.selected.end);
                    for run in row.p.buffer().layout_runs() {
                        if let Some((dx, w)) = run.highlight(a, end) {
                            let highlight = Rectangle {
                                x: x + dx,
                                y: y + run.line_top,
                                width: w,
                                height: lh,
                            };
                            if let Some(region) = clip.intersection(&highlight) {
                                rect(r, region, c.selection);
                            }
                        }
                    }
                    if sel.end > row.end {
                        let pt = row.caret(row.end);
                        if let Some(region) = clip.intersection(&Rectangle {
                            x: x + pt.x,
                            y: b.y + pt.y,
                            width: 6.,
                            height: lh,
                        }) {
                            rect(r, region, c.selection);
                        }
                    }
                }
                if current && self.active {
                    let pt = row.caret(now.pos);
                    if let Some(region) = clip.intersection(&Rectangle {
                        x: x + pt.x,
                        y: b.y + pt.y + 1.,
                        width: 2.,
                        height: lh - 2.,
                    }) {
                        rect(r, region, c.accent);
                    }
                }
            }
            r.with_layer(clip, |r| {
                for row in &s.lines {
                    r.fill_paragraph(&row.p, Point::new(clip.x - s.x, b.y + row.y), c.ink, clip);
                }
            });
            let total = now.text.len_lines() as f32;
            if total > s.lines.len() as f32 {
                let h = (b.height * s.lines.len() as f32 / total).max(18.);
                rect(
                    r,
                    Rectangle {
                        x: b.x + b.width - 8.,
                        y: b.y + (b.height - h) * s.first as f32 / (total - 1.),
                        width: 5.,
                        height: h,
                    },
                    Color { a: 0.55, ..c.muted },
                );
            }
        })
    }
    fn mouse_interaction(
        &self,
        _: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        match cursor.position_in(layout.bounds()) {
            Some(pt) if pt.x > layout.bounds().width - 12. => mouse::Interaction::Pointer,
            Some(_) => mouse::Interaction::Text,
            None => mouse::Interaction::None,
        }
    }
    fn on_event(
        &mut self,
        tree: &mut Tree,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Msg>,
        _: &Rectangle,
    ) -> Status {
        use mouse::{Button, Event as M};
        let s = tree.state.downcast_mut::<Screen>();
        let b = layout.bounds();
        let pointer = cursor.position_in(b);
        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => {
                s.shift = m.shift();
                return Status::Ignored;
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(k),
                modifiers,
                ..
            }) if self.active => {
                use keyboard::key::Named::*;
                if !matches!(k, ArrowDown | ArrowUp) {
                    return Status::Ignored;
                }
                let n = self.doc.cursor_line();
                if let Some(line) = n.checked_sub(s.first).and_then(|i| s.lines.get(i)) {
                    let caret = line.caret(self.doc.now.pos);
                    let y = caret.y + self.lh() * if k == ArrowDown { 1.5 } else { -0.5 };
                    if y >= s.lines[0].y && s.lines.back().is_some_and(|r| y < r.y + r.h) {
                        if let Some(p) = s.hit(caret.x, y) {
                            shell.publish(Msg::Move(p, modifiers.shift(), 1));
                            return Status::Captured;
                        }
                    }
                }
                return Status::Ignored;
            }
            Event::Mouse(M::ButtonReleased(Button::Left)) => {
                s.drag = false;
                s.bar = false;
                return Status::Ignored;
            }
            Event::Mouse(M::WheelScrolled { delta }) if pointer.is_some() => {
                let dy = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => y * self.lh() * 3.,
                    mouse::ScrollDelta::Pixels { y, .. } => y,
                };
                self.scroll(s, (-dy).clamp(-b.height, b.height), b.size());
                shell.invalidate_layout();
            }
            Event::Mouse(M::ButtonPressed(Button::Right)) if pointer.is_some() => {
                shell.publish(Msg::Panel(super::Panel::Edit))
            }
            Event::Mouse(M::ButtonPressed(Button::Left) | M::CursorMoved { .. }) => {
                let Some(pt) = pointer else {
                    return Status::Ignored;
                };
                let press = matches!(event, Event::Mouse(M::ButtonPressed(_)));
                if press {
                    s.bar = pt.x > b.width - 12.;
                    s.drag = !s.bar;
                }
                if s.bar {
                    s.first = ((self.doc.now.text.len_lines() - 1) as f32 * pt.y / b.height).round()
                        as usize;
                    s.skip = 0.;
                    shell.invalidate_layout()
                } else if s.drag {
                    let clicks = if press {
                        let click = mouse::Click::new(pt, Button::Left, s.click);
                        s.click = Some(click);
                        match click.kind() {
                            mouse::click::Kind::Single => 1,
                            mouse::click::Kind::Double => 2,
                            mouse::click::Kind::Triple => 3,
                        }
                    } else {
                        1
                    };
                    if let Some(p) = s.hit(pt.x - self.gutter() + s.x, pt.y) {
                        shell.publish(Msg::Move(p, !press || s.shift, clicks));
                    }
                } else {
                    return Status::Ignored;
                }
            }
            _ => return Status::Ignored,
        }
        Status::Captured
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Format, settings};
    use std::fmt::Write as _;

    #[test]
    fn invalid_cached_shift_rebuilds_visible_offsets() {
        let mut doc = Document::new("abc\ndef\n🌲", Format::default(), 10);
        let prefs = Prefs::default();
        let colors = settings::themes();
        let mut screen = Screen::default();
        let prepare = |doc: &Document, screen: &mut Screen| {
            Editor {
                doc,
                prefs: &prefs,
                colors: &colors[0],
                active: true,
                python: false,
            }
            .prepare(screen, Size::new(500., 200.));
        };
        prepare(&doc, &mut screen);
        screen.lines[2].start = 0;
        doc.edit(0..2, "", false).unwrap();
        prepare(&doc, &mut screen);
        assert_eq!(screen.lines[1].start, 2);
        assert_eq!(screen.lines[2].start, 6);
        assert_eq!(screen.lines[2].end, 7);
        assert_eq!(screen.lines[2].text(), "🌲");
    }

    #[test]
    fn vertical_motion_uses_document_x_even_after_horizontal_scroll() {
        let line = "m".repeat(160);
        let mut doc = Document::new(&format!("{line}\n{line}"), Format::default(), 10);
        doc.move_to(100, false);
        let prefs = Prefs {
            wrap: false,
            ..Prefs::default()
        };
        let colors = settings::themes();
        let mut screen = Screen::default();
        let editor = Editor {
            doc: &doc,
            prefs: &prefs,
            colors: &colors[0],
            active: true,
            python: false,
        };
        editor.prepare(&mut screen, Size::new(350., 200.));
        assert!(screen.x > 0.);
        let caret = screen.lines[0].caret(doc.now.pos);
        assert_eq!(screen.hit(caret.x, caret.y + 1.5 * editor.lh()), Some(261));
    }

    #[test]
    fn rich_text_offsets_survive_unicode_paragraph_breaks() {
        let mut doc = Document::new("# é\u{2029}abc\u{85}\u{2029}def", Format::default(), 10);
        doc.select(4..11);
        let prefs = Prefs::default();
        let colors = settings::themes();
        let mut screen = Screen::default();
        Editor {
            doc: &doc,
            prefs: &prefs,
            colors: &colors[0],
            active: true,
            python: true,
        }
        .prepare(&mut screen, Size::new(600., 400.));
        let row = &screen.lines[0];
        let runs: Vec<_> = row.p.buffer().layout_runs().collect();
        assert_eq!(runs.len(), 4);
        assert_eq!(row.cursor(row.selected.start), Cursor::new(1, 0));
        assert_eq!(row.cursor(row.selected.end), Cursor::new(3, 2));
        for (i, start) in [0, 4, 8, 9].into_iter().enumerate() {
            let y = row.y + runs[i].line_top;
            assert_eq!(row.hit(0., y + 1.), start);
            assert_eq!(row.caret(start).y, y);
        }
        assert_eq!(row.hit(500., row.y + runs[3].line_top + 1.), 12);
    }

    #[test]
    fn layout_reuses_text_but_invalidates_all_shaping_inputs() {
        let doc = Document::new("# ä🌲\nplain\n# left\u{2029}right", Format::default(), 10);
        let mut prefs = Prefs::default();
        let colors = settings::themes();
        let mut screen = Screen::default();
        let mut layout = |prefs: &Prefs, python: bool, palette: usize, width: f32| {
            let view = Editor {
                doc: &doc,
                prefs,
                colors: &colors[palette],
                active: true,
                python,
            };
            view.prepare(&mut screen, Size::new(width, 600.));
            assert_eq!(screen.lines.len(), 3);
            // Ordinary plain and styled text borrow the paragraph buffer.
            assert!(screen.lines[0].source.is_none());
            assert!(screen.lines[1].source.is_none());
            for row in &screen.lines {
                assert_eq!(row.text(), doc.now.line(row.n));
            }
            screen.lines[0].p.clone()
        };
        let mut old = layout(&prefs, false, 0, 600.);
        assert!(std::ptr::eq(
            old.buffer(),
            layout(&prefs, false, 0, 600.).buffer()
        ));
        for i in 0..7 {
            match i {
                0 => prefs.zoom += 2,
                1 => prefs.font = "Serif".into(),
                2 => prefs.numbers = false,
                6 => prefs.wrap = false,
                _ => {}
            }
            let next = layout(
                &prefs,
                i >= 3,
                if i >= 4 { 3 } else { 0 },
                if i >= 5 { 500. } else { 600. },
            );
            assert!(!std::ptr::eq(old.buffer(), next.buffer()));
            old = next;
        }
    }

    #[test]
    fn redraw_key_includes_gutter_width_and_viewport_size() {
        let mut d = Document::new(
            &"word word word word word word word word\n".repeat(999),
            Format::default(),
            10,
        );
        let mut prefs = Prefs::default();
        let colors = settings::themes();
        let mut screen = Screen::default();
        let mut size = Size::new(340., 200.);
        let run = |d: &Document, prefs: &Prefs, s: &mut Screen, size| {
            let v = Editor {
                doc: d,
                prefs,
                colors: &colors[0],
                active: true,
                python: false,
            };
            v.prepare(s, size);
            let (key, region) = v.current(s, size).unwrap();
            assert!(*key == v.style(size));
            assert_eq!(region.height, size.height);
            key.width
        };
        let original = run(&d, &prefs, &mut screen, size);
        let buffer = screen.lines[0].p.clone();
        assert_eq!(run(&d, &prefs, &mut screen, size), original);
        assert!(std::ptr::eq(screen.lines[0].p.buffer(), buffer.buffer()));
        size.height = 420.;
        assert_eq!(run(&d, &prefs, &mut screen, size), original);
        d.edit(0..40, "", false).unwrap();
        assert_eq!(d.now.text.len_lines(), 999);
        assert!(run(&d, &prefs, &mut screen, size) > original);
        d.step(false);
        assert_eq!(run(&d, &prefs, &mut screen, size), original);
        prefs.numbers = false;
        assert!(run(&d, &prefs, &mut screen, size) > original);
    }

    #[test]
    fn indexed_carets_match_full_scan_for_long_and_reordered_text() {
        let colors = settings::themes();
        for wrap in [false, true] {
            let prefs = Prefs {
                wrap,
                ..Prefs::default()
            };
            for value in ["Ääδ🌲", "plain ffi e\u{301} ", "אבג xyz 123 ", "مرحبا 😀 "]
            {
                let doc = Document::new(&value.repeat(170), Format::default(), 10);
                let mut screen = Screen::default();
                let editor = Editor {
                    doc: &doc,
                    prefs: &prefs,
                    colors: &colors[0],
                    active: true,
                    python: false,
                };
                editor.prepare(&mut screen, Size::new(380., 560.));
                let line = &screen.lines[0];
                for (offset, byte) in line
                    .text()
                    .char_indices()
                    .map(|(i, _)| i)
                    .chain([line.text().len()])
                    .enumerate()
                {
                    assert_eq!(line.byte(offset), byte);
                    assert_eq!(
                        line.local_caret(byte),
                        line.scan_caret(byte),
                        "{value} at {byte}, wrap={wrap}"
                    );
                }
            }
        }
    }

    #[test]
    fn caret_offsets_match_every_utf8_boundary() {
        let doc = Document::new("ascii\n🌲äδ東京🙂\n\nאבגé", Format::default(), 10);
        let prefs = Prefs::default();
        let colors = settings::themes();
        let mut screen = Screen::default();
        let editor = Editor {
            doc: &doc,
            prefs: &prefs,
            colors: &colors[0],
            active: true,
            python: false,
        };
        editor.prepare(&mut screen, Size::new(700., 480.));
        assert_eq!(screen.lines.len(), 4);
        for line in &screen.lines {
            for (i, (byte, _)) in line.text().char_indices().enumerate() {
                assert_eq!(line.byte(line.start + i), byte);
            }
            assert_eq!(line.byte(line.end), line.text().len());
        }
    }

    #[test]
    fn visibility_shortcut_matches_individual_rows_at_clipped_edges() {
        let doc = Document::new(
            &"🌲a\n\nlong line of text that wraps here\n".repeat(12),
            Format::default(),
            10,
        );
        let prefs = Prefs::default();
        let colors = settings::themes();
        let editor = Editor {
            doc: &doc,
            prefs: &prefs,
            colors: &colors[0],
            active: true,
            python: false,
        };
        for height in [10., 50., 110., 235.] {
            let size = Size::new(175., height);
            let mut s = Screen::default();
            editor.prepare(&mut s, size);
            for delta in [0., 19., 20., 45., -17., -32.] {
                editor.scroll(&mut s, delta, size);
                for at in 0..=doc.now.text.len_chars() {
                    let expected = s.lines.iter().any(|row| {
                        row.start <= at && at <= row.end && row.y >= 0. && row.y + row.h <= height
                    });
                    assert_eq!(
                        s.fully_visible(at, height),
                        expected,
                        "{height} {delta} {at}"
                    );
                }
            }
        }
    }

    #[test]
    fn reversing_a_full_cache_step_reuses_both_edges() -> std::fmt::Result {
        let mut text = String::new();
        for i in 0..100 {
            writeln!(text, "row {i} 🌲")?;
        }
        let doc = Document::new(&text, Format::default(), 10);
        let prefs = Prefs::default();
        let colors = settings::themes();
        let view = Editor {
            doc: &doc,
            prefs: &prefs,
            colors: &colors[0],
            active: true,
            python: false,
        };
        let size = Size::new(440., 300.);
        let mut s = Screen::default();
        view.prepare(&mut s, size);
        let step = view.lh() * 6.;
        let capture = |s: &Screen| {
            s.lines
                .iter()
                .map(|r| (r.n, r.y, r.p.clone()))
                .collect::<Vec<_>>()
        };
        let top = capture(&s);
        view.scroll(&mut s, step, size);
        assert_eq!(s.first, 6);
        let bottom = capture(&s);
        for (dy, expected) in [(-step, &top), (step, &bottom), (-step, &top)] {
            view.scroll(&mut s, dy, size);
            assert!(s.recent.len() <= 6);
            assert_eq!(s.lines.len(), expected.len());
            for (row, (n, y, p)) in s.lines.iter().zip(expected) {
                assert_eq!((row.n, row.y), (*n, *y));
                assert!(std::ptr::eq(row.p.buffer(), p.buffer()), "reshaped row {n}");
            }
        }
        Ok(())
    }

    #[test]
    fn wheel_after_pending_scrollbar_jump_keeps_rows_consecutive() {
        let doc = Document::new(&"🌲a\nβ\n".repeat(60), Format::default(), 10);
        let prefs = Prefs::default();
        let colors = settings::themes();
        let view = Editor {
            doc: &doc,
            prefs: &prefs,
            colors: &colors[0],
            active: true,
            python: false,
        };
        let size = Size::new(440., 300.);
        let mut s = Screen::default();
        view.prepare(&mut s, size);
        // Dragging the scrollbar sets first before iced delivers layout.
        // Another event in the same batch can immediately scroll upwards.
        s.first = 60;
        view.scroll(&mut s, -view.lh() * 3., size);
        assert_eq!(s.first, 57);
        for (i, row) in s.lines.iter().enumerate() {
            let n = 57 + i;
            assert_eq!(row.n, n);
            assert_eq!(row.start, doc.now.text.line_to_char(n));
            assert_eq!(row.text(), doc.now.line(n));
            assert_eq!(s.hit(0., row.y + 1.), Some(row.start));
        }
    }

    #[test]
    fn cached_view_matches_fresh_layout_after_scrolling_and_selection() {
        let mut doc = Document::new(
            &"Ää🌲\n\nlet a = 'δ' # text\n".repeat(50),
            Format::default(),
            10,
        );
        let prefs = Prefs::default();
        let colors = settings::themes();
        let mut cached = Screen::default();
        let size = Size::new(340., 205.);
        for i in 0..60 {
            let at = (i * 37) % 500;
            match i % 6 {
                0 => doc.select(at..at + 18),
                1 => doc.move_to(at, true),
                2 => doc.move_to(at, false),
                3 => doc.insert("🌲", false).unwrap(),
                4 => {
                    doc.step(false);
                }
                _ => {
                    doc.step(true);
                }
            }
            let view = Editor {
                doc: &doc,
                prefs: &prefs,
                colors: &colors[0],
                active: true,
                python: true,
            };
            view.prepare(&mut cached, size);
            for dy in [57., -76., 24.] {
                view.scroll(&mut cached, dy, size);
                let mut fresh = Screen {
                    first: cached.first,
                    ..Screen::default()
                };
                view.shape(&mut fresh, size, view.style(size));
                fresh.skip = cached.skip;
                view.shape(&mut fresh, size, view.style(size));
                assert_eq!(cached.lines.len(), fresh.lines.len());
                for (a, b) in cached.lines.iter().zip(&fresh.lines) {
                    assert_eq!(
                        (a.n, a.start, a.end, a.h, a.y),
                        (b.n, b.start, b.end, b.h, b.y)
                    );
                    assert_eq!(a.text(), b.text());
                    assert_eq!(a.selected, b.selected);
                    let pos = (a.start + a.end) / 2;
                    assert_eq!(a.caret(pos), b.caret(pos));
                    assert_eq!(a.caret(pos), b.caret(pos));
                }
            }
        }
    }

    #[test]
    fn releases_displaced_paragraphs() -> std::fmt::Result {
        let colors = settings::themes();
        let size = Size::new(700., 240.);
        let mut screen = Screen::default();
        // Weak handles observe the same lifetimes as the renderer without
        // keeping a paragraph or its shaped glyphs alive.
        let mut watched = Vec::<iced_graphics::text::paragraph::Weak>::new();
        let mut prefs = Prefs::default();
        for file in 0..2 {
            let mut text = String::new();
            for n in 0..40 {
                writeln!(text, "{file}/{n} 'Καλημέρα 🌲' # 字")?;
            }
            let doc = Document::new(&text, Format::default(), 10);
            // The first pass of the next file keeps the previous font.
            // Only the document origin changes in that case.
            for face in ["Monospace", "Sans", "Serif", "Monospace"] {
                prefs.font = face.into();
                let view = Editor {
                    doc: &doc,
                    prefs: &prefs,
                    colors: &colors[0],
                    active: true,
                    python: true,
                };
                screen.first = 0;
                view.prepare(&mut screen, size);
                assert!(watched.iter().all(|p| p.upgrade().is_none()));
                watched.clear();

                let first = screen.lines[0].p.downgrade();
                let step = view.lh() * 3.;
                view.scroll(&mut screen, step, size);
                assert!(screen.recent.iter().any(|r| r.n == 0));
                assert!(first.upgrade().is_some());
                for _ in 0..3 {
                    view.scroll(&mut screen, step, size);
                    assert!(screen.recent.len() <= Screen::CACHE_ROWS);
                }
                assert!(first.upgrade().is_none());
                assert!(!screen.recent.is_empty());
                watched.extend(
                    screen
                        .lines
                        .iter()
                        .chain(&screen.recent)
                        .map(|r| r.p.downgrade()),
                );
            }
        }
        drop(screen);
        assert!(watched.iter().all(|p| p.upgrade().is_none()));
        Ok(())
    }

    #[test]
    fn cursor_moves_keep_paragraphs_and_open_clears_the_cache() {
        let mut d = Document::new(&"word\n".repeat(300), Format::default(), 10);
        let prefs = Prefs::default();
        let colors = settings::themes();
        let mut s = Screen::default();
        let size = Size::new(420., 220.);
        let render = |d: &Document, screen: &mut Screen| {
            Editor {
                doc: d,
                prefs: &prefs,
                colors: &colors[0],
                active: true,
                python: false,
            }
            .prepare(screen, size)
        };
        render(&d, &mut s);
        let initial = s.lines[0].p.clone();
        d.move_to(1, false);
        render(&d, &mut s);
        assert!(std::ptr::eq(initial.buffer(), s.lines[0].p.buffer()));
        d.insert("ä", true).unwrap();
        render(&d, &mut s);
        assert_eq!(s.lines[0].text(), "wäord");
        d.step(false);
        render(&d, &mut s);
        assert_eq!(s.lines[0].text(), "word");
        for _ in 0..15 {
            let view = Editor {
                doc: &d,
                prefs: &prefs,
                colors: &colors[0],
                active: true,
                python: false,
            };
            view.scroll(&mut s, 75., size);
            assert!(s.recent.len() <= 6);
            assert_eq!(s.first, s.lines[0].n);
        }
        let other = Document::new("other file", Format::default(), 10);
        render(&other, &mut s);
        assert_eq!(s.lines[0].text(), "other file");
        assert!(s.recent.is_empty());
    }
    #[test]
    fn local_edits_shift_rows_by_scalars_in_both_directions() {
        let mut d = Document::new("one\n🌲\nδelta\nlast", Format::default(), 5);
        let prefs = Prefs::default();
        let colors = settings::themes();
        let mut screen = Screen::default();
        let layout = |doc: &Document, screen: &mut Screen| {
            Editor {
                doc,
                prefs: &prefs,
                colors: &colors[0],
                active: true,
                python: false,
            }
            .prepare(screen, Size::new(700., 480.));
            for row in &screen.lines {
                assert_eq!(row.start, doc.now.text.line_to_char(row.n));
                assert_eq!(row.end, doc.now.line_end(row.n));
                assert_eq!(row.text(), doc.now.line(row.n));
            }
        };
        layout(&d, &mut screen);
        let unchanged = screen.lines[2].p.clone();
        d.move_to(5, false);
        d.insert("ä🤗", false).unwrap();
        layout(&d, &mut screen);
        assert!(std::ptr::eq(unchanged.buffer(), screen.lines[2].p.buffer()));
        for redo in [false, true, false] {
            d.step(redo);
            layout(&d, &mut screen);
        }
        // A branch or a multi-row edit must fall back to normal shaping.
        d.insert("x\ny", false).unwrap();
        layout(&d, &mut screen);
        d.select(0..6);
        layout(&d, &mut screen);
        d.insert("", false).unwrap();
        layout(&d, &mut screen);
    }
    #[test]
    fn only_selected_glyphs_get_selection_ink() {
        let c = &settings::themes()[0];
        let s = "é # match";
        let spans = selected_spans(s, highlight(s, c), 5..10, c.selected_text);
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].color, None);
        assert_eq!(spans[1].color, Some(c.muted));
        assert_eq!(spans[2].color, Some(c.selected_text));
        assert_eq!(spans[2].text, "match");
    }
    #[test]
    fn virtualized_lines_and_unicode_hit_testing() {
        let mut doc = Document::new(&"Mökki 🌲\n".repeat(90000), Format::default(), 10);
        let prefs = Prefs::default();
        let colors = settings::themes();
        let mut screen = Screen::default();
        let size = Size::new(700., 480.);
        let editor = Editor {
            doc: &doc,
            prefs: &prefs,
            colors: &colors[0],
            active: true,
            python: false,
        };
        editor.prepare(&mut screen, size);
        assert!(screen.lines.len() < 30);
        let row = &screen.lines[0];
        let caret = row.caret(3);
        assert_eq!(row.hit(caret.x, caret.y), 3);
        doc.move_to(doc.now.text.len_chars(), false);
        Editor {
            doc: &doc,
            prefs: &prefs,
            colors: &colors[0],
            active: true,
            python: false,
        }
        .prepare(&mut screen, size);
        assert_eq!(screen.lines.back().unwrap().n, 90000);
        assert!(screen.lines.len() < 30);
    }
    #[test]
    fn wrapped_python_and_scroll() {
        let mut doc = Document::new(
            &("print('🌿') ".repeat(110) + "# note"),
            Format::default(),
            10,
        );
        doc.move_to(doc.now.text.len_chars(), false);
        let prefs = Prefs::default();
        let colors = settings::themes();
        let mut screen = Screen::default();
        let size = Size::new(320., 200.);
        let editor = Editor {
            doc: &doc,
            prefs: &prefs,
            colors: &colors[0],
            active: true,
            python: true,
        };
        editor.prepare(&mut screen, size);
        assert!(screen.skip > 0.);
        let row = &screen.lines[0];
        assert!((0.0..200.0).contains(&row.caret(doc.now.pos).y));
        editor.scroll(&mut screen, -10000., size);
        assert_eq!(screen.skip, 0.);
    }
}

#[cfg(test)]
mod performance;
