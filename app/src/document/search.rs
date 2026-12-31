// SPDX-License-Identifier: GPL-2.0-only
//! Literal, Unicode-aware search on rope storage.
//!
//! Single-line patterns cannot match across a newline, so batches can end
//! there without overlap. Using the same boundaries in reverse preserves
//! left-to-right non-overlap semantics for Previous. A multiline pattern
//! uses a lookahead measured in scalars. Batch boundaries never split a
//! match, including case-folded matches of differing UTF-8 byte lengths.
//!
//! Single-byte counts can skip batching when the entire simple-fold class
//! is ASCII. The same Unicode tables drive nearby Find and the regex path.
use super::{Document, MAX_BYTES, MAX_LINE, Result};
use regex::{Regex, RegexBuilder};
use regex_syntax::hir::{ClassUnicode, ClassUnicodeRange};
use ropey::{Rope, RopeBuilder};
use std::ops::Range;

const BATCH: usize = 32 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Search {
    Next,
    Previous,
    Count,
    One,
    All,
}

/// A short literal often occurs close to the cursor. Until a longer scan
/// is needed, keep just its simple-fold classes instead of a compiled regex.
/// Both paths use the same Unicode tables, including ſ, K and final sigma.
pub(super) struct Nearby {
    needle: String,
    folded: Option<Vec<ClassUnicode>>,
    scalars: usize,
}

fn fold_class(c: char) -> ClassUnicode {
    let mut class = ClassUnicode::new([ClassUnicodeRange::new(c, c)]);
    class.case_fold_simple();
    class
}

impl Nearby {
    fn new(query: &str, case: bool) -> Self {
        let folded = (!case).then(|| query.chars().map(fold_class).collect());
        Self {
            needle: query.into(),
            folded,
            scalars: query.chars().count(),
        }
    }

    fn find_in(&self, window: &str) -> Option<usize> {
        let byte = if let Some(classes) = &self.folded {
            let accepts = |class: &ClassUnicode, c: char| {
                class
                    .ranges()
                    .iter()
                    .any(|r| r.start() <= c && c <= r.end())
            };
            let (first, rest) = classes.split_first()?;
            let matches_suffix = |start: usize| {
                let mut chars = window[start..].chars();
                rest.iter()
                    .all(|class| chars.next().is_some_and(|c| accepts(class, c)))
            };
            // Only prefilter when the complete fold class is two ASCII
            // bytes. K/K and S/ſ still need the Unicode path. ASCII
            // candidates always land on scalar boundaries, even in UTF-8.
            let ascii = |r: &ClassUnicodeRange| r.start() == r.end() && r.start().is_ascii();
            match first.ranges() {
                [a, b] if ascii(a) && ascii(b) => {
                    let bytes = window.as_bytes();
                    let prefix = &bytes[..bytes.len().min(129 * 4)];
                    memchr::memchr2_iter(a.start() as u8, b.start() as u8, prefix)
                        .find(|&at| matches_suffix(at + 1))?
                }
                _ => {
                    window
                        .char_indices()
                        .take(129)
                        .find(|&(i, c)| accepts(first, c) && matches_suffix(i + c.len_utf8()))?
                        .0
                }
            }
        } else {
            window.find(&self.needle)?
        };
        Some(byte)
    }

    fn find(&self, text: &Rope, start: usize) -> Option<(Range<usize>, usize)> {
        use ropey::str_utils::{byte_to_char_idx, byte_to_line_idx, char_to_byte_idx};
        // Resolve offsets locally for hits within one leaf. A complete
        // literal there must precede any match extending into the next leaf.
        let (leaf, _, base, row) = text.chunk_at_char(start);
        let from = char_to_byte_idx(leaf, start - base);
        if let Some(byte) = self.find_in(&leaf[from..]) {
            let at = base + byte_to_char_idx(leaf, from + byte);
            return Some((
                at..at + self.scalars,
                row + byte_to_line_idx(leaf, from + byte),
            ));
        }
        let edge = base + leaf.chars().count();
        let end = text.len_chars().min(start + 128 + self.scalars);
        if edge >= end {
            return None;
        }
        // Only copy across a seam, and start with enough overlap to
        // include a query whose first scalar is in the previous leaf.
        let from = start.max(edge.saturating_sub(self.scalars - 1));
        let window = std::borrow::Cow::<str>::from(text.slice(from..end));
        let byte = self.find_in(&window)?;
        let at = from + byte_to_char_idx(&window, byte);
        Some((at..at + self.scalars, text.char_to_line(at)))
    }
}

