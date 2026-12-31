// SPDX-License-Identifier: GPL-2.0-only
//! UTF-8 document operations for Metapad. The caller owns all buffers.
//!
//! The C ABI accepts null pointers for empty inputs. Nonempty inputs
//! must be initialized and readable for the call. Outputs must be writable,
//! initialized and exclusive. Overlapping inputs and outputs are rejected
//! before writing. Each buffer must lie in one allocation. No pointers
//! are retained. Count functions return
//! `usize::MAX` on errors. Discard output on failure.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]
#![deny(unsafe_op_in_unsafe_fn, unused_unsafe)]

use std::{io::Write, ops::Range, ptr, str};

/// Maximum Unicode scalars per LF-delimited line in both the editor
/// and its PDF helper. The native validate API takes a caller-defined limit.
pub const MAX_LINE: usize = 16_384;

// Address checks alone cannot establish that the caller owns this memory.
fn byte_range(ptr: *const u8, len: usize) -> Option<Range<usize>> {
    if len > isize::MAX as usize || (len != 0 && ptr.is_null()) {
        return None;
    }
    let start = ptr.addr();
    Some(start..start.checked_add(len)?)
}

/// Borrow C buffers only during `run`. Validate all ranges before creating
/// any references to caller memory. The callback cannot return a borrow.
///
/// # Safety
/// All nonempty ranges must be live, initialized single allocations per
/// the module contract. A disjoint output must be exclusively writable.
unsafe fn with_buffers<const N: usize, T>(
    raw: [(*const u8, usize); N],
    out: *mut u8,
    capacity: usize,
    run: impl FnOnce([&[u8]; N], &mut [u8]) -> T,
) -> Option<T> {
    let output = byte_range(out, capacity)?;
    let mut inputs: [*const [u8]; N] = [&[]; N];
    for (i, (ptr, len)) in raw.into_iter().enumerate() {
        if len == 0 {
            continue;
        }
        let input = byte_range(ptr, len)?;
        if capacity != 0 && output.start < input.end && input.start < output.end {
            return None;
        }
        inputs[i] = ptr::slice_from_raw_parts(ptr, len);
    }
    let dst: *mut [u8] = if capacity == 0 {
        &mut []
    } else {
        ptr::slice_from_raw_parts_mut(out, capacity)
    };
    // SAFETY: empty buffers use real empty slices. All other pointers retain
    // their original provenance and checked lengths. The caller guarantees
    // live initialized storage and exclusive access to the disjoint output.
    let (inputs, dst) = unsafe { (inputs.map(|p| &*p), &mut *dst) };
    Some(run(inputs, dst))
}

/// Check UTF-8 and the editor's scalar limit per line. Returns 0 on success,
/// 1 for NUL, 2 for an overlong line, or 3 for invalid input.
///
/// # Safety
/// Supply a readable input buffer of `len` bytes as described in the module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn validate(ptr: *const u8, len: usize, max_line: usize) -> i32 {
    let check = |[input]: [&[u8]; 1], _: &mut [u8]| {
        str::from_utf8(input).map_or(3, |text| validate_text(text, max_line))
    };
    // SAFETY: the caller supplies the input for the call. No output is requested.
    unsafe { with_buffers([(ptr, len)], std::ptr::null_mut(), 0, check) }.unwrap_or(3)
}

fn validate_text(source: &str, max_line: usize) -> i32 {
    let mut width = 0;
    for c in source.chars() {
        match c {
            '\0' => return 1,
            '\r' | '\n' | '\u{2028}' | '\u{2029}' => width = 0,
            _ => {
                width += 1;
                if width > max_line {
                    return 2;
                }
            }
        }
    }
    0
}

// Each ASCII byte has a spare high bit. Adding (128 - threshold) sets
// that bit exactly when the byte reaches the threshold, without carrying
// into the next byte. XOR two such masks to select a half-open range.
fn ascii_words(bytes: &[u8]) -> usize {
    const HIGH: u64 = u64::from_le_bytes([128; 8]);
    let at_least = |block: u64, threshold: u8| block + u64::from_le_bytes([128 - threshold; 8]);
    let mut count = 0;
    let mut preceding_space = 128;
    let mut tail = bytes;
    while let Some((block, rest)) = tail.split_first_chunk::<8>() {
        tail = rest;
        let x = u64::from_le_bytes(*block);
        // Python also treats ASCII information separators 28..32 as spaces.
        let spaces =
            ((at_least(x, 9) ^ at_least(x, 14)) | (at_least(x, 28) ^ at_least(x, 33))) & HIGH;
        let starts = !spaces & ((spaces << 8) | preceding_space);
        count += starts.count_ones() as usize;
        preceding_space = spaces >> 56;
    }
    let mut was_space = preceding_space != 0;
    for &b in tail {
        let space = matches!(b, 9..=13 | 28..=32);
        count += usize::from(was_space && !space);
        was_space = space;
    }
    count
}

