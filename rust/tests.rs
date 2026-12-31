// SPDX-License-Identifier: GPL-2.0-only
//! Differential checks of the exported engine ABI with empty, invalid and Unicode inputs.
use super::*;
use std::ptr::{null, null_mut};

#[test]
fn address_checks_do_not_borrow_memory() {
    let last = ptr::without_provenance(usize::MAX);
    assert_eq!(byte_range(last, 0), Some(usize::MAX..usize::MAX));
    assert_eq!(byte_range(last, 1), None);
    assert_eq!(
        byte_range(ptr::without_provenance(1), isize::MAX as usize + 1),
        None
    );
    assert_eq!(byte_range(null(), 0), Some(0..0));
    assert_eq!(byte_range(null(), 1), None);
}

#[test]
fn empty_and_invalid_buffers() {
    // SAFETY: null inputs exercise explicit rejection before dereferencing.
    unsafe {
        assert_eq!(validate(null(), 0, 0), 0);
        assert_eq!(words(null(), 0), 0);
        assert_eq!(normalize(null(), 0, null_mut()), 0);
        assert_eq!(xor_page(null(), null(), 0, null_mut()), 0);
        assert_eq!(words(null(), 1), usize::MAX);
        assert_eq!(normalize(b"x".as_ptr(), 1, null_mut()), usize::MAX);
        assert_eq!(xor_page(null(), null(), 1, null_mut()), usize::MAX);
        assert_eq!(
            replace_literal(null(), 1, null(), 0, null(), 0, null_mut(), 0),
            usize::MAX
        );
    }
}

#[test]
fn overlapping_output_is_rejected_before_writing() {
    let mut data = *b"abcde";
    let p = data.as_mut_ptr();
    // SAFETY: all ranges lie inside this initialized array. The ABI rejects
    // overlapping ranges before it forms a mutable borrow.
    unsafe {
        assert_eq!(normalize(p, 4, p.add(1)), usize::MAX);
        assert_eq!(normalize(p.add(1), 4, p), usize::MAX);
        assert_eq!(xor_page(b"abc".as_ptr(), p, 3, p), usize::MAX);
        assert_eq!(
            replace_literal(b"abc".as_ptr(), 3, p, 1, p.add(2), 1, p.add(1), 3),
            usize::MAX
        );
        assert_eq!(data, *b"abcde");
        let p = data.as_mut_ptr();
        assert_eq!(normalize(p, 2, p.add(2)), 2);
    }
    assert_eq!(data, *b"ababe");
}

#[test]
fn line_limits() {
    for (s, width, expected) in [
        ("🌿🌿", 1, 2),
        ("a\rb\nc\u{2028}d\u{2029}🌿", 1, 0),
        ("\0", 0, 1),
    ] {
        // SAFETY: the string owns the entire input.
        assert_eq!(unsafe { validate(s.as_ptr(), s.len(), width) }, expected);
    }
    // SAFETY: the byte is readable even though it is not valid UTF-8.
    unsafe {
        assert_eq!(validate(b"\xff".as_ptr(), 1, 1), 3);
        assert_eq!(words(b"\xff".as_ptr(), 1), usize::MAX);
    }
}

#[test]
fn python_spaces() {
    for b in 0u8..=127 {
        let space = matches!(b, b'\t'..=b'\r' | 28..=32);
        for prefix in ["a", "🌿"] {
            let input = format!("{prefix}{}z", char::from(b));
            assert_eq!(word_count(&input), 1 + usize::from(space));
        }
    }
    assert_eq!(word_count("  word \t \n b "), 2);
    assert_eq!(word_count("\u{00a0}中\u{2003}é "), 2);
}

#[test]
fn normalized_bytes_and_delta() {
    let a = b"\r\n\rX\n";
    let mut b = [0; 5];
    let mut c = [0; 5];
    // SAFETY: each buffer is a separate five-byte array.
    unsafe {
        assert_eq!(normalize(a.as_ptr(), 5, b.as_mut_ptr()), 4);
        assert_eq!(&b[..4], b"\n\nX\n");
        assert_eq!(xor_page(a.as_ptr(), b.as_ptr(), 5, c.as_mut_ptr()), 5);
        assert_eq!(c, [7, 0, 85, 82, 10]);
    }
}