pub(super) struct Pattern {
    needle: String,
    case: bool,
    re: Regex,
    multiline: Option<usize>,
}
impl Pattern {
    fn new(query: &str, case: bool) -> Result<Self> {
        if query.is_empty() {
            return Err("Enter text to find.".into());
        }
        if query.len() > MAX_LINE * 4 && !query.contains('\n') {
            return Err("Search text exceeds the line limit.".into());
        }
        let re = RegexBuilder::new(&regex::escape(query))
            .case_insensitive(!case)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            multiline: query.contains('\n').then(|| query.chars().count()),
            needle: query.into(),
            case,
            re,
        })
    }
    fn batches<'a>(&'a self, text: &'a Rope, bytes: Range<usize>, backwards: bool) -> Batches<'a> {
        Batches {
            text,
            bytes,
            backwards: backwards && self.multiline.is_none(),
            buffer: String::new(),
            limit: BATCH,
            pattern: self,
        }
    }
    fn find(&self, text: &Rope, bytes: Range<usize>, backwards: bool) -> Option<Range<usize>> {
        // A hit wholly inside the first leaf precedes any hit crossing
        // its boundary (literal matches have a fixed scalar count). On a
        // miss, start the usual scan at the original position for overlap.
        if !backwards && !bytes.is_empty() {
            let (leaf, base, _, _) = text.chunk_at_byte(bytes.start);
            let local = &leaf[bytes.start - base..(bytes.end - base).min(leaf.len())];
            if let Some(hit) = self.re.find(local) {
                return Some(bytes.start + hit.start()..bytes.start + hit.end());
            }
        }
        let mut batches = self.batches(text, bytes, backwards);
        // F3 generally lands on the same line or a nearby line. Expand
        // subsequent batches if we have to scan farther.
        if self.multiline.is_none() {
            batches.limit = 1024;
        }
        let mut last = None;
        while let Some((base, s, _)) =
            batches.next(last.as_ref().map_or(0, |m: &Range<usize>| m.end))
        {
            let found = if backwards {
                self.re.find_iter(s).last()
            } else {
                self.re.find(s)
            };
            if let Some(m) = found {
                last = Some(base + m.start()..base + m.end());
                if !backwards || self.multiline.is_none() {
                    break;
                }
            }
        }
        last
    }

    /// Build a single candidate for undo. Unmodified sections are sliced
    /// from the original tree, sharing their leaves with the old revision.
    /// No replacement vector or list of match positions is retained.
    fn replace(&self, text: &Rope, value: &str) -> Result<(Option<Rope>, usize)> {
        if value.contains(['\0', '\r']) {
            return Err("Replacement must be plain text.".into());
        }
        let mut batches = self.batches(text, 0..text.len_bytes(), false);
        let mut out = Rope::new();
        let mut scratch = String::new();
        let mut shared_start = 0;
        let mut count = 0;
        let mut width = 0;
        let exact = self.case.then(|| memchr::memmem::Finder::new(&self.needle));
        let mut resume = 0;
        while let Some((base, s, boundary)) = batches.next(resume) {
            let mut last = 0;
            let mut changed = RopeBuilder::new();
            let mut size = out.len_bytes() + base - shared_start;
            scratch.clear();
            // Coalesce tiny fragments before validating and appending. A large
            // replacement can bypass scratch so its capacity stays bounded.
            let mut append = |part: &str| -> Result<()> {
                size += part.len();
                if size > MAX_BYTES {
                    return Err("Replacement exceeds 16 MiB. No changes made.".into());
                }
                if scratch.len() + part.len() > BATCH * 2 {
                    width = super::check_lines(&scratch, width)?;
                    changed.append(&scratch);
                    scratch.clear();
                }
                if part.len() > BATCH * 2 {
                    width = super::check_lines(part, width)?;
                    changed.append(part);
                } else {
                    scratch.push_str(part)
                }
                Ok(())
            };
            let mut replace = |start: usize, end: usize| -> Result<()> {
                count += 1;
                resume = base + end;
                if &s[start..end] != value {
                    append(&s[last..start])?;
                    append(value)?;
                    last = end;
                }
                Ok(())
            };
            if let Some(finder) = &exact {
                for start in finder.find_iter(s.as_bytes()) {
                    replace(start, start + self.needle.len())?;
                }
            } else {
                for m in self.re.find_iter(s) {
                    replace(m.start(), m.end())?;
                }
            }
            let s = &s[..boundary.max(resume.saturating_sub(base))];
            if last == 0 {
                // A multiline replacement can join a line in a changed
                // batch to an unchanged suffix. Validate that join as well.
                if self.multiline.is_some() {
                    width = super::check_lines(s, width)?;
                }
                continue;
            }
            append(&s[last..])?;
            width = super::check_lines(&scratch, width)?;
            changed.append(&scratch);
            if shared_start < base {
                out.append(text.byte_slice(shared_start..base).into());
            }
            out.append(changed.finish());
            shared_start = base + s.len();
        }
        if shared_start == 0 {
            return Ok((None, count));
        }
        if out.len_bytes() + text.len_bytes() - shared_start > MAX_BYTES {
            return Err("Replacement exceeds 16 MiB. No changes made.".into());
        }
        if shared_start < text.len_bytes() {
            out.append(text.byte_slice(shared_start..).into());
        }
        Ok((Some(out), count))
    }
}

