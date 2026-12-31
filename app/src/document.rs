// SPDX-License-Identifier: GPL-2.0-only
//! Editing invariants and persistent history, independent of iced.
//!
//! All public offsets are Unicode scalar indices into LF-normalized text.
//! Only navigation groups scalars into user-perceived graphemes. Revisions
//! share unchanged Ropey nodes, including across saved checkpoints.
//! Navigation first asks the current rope chunk for a grapheme boundary.
//! A request for more context falls back to the full logical line. LF is
//! always a grapheme break because the document never contains CR.
//! The search submodule converts regex byte ranges at the model boundary.
mod search;
use ropey::Rope;
pub use search::Search;
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use unicode_segmentation::GraphemeCursor;
use unicode_segmentation::UnicodeSegmentation;

pub const MAX_BYTES: usize = 16 * 1024 * 1024;
pub(super) use engine::MAX_LINE;
pub type Result<T> = std::result::Result<T, String>;

/// Check many complete lines at once. A window of at most MAX_LINE
/// bytes cannot contain an overlong line. A reverse search skips to its
/// final LF, so only a line spanning a full window needs a scalar count.
/// Do not index str at the arbitrary byte limit, which may split UTF-8.
pub(super) fn check_lines(mut s: &str, mut width: usize) -> Result<usize> {
    const ERROR: &str = "A line exceeds 16,384 characters.";
    if s.len() <= 32 && !s.contains('\n') {
        return width
            .checked_add(s.chars().count())
            .filter(|n| *n <= MAX_LINE)
            .ok_or_else(|| ERROR.into());
    }
    if width > MAX_LINE {
        return Err(ERROR.into());
    }
    loop {
        let limit = (MAX_LINE - width + 1).min(s.len());
        if let Some(at) = memchr::memrchr(b'\n', &s.as_bytes()[..limit]) {
            s = &s[at + 1..];
            width = 0;
            continue;
        }
        let n = memchr::memchr(b'\n', &s.as_bytes()[limit..]).map_or(s.len(), |i| limit + i);
        width += s[..n].chars().count();
        if width > MAX_LINE {
            return Err(ERROR.into());
        }
        if n == s.len() {
            return Ok(width);
        }
        s = &s[n + 1..];
        width = 0;
    }
}