/// Count runs of non-whitespace using Python's whitespace rules.
///
/// ```
/// assert_eq!(metapad::word_count("one\u{1c}two\u{2003}🌿"), 3);
/// ```
pub fn word_count(source: &str) -> usize {
    if source.is_ascii() {
        return ascii_words(source.as_bytes());
    }
    let mut in_word = false;
    let mut count = 0;
    for c in source.chars() {
        let space = c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c);
        count += usize::from(!space && !in_word);
        in_word = !space;
    }
    count
}

/// Count words in a UTF-8 buffer.
///
/// # Safety
/// Supply a readable input buffer of `len` bytes as described in the module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn words(ptr: *const u8, len: usize) -> usize {
    let count =
        |[input]: [&[u8]; 1], _: &mut [u8]| str::from_utf8(input).map_or(usize::MAX, word_count);
    // SAFETY: the caller supplies the input for the call. No output is requested.
    unsafe { with_buffers([(ptr, len)], std::ptr::null_mut(), 0, count) }.unwrap_or(usize::MAX)
}

/// Normalize CR, LF and CRLF in one pass. Returns the output length.
///
/// # Safety
/// Supply input and output buffers of `len` bytes per the module contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn normalize(ptr: *const u8, len: usize, out: *mut u8) -> usize {
    // SAFETY: the caller supplies initialized buffers for the call.
    unsafe { with_buffers([(ptr, len)], out, len, normalize_bytes) }.unwrap_or(usize::MAX)
}

fn normalize_bytes([src]: [&[u8]; 1], dst: &mut [u8]) -> usize {
    let mut n = 0;
    for (i, &b) in src.iter().enumerate() {
        if b == b'\n' && i > 0 && src[i - 1] == b'\r' {
            continue;
        }
        dst[n] = if b == b'\r' { b'\n' } else { b };
        n += 1;
    }
    n
}

// Write directly into the caller's measured buffer. A slice writer advances
// after each write and rejects overflow even if the caller miscalculated.
fn fill(source: &str, query: &str, value: &[u8], mut dst: &mut [u8]) -> std::io::Result<bool> {
    // ASCII bytes never occur inside a multibyte scalar. Equal-width
    // replacements can be vectorized without searching for each match.
    if query.len() == 1 && value.len() == 1 {
        if dst.len() != source.len() {
            return Ok(false);
        }
        let needle = query.as_bytes()[0];
        for (byte, slot) in source.bytes().zip(dst.iter_mut()) {
            *slot = if byte == needle { value[0] } else { byte };
        }
        return Ok(true);
    }
    let mut start = 0;
    for (offset, _) in source.match_indices(query) {
        dst.write_all(&source.as_bytes()[start..offset])?;
        dst.write_all(value)?;
        start = offset + query.len();
    }
    dst.write_all(&source.as_bytes()[start..])?;
    Ok(dst.is_empty())
}

/// Count non-overlapping matches when `out` is null, otherwise write into an
/// exactly sized buffer and return its byte length. Empty queries are ignored.
///
/// # Safety
/// Supply three readable buffers and, for writes, an initialized
/// output of `capacity` bytes as described in the module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn replace_literal(
    ptr: *const u8,
    len: usize,
    q: *const u8,
    qlen: usize,
    r: *const u8,
    rlen: usize,
    out: *mut u8,
    capacity: usize,
) -> usize {
    let count_only = out.is_null();
    let size = if count_only { 0 } else { capacity };
    let operation = |inputs: [&[u8]; 3], dst: &mut [u8]| replace(inputs, dst, count_only);
    // SAFETY: the caller supplies all three inputs and, for writes, the
    // initialized output. The common adapter checks all three for overlap.
    unsafe { with_buffers([(ptr, len), (q, qlen), (r, rlen)], out, size, operation) }
        .unwrap_or(usize::MAX)
}

fn replace(inputs: [&[u8]; 3], dst: &mut [u8], count_only: bool) -> usize {
    let [Ok(source), Ok(query), Ok(replacement)] = inputs.map(str::from_utf8) else {
        return usize::MAX;
    };
    if count_only {
        return match query.as_bytes() {
            [] => 0,
            [byte] => source.bytes().filter(|b| b == byte).count(),
            _ => source.matches(query).count(),
        };
    }
    let len = source.len();
    let capacity = dst.len();
    if query.is_empty() {
        if len != capacity {
            return usize::MAX;
        }
        dst.copy_from_slice(source.as_bytes());
        return len;
    }
    match fill(source, query, replacement.as_bytes(), dst) {
        Ok(true) => capacity,
        _ => usize::MAX,
    }
}

/// Compute a reversible, equal-width history page delta.
///
/// # Safety
/// Supply two readable inputs and an initialized output of `len` bytes
/// as described in the module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xor_page(
    left: *const u8,
    right: *const u8,
    len: usize,
    out: *mut u8,
) -> usize {
    // SAFETY: the caller supplies initialized storage for both inputs and
    // the destination. The adapter rejects overlapping output.
    unsafe { with_buffers([(left, len), (right, len)], out, len, delta) }.unwrap_or(usize::MAX)
}

fn delta([a, b]: [&[u8]; 2], dst: &mut [u8]) -> usize {
    // xor_page uses the same checked length for both sources and the output.
    let len = dst.len();
    for i in 0..len {
        dst[i] = a[i] ^ b[i];
    }
    len
}

#[cfg(test)]
mod tests;