/// Byte ranges are valid UTF-8 boundaries. The scratch buffer lives for one
/// operation, so a large query does not pin memory between keypresses.
struct Batches<'a> {
    text: &'a Rope,
    pattern: &'a Pattern,
    bytes: Range<usize>,
    backwards: bool,
    buffer: String,
    limit: usize,
}
impl Batches<'_> {
    /// Return the base byte, searchable slice and number of bytes settled
    /// without lookahead. Supply the previous match end on the next call
    /// to consume any part of the lookahead used by that match.
    fn next(&mut self, resume: usize) -> Option<(usize, &str, usize)> {
        if self.pattern.multiline.is_some() {
            self.bytes.start = self.bytes.start.max(resume);
        }
        if self.bytes.is_empty() {
            return None;
        }
        let mut span = self.bytes.clone();
        let mut cut = None;
        if span.len() > self.limit {
            if let Some(len) = self.pattern.multiline {
                // Every literal match consumes exactly len Unicode scalars.
                // Include enough lookahead to settle all starts before cut.
                // A long needle also increases the stride to avoid rescanning
                // a long overlap many times. Walk forward even for Previous
                // so overlapping occurrences resolve exactly as find_iter.
                let start = self.text.byte_to_char(span.start);
                let stop = self.text.byte_to_char(span.end);
                let boundary = start + (BATCH / 2).max(len);
                if boundary + len - 1 < stop {
                    cut = Some(self.text.char_to_byte(boundary) - span.start);
                    span.end = self.text.char_to_byte(boundary + len - 1);
                }
            } else if self.backwards {
                let line = self.text.byte_to_line(span.end - self.limit);
                span.start = span.start.max(self.text.line_to_byte(line));
            } else {
                let line = self.text.byte_to_line(span.start + self.limit);
                span.end = span.end.min(self.text.line_to_byte(line + 1));
            }
        }
        self.limit = BATCH;
        let base = span.start;
        let part = self.text.byte_slice(span.clone());
        let s = if let Some(s) = part.as_str() {
            s
        } else {
            self.buffer.clear();
            self.buffer.reserve(part.len_bytes());
            self.buffer.extend(part.chunks());
            &self.buffer
        };
        // A lookahead of len - 1 scalars cannot contain a complete
        // match by itself. Each reported match therefore starts before
        // the cut and fully determines whether to advance beyond it.
        let taken = cut.unwrap_or(s.len());
        if self.backwards {
            self.bytes.end = base;
        } else {
            self.bytes.start = base + taken;
        }
        Some((base, s, taken))
    }
}