/// Distinct IDs across documents let the viewport skip text comparisons
/// after cursor moves without confusing a newly opened file with the old one.
fn revision_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Ending {
    #[default]
    Lf,
    CrLf,
    Cr,
}
impl Ending {
    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::CrLf => "CRLF",
            Self::Cr => "CR",
        }
    }
    pub fn string(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
            Self::Cr => "\r",
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Format {
    pub ending: Ending,
    pub bom: bool,
}

#[derive(Clone, Default)]
pub struct Revision {
    pub text: Rope,
    pub pos: usize,
    pub anchor: usize,
    pub(crate) id: u64,
    // Absolute (scalar, byte) for the last grapheme step in this immutable
    // revision. Random jumps miss this hint and use the normal rope lookup.
    step_hint: std::cell::Cell<Option<(usize, usize)>>,
}
impl Revision {
    pub fn range(&self) -> Range<usize> {
        self.pos.min(self.anchor)..self.pos.max(self.anchor)
    }
    pub fn selected(&self) -> String {
        self.text.slice(self.range()).to_string()
    }
    pub fn location(&self) -> (usize, usize) {
        let line = self.text.char_to_line(self.pos);
        (line, self.pos - self.text.line_to_char(line))
    }
    pub fn line(&self, n: usize) -> String {
        let mut line = self.text.line(n).to_string();
        if line.ends_with('\n') {
            line.pop();
        }
        line
    }
    pub fn line_end(&self, n: usize) -> usize {
        if n + 1 < self.text.len_lines() {
            self.text.line_to_char(n + 1) - 1
        } else {
            self.text.len_chars()
        }
    }
    /// Use absolute byte offsets so a chunk edge cannot masquerade as
    /// start or end of text. A split cluster (including a regional-indicator
    /// pair or a sequence of joined emoji) may need adjacent chunks.
    fn local_grapheme(&self, right: bool) -> Option<usize> {
        if (right && self.pos == self.text.len_chars()) || (!right && self.pos == 0) {
            return Some(self.pos);
        }
        let (chunk, base, char_base, _) = self.text.chunk_at_char(self.pos - usize::from(!right));
        let at = match self.step_hint.get() {
            Some((pos, byte)) if pos == self.pos => byte.checked_sub(base)?,
            _ => ropey::str_utils::char_to_byte_idx(chunk, self.pos - char_base),
        };
        let mut cursor = GraphemeCursor::new(base + at, self.text.len_bytes(), true);
        let boundary = if right {
            cursor.next_boundary(chunk, base)
        } else {
            cursor.prev_boundary(chunk, base)
        }
        .ok()??;
        // Count only scalars crossed by this step, not the whole leaf prefix.
        let end = boundary.checked_sub(base)?;
        let pos = if right {
            self.pos + chunk.get(at..end)?.chars().count()
        } else {
            self.pos.checked_sub(chunk.get(end..at)?.chars().count())?
        };
        self.step_hint.set(Some((pos, boundary)));
        Some(pos)
    }

    pub fn adjacent(&self, right: bool, word: bool) -> usize {
        if !word {
            if let Some(pos) = self.local_grapheme(right) {
                return pos;
            }
        }
        let (n, c) = self.location();
        if right && self.pos == self.line_end(n) {
            return (self.pos + 1).min(self.text.len_chars());
        }
        if !right && c == 0 {
            return self.pos.saturating_sub(1);
        }
        let start = self.pos - c;
        let line = self.text.slice(start..self.line_end(n));
        let s = std::borrow::Cow::<str>::from(line);
        let at = line.char_to_byte(c);
        let b = if word {
            let mut indices = s.unicode_word_indices().map(|(i, _)| i);
            if right {
                indices.find(|&i| i > at).unwrap_or(s.len())
            } else {
                indices.take_while(|&i| i < at).last().unwrap_or(0)
            }
        } else {
            // Giving the cursor the entire logical line preserves context for
            // regional indicator pairs and emoji joined by zero-width joiners.
            let mut cursor = GraphemeCursor::new(at, s.len(), true);
            if right {
                cursor
                    .next_boundary(&s, 0)
                    .ok()
                    .flatten()
                    .unwrap_or(s.len())
            } else {
                cursor.prev_boundary(&s, 0).ok().flatten().unwrap_or(0)
            }
        };
        start + line.byte_to_char(b)
    }
}

// Keep only a small overlap between an owned clipboard allocation and
// the rope being built. Shrink from the end so no prefix needs shifting.
const PASTE_BLOCK: usize = 512 * 1024;

/// Walk backwards to reclaim clipboard storage as each block is consumed.
/// Keep CRLF and UTF-8 scalars whole. Validate each normalized block once,
/// while it is still hot in cache. No changes are visible until commit.
fn paste_rope(mut input: Vec<u8>, left: usize, mut right: usize) -> Result<Rope> {
    let mut tail = Rope::new();
    while !input.is_empty() {
        let mut start = input.len().saturating_sub(PASTE_BLOCK);
        while start > 0 && input[start] & 0xc0 == 0x80 {
            start -= 1;
        }
        if start > 0 && input[start - 1] == b'\r' && input[start] == b'\n' {
            start -= 1;
        }
        let s = crate::files::compact_paste(&mut input[start..])?;
        // The last line joins the validated suffix. Only the first block
        // in document order can join the original prefix.
        let width = check_lines(s, if start == 0 { left } else { 0 })?;
        if width + right > MAX_LINE {
            return Err("Joining these lines would exceed 16,384 characters.".into());
        }
        if start != 0 {
            right = match s.split_once('\n') {
                Some((first, _)) => first.chars().count(),
                None => width + right,
            };
        }
        let mut block = Rope::from_str(s);
        input.truncate(start);
        input.shrink_to_fit();
        block.append(tail);
        tail = block;
    }
    Ok(tail)
}

/// Scalar bounds of one unchanged line boundary pair, before and after a
/// local edit. The start is shared and each end excludes the newline.
/// Revision IDs make this safe across navigation, undo and branching.
struct LineEdit {
    before: u64,
    after: u64,
    line: usize,
    start: usize,
    old_end: usize,
    new_end: usize,
    replaced: Range<usize>,
}

impl LineEdit {
    fn bounds(&self, id: u64) -> Option<Range<usize>> {
        let end = if self.after == id {
            self.new_end
        } else if self.before == id {
            self.old_end
        } else {
            return None;
        };
        Some(self.start..end)
    }
}

/// A save point records the revision and the output format separately.
/// `reveal` also changes on navigation. It guards delayed clipboard replies.
pub struct Document {
    pub now: Revision,
    pub(crate) origin: u64,
    // Source ID, target ID and changed row for the latest local edit.
    // The pair is directional only for the text delta. Either direction
    // identifies the same row, including a one-step undo or redo.
    line_edit: Option<LineEdit>,
    past: VecDeque<Revision>,
    future: Vec<Revision>,
    pub limit: usize,
    finder: Option<search::Pattern>,
    last_count: Option<Box<search::LastCount>>,
    nearby: Option<Box<search::Nearby>>,
    saved: u64,
    pub format: Format,
    original: Format,
    typing: bool,
    pub reveal: u64,
}
impl Document {
    pub fn new(s: &str, format: Format, limit: usize) -> Self {
        Self::from_rope(Rope::from_str(s), format, limit)
    }
    pub fn from_rope(text: Rope, format: Format, limit: usize) -> Self {
        let id = revision_id();
        Self {
            now: Revision {
                text,
                id,
                ..Default::default()
            },
            origin: id,
            line_edit: None,
            past: VecDeque::new(),
            future: vec![],
            limit: limit.min(1000),
            finder: None,
            last_count: None,
            nearby: None,
            saved: id,
            format,
            original: format,
            typing: false,
            reveal: 1,
        }
    }
    pub fn modified(&self) -> bool {
        self.now.id != self.saved || self.format != self.original
    }
    pub fn mark_saved(&mut self) {
        self.saved = self.now.id;
        self.original = self.format;
        self.typing = false;
    }
    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }
    pub fn trim(&mut self, limit: usize) {
        self.limit = limit.min(1000);
        // Drop the farthest redo entries first. Draining the prefix
        // shifts surviving revisions once, even when clearing all history.
        let excess = (self.past.len() + self.future.len()).saturating_sub(self.limit);
        let redo = excess.min(self.future.len());
        self.future.drain(..redo);
        self.past.drain(..excess - redo);
        self.typing = false;
    }
    pub fn move_to(&mut self, n: usize, select: bool) {
        self.now.pos = n.min(self.now.text.len_chars());
        if !select {
            self.now.anchor = self.now.pos;
        }
        self.typing = false;
        self.reveal += 1;
    }
    pub fn select(&mut self, r: Range<usize>) {
        self.move_to(r.start, false);
        self.move_to(r.end, true);
    }
    pub fn select_word(&mut self) {
        let (n, c) = self.now.location();
        let mut start = 0;
        for piece in self.now.line(n).split_word_bounds() {
            let end = start + piece.chars().count();
            if c < end {
                let base = self.now.text.line_to_char(n);
                self.select(base + start..base + end);
                break;
            }
            start = end;
        }
    }
    pub fn step(&mut self, redo: bool) {
        let item = if redo {
            self.future.pop()
        } else {
            self.past.pop_back()
        };
        if let Some(next) = item {
            let old = std::mem::replace(&mut self.now, next);
            if redo {
                self.past.push_back(old)
            } else {
                self.future.push(old)
            }
            self.typing = false;
            self.reveal += 1;
        }
    }
    fn commit(&mut self, text: Rope, pos: usize, typing: bool) {
        // All validation must finish before this point. Only this method
        // creates a new revision or invalidates the redo branch.
        let prev = std::mem::replace(
            &mut self.now,
            Revision {
                text,
                pos,
                anchor: pos,
                id: revision_id(),
                step_hint: Default::default(),
            },
        );
        self.future.clear();
        if self.limit > 0 && !(typing && self.typing) {
            self.past.push_back(prev);
            while self.past.len() > self.limit {
                self.past.pop_front();
            }
        }
        self.typing = typing;
        self.reveal += 1;
    }
    pub fn changed_line(&self, before: u64) -> Option<usize> {
        let edit = self.line_edit.as_ref()?;
        let pair = (before, self.now.id);
        (pair == (edit.before, edit.after) || pair == (edit.after, edit.before))
            .then_some(edit.line)
    }

    pub fn known_bounds(&self, n: usize) -> Option<Range<usize>> {
        let edit = self.line_edit.as_ref()?;
        if n != edit.line {
            return None;
        }
        edit.bounds(self.now.id)
    }

    // A caret can sit exactly at the end of the line, including on an
    // empty line. Moving it outside the row falls back to the rope.
    fn known_line(&self, r: Range<usize>) -> Option<(usize, Range<usize>)> {
        let edit = self.line_edit.as_ref()?;
        let bounds = edit.bounds(self.now.id)?;
        (bounds.start <= r.start && r.end <= bounds.end).then_some((edit.line, bounds))
    }

    pub fn location(&self) -> (usize, usize) {
        let pos = self.now.pos;
        self.known_line(pos..pos)
            .map_or_else(|| self.now.location(), |(n, b)| (n, pos - b.start))
    }

    pub fn cursor_line(&self) -> usize {
        let pos = self.now.pos;
        self.known_line(pos..pos)
            .map_or_else(|| self.now.text.char_to_line(pos), |(n, _)| n)
    }

    // Retyping, pasting or deleting the same span immediately after undo can
    // reuse the immutable rope already at the top of the redo stack. Compare
    // the actual inserted scalars, never the saved caret (it may have moved).
    // Only borrow the text. A normal commit still gives a new branch its own
    // ID, save status, typing group and empty redo stack.
    fn matching_redo(&self, range: &Range<usize>, input: &str) -> Option<Rope> {
        let redo = self.future.last()?;
        let edit = self.line_edit.as_ref()?;
        if self.now.id != edit.before || redo.id != edit.after || *range != edit.replaced {
            return None;
        }
        let retained = edit.old_end - range.end;
        let inserted = range.start..edit.new_end - retained;
        (redo.text.slice(inserted) == input).then(|| redo.text.clone())
    }

    pub fn paste(&mut self, s: String) -> Result<()> {
        if s.len() > MAX_BYTES {
            return Err("Pasted content exceeds 16 MiB.".into());
        }
        let r = self.now.range();
        if s.len() < 2 * PASTE_BLOCK {
            if !s.contains('\r') {
                return self.edit(r, &s, false);
            }
            return self.edit(r, crate::files::compact_paste(&mut s.into_bytes())?, false);
        }

        // Even after CRLF contraction a large paste cannot fit on one
        // logical line. Leave the single-line edit cache to ordinary edits.
        let text = &self.now.text;
        if r.end > text.len_chars() {
            return Err("Invalid paste range.".into());
        }
        let left = r.start - text.line_to_char(text.char_to_line(r.start));
        let right = self.now.line_end(text.char_to_line(r.end)) - r.end;
        let paste = paste_rope(s.into_bytes(), left, right)?;
        let removed = text.slice(r.clone());
        if text.len_bytes() - removed.len_bytes() + paste.len_bytes() > MAX_BYTES {
            return Err("This edit would exceed 16 MiB.".into());
        }
        if removed == paste.slice(..) {
            self.move_to(r.end, false);
            return Ok(());
        }
        let pos = r.start + paste.len_chars();
        let next = if r.len() == text.len_chars() {
            paste
        } else {
            let mut next = text.clone();
            let suffix = next.split_off(r.end);
            next.remove(r.start..);
            next.append(paste);
            next.append(suffix);
            next
        };
        self.commit(next, pos, false);
        self.line_edit = None;
        Ok(())
    }

    pub fn edit(&mut self, r: Range<usize>, s: &str, typing: bool) -> Result<()> {
        if r.start > r.end || r.end > self.now.text.len_chars() {
            return Err("Invalid edit range.".into());
        }
        if r.is_empty() && s.is_empty() {
            return Ok(());
        }
        let text = &self.now.text;
        if s.len() > MAX_BYTES || memchr::memchr2(b'\r', b'\0', s.as_bytes()).is_some() {
            return Err("Invalid text or pasted content exceeds 16 MiB.".into());
        }
        let removed = (!r.is_empty()).then(|| text.slice(r.clone()));
        let bytes = text.len_bytes() - removed.map_or(0, |part| part.len_bytes()) + s.len();
        if bytes > MAX_BYTES {
            return Err("This edit would exceed 16 MiB.".into());
        }
        // Check the two retained joins as well as inserted interior lines.
        let (line, last, start, end) = if let Some((n, bounds)) = self.known_line(r.clone()) {
            (n, n, bounds.start, bounds.end)
        } else {
            let line = text.char_to_line(r.start);
            let last = if r.is_empty() {
                line
            } else {
                text.char_to_line(r.end)
            };
            (line, last, text.line_to_char(line), self.now.line_end(last))
        };
        let left = r.start - start;
        let right = end - r.end;
        let width = check_lines(s, left)?;
        if width + right > MAX_LINE {
            return Err("Joining these lines would exceed 16,384 characters.".into());
        }
        if removed.is_some_and(|part| part == s) {
            self.move_to(r.end, false);
            return Ok(());
        }
        // Reusing the live rope during a typing group avoids cloning and
        // immediately dropping a path through the tree on every keypress.
        // The untouched suffix has a known scalar length. Ropey already
        // counts the inserted text, so avoid scanning a large paste again.
        let suffix = text.len_chars() - r.end;
        let local = line == last && !s.contains('\n');
        let next = if let Some(reuse) = self.matching_redo(&r, s) {
            reuse
        } else {
            let mut next = if self.limit == 0 || (typing && self.typing && r.is_empty()) {
                std::mem::take(&mut self.now.text)
            } else {
                text.clone()
            };
            if !r.is_empty() {
                next.remove(r.clone())
            }
            if !s.is_empty() {
                next.insert(r.start, s);
            }
            next
        };
        if !r.is_empty() {
            self.typing = false;
        }
        let previous = self.now.id;
        let pos = next.len_chars() - suffix;
        self.commit(next, pos, typing);
        self.line_edit = local.then_some(LineEdit {
            before: previous,
            after: self.now.id,
            line,
            start,
            old_end: end,
            new_end: pos + right,
            replaced: r,
        });
        Ok(())
    }
    pub fn insert(&mut self, s: &str, typing: bool) -> Result<()> {
        self.edit(self.now.range(), s, typing)
    }
    pub fn delete(&mut self, right: bool, word: bool) -> Result<()> {
        let mut r = self.now.range();
        if r.is_empty() {
            let p = self.now.adjacent(right, word);
            r = p.min(self.now.pos)..p.max(self.now.pos);
        }
        self.edit(r, "", false)
    }
    pub fn stats(&self) -> String {
        let selected = !self.now.range().is_empty();
        let s = if selected {
            self.now.text.slice(self.now.range())
        } else {
            self.now.text.slice(..)
        };
        // Account for words straddling a rope chunk without flattening the file.
        let mut words = 0;
        let mut continued = false;
        let in_word = |c: char| !c.is_whitespace() && !('\u{1c}'..='\u{1f}').contains(&c);
        for chunk in s.chunks().filter(|part| !part.is_empty()) {
            words += engine::word_count(chunk);
            if continued && chunk.starts_with(in_word) {
                words -= 1;
            }
            continued = chunk.ends_with(in_word);
        }
        format!(
            "{} · {} words    {} characters    {} lines    {} UTF-8 bytes",
            if selected { "Selection" } else { "Document" },
            words,
            s.len_chars(),
            if s.len_chars() == 0 { 0 } else { s.len_lines() },
            s.len_bytes()
        )
    }
}