#[test]
fn replacement_sizes() {
    for (s, q, r, count, result) in [
        ("abc", "", "a", 0, "abc"),
        ("☀aba", "a", "x", 2, "☀xbx"),
        ("aaa", "aa", "🌿", 1, "🌿a"),
        ("🌿🌿", "🌿", "", 2, ""),
        ("aba", "b", "xx", 1, "axxa"),
        ("xy", "q", "", 0, "xy"),
    ] {
        // SAFETY: inputs live for the call and callers below provide either
        // a null pointer for counting or an initialized slice of the given size.
        let apply = |out: Option<&mut [u8]>| {
            let (ptr, n) = out.map_or((null_mut(), 0), |b| (b.as_mut_ptr(), b.len()));
            // SAFETY: all inputs and the optional output are disjoint.
            unsafe {
                replace_literal(
                    s.as_ptr(),
                    s.len(),
                    q.as_ptr(),
                    q.len(),
                    r.as_ptr(),
                    r.len(),
                    ptr,
                    n,
                )
            }
        };
        assert_eq!(apply(None), count);
        for n in 0..=result.len() + 1 {
            let mut buf = vec![b'!'; n + 2];
            let written = apply(Some(&mut buf[1..=n]));
            if n == result.len() {
                assert_eq!(written, n);
                assert_eq!(&buf[1..=n], result.as_bytes());
            } else {
                assert_eq!(written, usize::MAX);
            }
            assert_eq!((buf[0], buf[n + 1]), (b'!', b'!'));
        }
    }
}

#[test]
fn ascii_word_boundaries() {
    // All byte values in all eight lanes, with both a preceding word and a gap.
    for offset in 0..8 {
        for b in 0..=127 {
            let input = format!(
                "{}xx{}y \t{}abcd",
                " ".repeat(offset),
                char::from(b),
                char::from(b)
            );
            let expected = input
                .split(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
                .filter(|s| !s.is_empty())
                .count();
            assert_eq!(word_count(&input), expected);
        }
    }
    for n in 0..40 {
        assert_eq!(word_count(&"x".repeat(n)), usize::from(n != 0));
        assert_eq!(word_count(&" ".repeat(n)), 0);
        assert_eq!(word_count(&"a ".repeat(n)), n);
    }
}

#[test]
fn native_buffers_check_every_input_before_writing() {
    let mut data = *b"abcde";
    let p = data.as_mut_ptr();
    let src = b"abc".as_ptr();
    let q = b"a".as_ptr();
    let r = b"b".as_ptr();
    let invalid = b"\xffxx".as_ptr();
    // SAFETY: all nonempty ranges are valid. Overlap is rejected before
    // mutable borrowing. A null destination selects the count-only path.
    unsafe {
        for (text, query, value) in [
            (p.cast_const(), q, r),
            (src, p.cast_const(), r),
            (src, q, p.cast_const()),
            (invalid, q, r),
            (src, invalid, r),
            (src, q, invalid),
        ] {
            assert_eq!(
                replace_literal(text, 3, query, 1, value, 1, p, 3),
                usize::MAX
            );
        }
        assert_eq!(
            replace_literal(src, 3, q, 1, r, 1, null_mut(), usize::MAX),
            1
        );
        assert_eq!(replace_literal(null(), 0, q, 1, null(), 0, p, 0), 0);
        assert_eq!(xor_page(p, src, 3, p.add(1)), usize::MAX);
    }
    assert_eq!(data, *b"abcde");
}

#[test]
fn shared_inputs_and_empty_ranges_can_overlap() {
    let input = b"abc";
    let src = input.as_ptr();
    let mut dst = [0; 6];
    let out = dst.as_mut_ptr();
    // SAFETY: the inputs share read-only storage. Zero-length ranges
    // inside the output are ignored and the full output is exclusive.
    unsafe {
        assert_eq!(replace_literal(src, 3, src, 1, src.add(1), 1, out, 3), 3);
        let tail = out.add(3);
        assert_eq!(replace_literal(src, 3, tail.add(1), 0, tail, 0, tail, 3), 3);
    }
    assert_eq!(dst, *b"bbcabc");
}