/// Count each distinct ASCII alternative with memchr's bulk counter.
/// Reject any wider class, including K/K and S/ſ. Neither UTF-8
/// continuation bytes nor chunk boundaries can hide an ASCII match.
fn count_folded_byte(text: &Rope, byte: u8) -> Option<usize> {
    let class = fold_class(char::from(byte));
    let single = |r: &ClassUnicodeRange| r.start() == r.end() && r.start().is_ascii();
    match class.ranges() {
        [one] if single(one) => Some(count_literal(text, &[byte])),
        [a, b] if single(a) && single(b) => {
            let count = |s: &str, c: char| memchr::memchr_iter(c as u8, s.as_bytes()).count();
            Some(
                text.chunks()
                    .map(|s| count(s, a.start()) + count(s, b.start()))
                    .sum(),
            )
        }
        _ => None,
    }
}

/// Count short case-sensitive literals directly in the rope. A UTF-8
/// literal can only start and end on scalar boundaries, so even a suffix
/// that starts inside a multibyte scalar is safe to search as bytes.
/// Keep only the unmatched tail and at most one prefix across a seam.
fn count_literal(text: &Rope, needle: &[u8]) -> usize {
    if needle.is_empty() {
        return 0;
    }
    if needle.len() == 1 {
        return text
            .chunks()
            .map(|s| memchr::memchr_iter(needle[0], s.as_bytes()).count())
            .sum();
    }
    let overlap = needle.len() - 1;
    let finder = memchr::memmem::Finder::new(needle);
    let mut seam = Vec::new();
    let mut count = 0;
    for chunk in text.chunks() {
        let mut bytes = chunk.as_bytes();
        if !seam.is_empty() {
            let prior = seam.len();
            seam.extend_from_slice(&bytes[..bytes.len().min(overlap)]);
            // Each side is shorter than one match. At most one
            // non-overlapping hit can cross this boundary.
            if let Some(at) = finder.find(&seam) {
                count += 1;
                bytes = &bytes[at + needle.len() - prior..];
            } else if bytes.len() < overlap {
                // Very short leaves can span several boundaries.
                seam.drain(..seam.len().saturating_sub(overlap));
                continue;
            }
            seam.clear();
        }
        // Keep the offset of the last complete hit so the seam cannot
        // count a second match starting inside it.
        let mut consumed = 0;
        for at in finder.find_iter(bytes) {
            count += 1;
            consumed = at + needle.len();
        }
        let tail = consumed.max(bytes.len().saturating_sub(overlap));
        // Only a possible start of the literal can continue into
        // another leaf. Most leaves need no seam storage or second scan.
        if let Some(i) = memchr::memchr(needle[0], &bytes[tail..]) {
            if seam.capacity() == 0 {
                seam.reserve(overlap * 2);
            }
            seam.extend_from_slice(&bytes[tail + i..]);
        }
    }
    count
}

/// Keep one rare Unicode scalar's positions, plus a few presence facts.
/// These describe a single immutable revision and can serve many queries.
/// Offsets fit in u32 under the 16 MiB file limit.
#[derive(Default)]
struct AnchorIndex {
    absent: Vec<char>,
    common: Vec<char>,
    anchor: char,
    positions: Vec<u32>,
}

impl AnchorIndex {
    const LIMIT: usize = 256;

    fn remember(list: &mut Vec<char>, c: char) {
        if list.len() == 8 {
            list.remove(0);
        }
        list.push(c);
    }

