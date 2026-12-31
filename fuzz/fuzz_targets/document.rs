// SPDX-License-Identifier: GPL-2.0-only
//! Compare native UTF-8 operations with safe reference results for each input.
//! The iced model and viewport are covered separately by application tests.
#![no_main]
use libfuzzer_sys::fuzz_target;
use metapad::{normalize, replace_literal, validate, words, xor_page};
use std::ptr::null_mut;

fuzz_target!(|data: &[u8]| {
    if data.len() > 4096 {
        return;
    }
    let limit = data.first().copied().unwrap_or(0) as usize;
    let mut buf = vec![0; data.len()];
    let text = std::str::from_utf8(data);
    assert_eq!(simdutf8::basic::from_utf8(data).ok(), text.ok());
    let status = text.map_or(3, |s| {
        for line in s.split(['\r', '\n', '\u{2028}', '\u{2029}']) {
            if line.chars().take(limit + 1).any(|c| c == '\0') {
                // NUL has priority only if it occurs before the first excess scalar.
                return 1;
            }
            if line.chars().count() > limit {
                return 2;
            }
        }
        0
    });
    let count = text.map_or(usize::MAX, |s| {
        s.split(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
            .filter(|w| !w.is_empty())
            .count()
    });
    let mut expected = Vec::new();
    for &b in data {
        if b == b'\n' && expected.last() == Some(&b'\r') {
            expected.pop();
        }
        expected.push(b);
    }
    for b in &mut expected {
        if *b == b'\r' {
            *b = b'\n';
        }
    }
    // SAFETY: every pointer below spans data.len() bytes, with separate outputs.
    unsafe {
        assert_eq!(validate(data.as_ptr(), data.len(), limit), status);
        assert_eq!(words(data.as_ptr(), data.len()), count);
        let n = normalize(data.as_ptr(), data.len(), buf.as_mut_ptr());
        assert_eq!(&buf[..n], expected);
        let mut delta = vec![0; data.len()];
        assert_eq!(
            xor_page(data.as_ptr(), buf.as_ptr(), data.len(), delta.as_mut_ptr()),
            data.len()
        );
        assert!(
            delta
                .iter()
                .zip(data)
                .zip(&buf)
                .all(|((&d, &x), &y)| d == x ^ y)
        );
    }

    // Reuse a prefix as the query to force hits on short inputs. Limit expansion.
    let s = String::from_utf8_lossy(data);
    let q = &s[..s.char_indices().nth(limit % 8).map_or(s.len(), |(i, _)| i)];
    let value = match limit % 4 {
        0 => "",
        1 => "x",
        2 => "☀",
        _ => "longer",
    };
    let (hits, result) = if q.is_empty() {
        (0, s.to_string())
    } else {
        (s.matches(q).count(), s.replace(q, value))
    };
    let mut out = vec![0; result.len()];
    // SAFETY: inputs remain alive. The disjoint output is sized by the oracle.
    unsafe {
        assert_eq!(
            replace_literal(
                s.as_ptr(),
                s.len(),
                q.as_ptr(),
                q.len(),
                value.as_ptr(),
                value.len(),
                null_mut(),
                0
            ),
            hits
        );
        assert_eq!(
            replace_literal(
                s.as_ptr(),
                s.len(),
                q.as_ptr(),
                q.len(),
                value.as_ptr(),
                value.len(),
                out.as_mut_ptr(),
                out.len()
            ),
            result.len()
        );
    }
    assert_eq!(out, result.as_bytes());
});
