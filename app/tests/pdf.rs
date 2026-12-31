// SPDX-License-Identifier: GPL-2.0-only
//! Exercise the private renderer protocol independently of the iced process.
use std::io::Write;
use std::process::{Command, Stdio};

fn export(input: &[u8]) -> std::process::Output {
    export_to(input, Stdio::piped())
}

fn export_to(input: &[u8], output: Stdio) -> std::process::Output {
    let mut job = Command::new(env!("CARGO_BIN_EXE_metapad-pdf"))
        .stdin(Stdio::piped())
        .stdout(output)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    job.stdin.take().unwrap().write_all(input).unwrap();
    job.wait_with_output().unwrap()
}

#[test]
fn rejects_corruption_after_a_valid_line() {
    for input in [b"ok\nbad\0text".as_slice(), b"ok\n\xff", b"ok\nraw\rtext"] {
        assert_eq!(export(input).status.code(), Some(1));
    }
}

#[test]
fn unterminated_last_line() {
    let out = export("Helsinki — Καλημέρα".as_bytes());
    assert!(out.status.success());
    assert!(out.stdout.starts_with(b"%PDF-") && out.stdout.ends_with(b"%%EOF\n"));
}

#[test]
fn pdf_line_limit_counts_scalars_not_bytes() {
    let full = "é".repeat(engine::MAX_LINE);
    assert!(export(full.as_bytes()).status.success());
    for excessive in ["a".repeat(engine::MAX_LINE + 1), format!("{full}x\n")] {
        let out = export(excessive.as_bytes());
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("Invalid PDF input line"));
    }
}

#[test]
fn failed_pdf_writes_report_the_original_os_error() {
    // Check both a small buffered flush and a write from Cairo's callback.
    let pages = "Helsinki — Καλημέρα 🌲 Café, Москва, åäö, 51 €, العربية\n".repeat(90);
    let expected = std::io::Error::from_raw_os_error(libc::ENOSPC).to_string();
    for input in ["", &pages] {
        let full = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap();
        let out = export_to(input.as_bytes(), full.into());
        assert_eq!(out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&out.stderr).contains(&expected));
    }
}

#[test]
fn rejects_invalid_first_line_before_starting_a_pdf() {
    for input in [b"bad\0text".as_slice(), b"\xff", b"raw\rtext"] {
        let out = export(input);
        assert!(out.stdout.is_empty());
        assert_eq!(out.status.code(), Some(1));
    }
}