    /// The sample only chooses a candidate. Only a full scan can prove
    /// absence. A UTF-8 scalar cannot straddle two Ropey chunks, even when
    /// the surrounding literal spans multiple chunks. Use the complete
    /// scalar because its individual bytes may occur in unrelated letters.
    fn count(&mut self, text: &Rope, query: &str) -> Option<usize> {
        if self.absent.iter().any(|&c| query.contains(c)) {
            return Some(0);
        }
        if !self.positions.is_empty() {
            if let Some(at) = query.find(self.anchor) {
                return Some(self.verify(text, query.as_bytes(), at));
            }
        }
        // Sample away from file headers. When every scalar is common,
        // leave the original dense and seam-aware matcher in charge.
        let sample = text.chunk_at_byte(text.len_bytes() / 2).0;
        let (at, c) = query
            .char_indices()
            .rev()
            .find(|&(_, c)| !self.common.contains(&c) && !sample.contains(c))?;
        let mut positions = Vec::new();
        let mut base = 0;
        let mut utf8 = [0; 4];
        let finder = memchr::memmem::Finder::new(c.encode_utf8(&mut utf8).as_bytes());
        for chunk in text.chunks() {
            for i in finder.find_iter(chunk.as_bytes()) {
                if positions.len() == Self::LIMIT {
                    Self::remember(&mut self.common, c);
                    return None;
                }
                positions.push((base + i) as u32);
            }
            base += chunk.len();
        }
        if positions.is_empty() {
            Self::remember(&mut self.absent, c);
            return Some(0);
        }
        self.anchor = c;
        self.positions = positions;
        Some(self.verify(text, query.as_bytes(), at))
    }

    /// A fixed offset gives one candidate start per occurrence, in order.
    /// A candidate can land inside a UTF-8 scalar. Compare bytes across
    /// seams without slicing a str at an unverified scalar boundary.
    /// Consume only complete, non-overlapping matches.
    fn verify(&self, text: &Rope, needle: &[u8], at: usize) -> usize {
        let mut count = 0;
        let mut consumed = 0;
        for &offset in &self.positions {
            let Some(start) = (offset as usize).checked_sub(at) else {
                continue;
            };
            if start < consumed || start + needle.len() > text.len_bytes() {
                continue;
            }
            let (chunk, base, _, _) = text.chunk_at_byte(start);
            let remaining = &chunk.as_bytes()[start - base..];
            let hit = if remaining.len() >= needle.len() {
                remaining.starts_with(needle)
            } else {
                text.bytes_at(start)
                    .take(needle.len())
                    .eq(needle.iter().copied())
            };
            if hit {
                count += 1;
                consumed = start + needle.len();
            }
        }
        count
    }
}

/// One bounded exact count. Revision IDs identify immutable content
/// across movement, replacements, coalesced edits and history steps.
#[derive(Default)]
pub(super) struct LastCount {
    revision: u64,
    needle: String,
    matches: usize,
    index: AnchorIndex,
}

impl LastCount {
    fn count(&mut self, revision: u64, text: &Rope, query: &str) -> usize {
        if self.revision != revision {
            self.revision = revision;
            self.index = AnchorIndex::default();
        } else if self.needle == query {
            return self.matches;
        }
        let bytes = query.as_bytes();
        let indexed = if bytes.contains(&b'\n') {
            self.index.count(text, query)
        } else {
            None
        };
        self.matches = indexed.unwrap_or_else(|| count_literal(text, bytes));
        self.needle.clear();
        self.needle.push_str(query);
        self.matches
    }
}

impl Document {
    pub fn search(&mut self, query: &str, value: &str, case: bool, op: Search) -> Result<String> {
        if op == Search::Count && !case && query.len() == 1 {
            if let Some(n) = count_folded_byte(&self.now.text, query.as_bytes()[0]) {
                return Ok(format!("{n} matches"));
            }
        }
        // Bound seam work independently of the size of long user queries.
        // Longer literals and case-folded searches retain scalar batching.
        if op == Search::Count && case && (1..=256).contains(&query.len()) {
            let n = if self.now.text.len_bytes() >= 64 * 1024 {
                self.last_count.get_or_insert_with(Box::default).count(
                    self.now.id,
                    &self.now.text,
                    query,
                )
            } else {
                self.last_count = None;
                count_literal(&self.now.text, query.as_bytes())
            };
            return Ok(format!("{n} matches"));
        }
        if self
            .finder
            .as_ref()
            .is_none_or(|p| p.needle != query || p.case != case)
        {
            // On a miss restart at the original cursor, so a match that
            // crosses the window edge or wraps is never skipped. Keep the
            // compiled fallback for repeated sparse searches.
            if op == Search::Next && (1..=32).contains(&query.len()) {
                self.finder = None;
                if self
                    .nearby
                    .as_ref()
                    .is_none_or(|p| p.needle != query || p.folded.is_none() != case)
                {
                    self.nearby = Some(Box::new(Nearby::new(query, case)));
                }
                let start = self.now.range().end;
                if let Some((hit, row)) = self
                    .nearby
                    .as_ref()
                    .and_then(|pattern| pattern.find(&self.now.text, start))
                {
                    let line = row + 1;
                    self.select(hit);
                    return Ok(format!("Line {line}"));
                }
            }
            self.nearby = None;
            self.finder = Some(Pattern::new(query, case)?);
        }
        let p = self.finder.as_ref().ok_or("Search pattern unavailable.")?;
        let text = &self.now.text;
        let all = 0..text.len_bytes();
        let range = self.now.range();
        match op {
            Search::Count => {
                let mut n = 0;
                let mut batches = p.batches(text, all, false);
                let mut resume = 0;
                if case {
                    let finder = memchr::memmem::Finder::new(query);
                    while let Some((base, s, _)) = batches.next(resume) {
                        let hits = finder.find_iter(s.as_bytes());
                        if p.multiline.is_none() {
                            n += hits.count();
                        } else {
                            for start in hits {
                                n += 1;
                                resume = base + start + query.len();
                            }
                        }
                    }
                } else {
                    while let Some((base, s, _)) = batches.next(resume) {
                        let hits = p.re.find_iter(s);
                        if p.multiline.is_none() {
                            n += hits.count();
                        } else {
                            for m in hits {
                                n += 1;
                                resume = base + m.end();
                            }
                        }
                    }
                }
                return Ok(format!("{n} matches"));
            }
            Search::All => {
                let (after, count) = p.replace(text, value)?;
                if let Some(after) = after {
                    let caret = self.now.pos.min(after.len_chars());
                    self.commit(after, caret, false);
                    return Ok(format!("Replaced {count} matches"));
                }
                return Ok(format!("{count} matches · unchanged"));
            }
            Search::One if !range.is_empty() => {
                let selection = text.slice(range.clone());
                // Simple case folding matches one scalar per scalar.
                if selection.len_chars() == query.chars().count() {
                    let s = std::borrow::Cow::<str>::from(selection);
                    if p.re.find(&s).is_some_and(|m| m.range() == (0..s.len())) {
                        self.edit(range, value, false)?;
                        return Ok("Replaced one match".into());
                    }
                }
            }
            _ => {}
        }
        let previous = op == Search::Previous;
        let span = if previous {
            0..text.char_to_byte(range.start)
        } else {
            text.char_to_byte(range.end)..all.end
        };
        let hit = p.find(text, span.clone(), previous).or_else(|| {
            if span == all {
                None
            } else {
                p.find(text, all, previous)
            }
        });
        if let Some(m) = hit {
            let at = text.byte_to_char(m.start);
            self.select(at..text.byte_to_char(m.end));
            Ok(format!("Line {}", self.now.text.char_to_line(at) + 1))
        } else {
            Ok("No match".into())
        }
    }
}

#[cfg(test)]
mod count_tests {
    use super::*;
    use crate::Format;

    #[test]
    fn literal_tails_match_non_overlapping_reference() {
        for len in 2..=33 {
            for gap in 0..=129 {
                for pattern in ["\n".repeat(len), format!("{}\n", "x".repeat(len - 1))] {
                    let data = format!(
                        "{}{}{}",
                        "x".repeat(900 + gap),
                        pattern.repeat(2),
                        "\n".repeat(63)
                    );
                    assert_eq!(
                        count_literal(&Rope::from_str(&data), pattern.as_bytes()),
                        data.matches(&pattern).count(),
                        "len {len}, gap {gap}"
                    );
                }
            }
        }
    }

    #[test]
    fn switching_between_dense_and_sparse_leaves_preserves_seams() {
        for query in [
            "a\nb",
            "1234\nabc",
            "aa\naaaaax",
            "0123456789\n12345",
            "1234567890\n123456",
        ] {
            let dense = query.repeat(1200);
            let sparse = format!("{}{}{}", "a".repeat(2200), query, "b".repeat(3099));
            let text = format!("{sparse}{dense}{sparse}{dense}{sparse}");
            let rope = Rope::from_str(&text);
            assert_eq!(
                count_literal(&rope, query.as_bytes()),
                text.matches(query).count()
            );
            let other = query.replace('a', "X");
            assert_eq!(
                count_literal(&rope, other.as_bytes()),
                text.matches(&other).count()
            );
        }
    }

    #[test]
    fn rare_scalar_index_checks_unicode_seams_limits_and_revisions() {
        // Put a rare symbol on each side of a leaf boundary. Offsets can
        // point into the middle of a scalar, but never into a str slice.
        let mut crossings = 0;
        for offset in 0..96 {
            let text = format!(
                "{}🔭\n🌲🔭\n🌲🔭\n🌲{}",
                "ab\n".repeat(650 + offset),
                "ab\n".repeat(2400)
            );
            let rope = Rope::from_str(&text);
            let start = text.find('🔭').unwrap();
            let (leaf, base, _, _) = rope.chunk_at_byte(start);
            if base + leaf.len() < start + "🔭\n🌲🔭".len() {
                crossings += 1;
            }
            let mut index = AnchorIndex::default();
            for q in ["🔭\n🌲🔭", "🔭\n🌲", "🌲🔭\n", "Q\n", "b\nQ", "🌲🔭\nX"] {
                assert_eq!(
                    index.count(&rope, q),
                    Some(text.matches(q).count()),
                    "{offset} {q:?}"
                );
            }
        }
        assert!(crossings > 0);
        for n in [256, 257] {
            let text = format!("{}{}", "a\n".repeat(1600), "z\n".repeat(n));
            let mut index = AnchorIndex::default();
            assert_eq!(
                index.count(&Rope::from_str(&text), "z\n"),
                (n == 256).then_some(n)
            );
            assert!(index.positions.len() <= AnchorIndex::LIMIT);
        }
        let mut d = Document::new(&"a\nb\n".repeat(18_000), Format::default(), 10);
        let check = |d: &mut Document, n| {
            for q in ["a\nΩ", "\nΩ\n", "Ω\na"] {
                assert_eq!(
                    d.search(q, "", true, Search::Count).unwrap(),
                    format!("{n} matches")
                );
            }
        };
        check(&mut d, 0);
        d.edit(40_002..40_003, "Ω", false).unwrap();
        check(&mut d, 1);
        d.step(false);
        check(&mut d, 0);
        d.step(true);
        check(&mut d, 1);
        d.edit(40_002..40_003, "δ", false).unwrap();
        check(&mut d, 0);
    }

    #[test]
    fn exact_count_cache_tracks_revision_query_and_case() {
        let mut d = Document::new(&"Ä\nb\nä\nb\n".repeat(8192), Format::default(), 10);
        let exact = |d: &mut Document| d.search("Ä\nb", "", true, Search::Count).unwrap();
        assert_eq!(exact(&mut d), "8192 matches");
        assert_eq!(d.last_count.as_ref().unwrap().revision, d.now.id);
        d.move_to(1, false);
        assert_eq!(exact(&mut d), "8192 matches");
        assert_eq!(
            d.search("Ä\nb", "", false, Search::Count).unwrap(),
            "16384 matches"
        );
        d.select(0..1);
        d.insert("x", false).unwrap();
        assert_eq!(exact(&mut d), "8191 matches");
        d.step(false);
        assert_eq!(exact(&mut d), "8192 matches");
        d.step(true);
        assert_eq!(exact(&mut d), "8191 matches");
        assert_eq!(
            d.search("x\nb", "", true, Search::Count).unwrap(),
            "1 matches"
        );
        d.move_to(0, false);
        d.insert("Ä", true).unwrap();
        assert_eq!(exact(&mut d), "8191 matches");
        d.insert("\nb", true).unwrap();
        assert_eq!(exact(&mut d), "8192 matches");
        d.search("Ä\nb", "z", true, Search::All).unwrap();
        assert_eq!(exact(&mut d), "0 matches");
        assert!(d.last_count.is_none());
    }
}
