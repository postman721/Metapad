// SPDX-License-Identifier: GPL-2.0-only
//! End-to-end model and application message tests. Use temporary files so
//! error and cancellation paths can assert the original bytes survived.
use super::*;
use std::fs;

fn doc(s: &str) -> Document {
    Document::new(s, Format::default(), 100)
}
fn app() -> App {
    App::new(Prefs::default(), settings::themes())
}

#[test]
fn invalid_edit_bounds_leave_history_untouched() {
    let mut d = doc("a🌲");
    for range in [2..usize::MAX, std::ops::Range { start: 2, end: 1 }] {
        assert!(d.edit(range, "x", false).is_err());
        assert_eq!(d.now.text, "a🌲");
        assert!(!d.can_undo());
    }
}

#[test]
fn missing_overwrite_target_allows_cancel_without_publication() {
    for panel in [Panel::Overwrite, Panel::PdfOverwrite] {
        let mut a = app();
        a.panel = panel;
        drop(a.view());
        let _ = a.update(Msg::Panel(Panel::None));
        assert_eq!(a.panel, Panel::None);
        assert!(a.target.is_none());
    }
}

#[test]
fn replace_selection_then_type_is_one_undo_group() {
    let original = "Ääkköset, café, naïve, Αθήνα, Київ 🧑‍🚀\n";
    let mut d = doc(original);
    d.select(0..d.now.text.len_chars());
    for c in "updated with iced".chars() {
        d.insert(&c.to_string(), true).unwrap();
    }
    d.mark_saved();
    d.step(false);
    assert_eq!(d.now.text, original);
    assert!(d.modified());
    assert!(!d.can_undo());
    d.step(true);
    assert_eq!(d.now.text, "updated with iced");
    assert!(!d.modified());
}
#[test]
fn cursor_and_delete_respect_grapheme_boundaries() {
    let mut d = doc("e\u{301}👩‍🚀\n漢字");
    d.move_to(d.now.adjacent(true, false), false);
    assert_eq!(d.now.pos, 2);
    d.delete(true, false).unwrap();
    assert_eq!(d.now.text, "e\u{301}\n漢字");
    d.delete(false, false).unwrap();
    assert_eq!(d.now.text, "\n漢字");
    d.move_to(1, false);
    d.delete(false, false).unwrap();
    assert_eq!(d.now.text, "漢字");
}
#[test]
fn undo_limit_branch_and_save_point() {
    let mut d = doc("");
    d.insert("0", true).unwrap();
    d.mark_saved();
    d.insert("ab", true).unwrap();
    d.step(false);
    assert!(!d.modified());
    d.insert("c", true).unwrap();
    assert!(!d.can_redo());
    d.trim(1);
    d.step(false);
    assert!(!d.can_undo());
    d.trim(0);
    assert!(!d.can_redo());
    assert_eq!(d.now.text, "0");
}
#[test]
fn unicode_find_case_wrap_and_literal_replacements() {
    let mut d = doc("Ä🍃. Ä🍃. a.");
    assert_eq!(
        d.search("ä🍃.", "", false, Search::Count).unwrap(),
        "2 matches"
    );
    d.search("ä🍃.", "", false, Search::Previous).unwrap();
    assert_eq!(d.now.range(), 4..7);
    d.search("ä🍃.", "", false, Search::Next).unwrap();
    assert_eq!(d.now.range(), 0..3);
    d.search(".", "$0", true, Search::All).unwrap();
    assert_eq!(d.now.text, "Ä🍃$0 Ä🍃$0 a$0");
    d.step(false);
    assert_eq!(d.now.text, "Ä🍃. Ä🍃. a.");
    assert!(!d.modified());
}
#[test]
fn joins_and_failed_replacements_are_atomic() {
    let mut d = doc(&format!("{}\nb", "a".repeat(16384)));
    d.move_to(16384, false);
    assert!(d.delete(true, false).is_err());
    assert!(d.search("\n", "", true, Search::All).is_err());
    assert!(d.insert("\0", false).is_err());
    assert!(!d.can_undo() && !d.modified());
}
#[test]
fn stats_span_rope_chunks() {
    let source = format!("{}\n🌿 one\u{1c}two", "a".repeat(12345));
    let mut d = doc(&source);
    assert!(d.stats().contains("4 words"));
    d.select(1..12345);
    assert!(d.stats().contains("1 words"));
}
#[test]
fn large_unicode_replay() {
    let mut d = doc(&"🍃é漢字\n".repeat(300_000));
    let original = d.now.text.clone();
    d.move_to(700_000, false);
    d.insert("appended", true).unwrap();
    for _ in 0..1000 {
        d.step(false);
        d.step(true);
    }
    d.step(false);
    assert_eq!(d.now.text, original);
}
#[test]
fn utf8_bom_endings_round_trip_and_mixed_detection() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mökki.md");
    for sep in ["\r", "\n", "\r\n"] {
        let bytes = format!("\u{feff}Hyvää{sep}🌿{sep}");
        fs::write(&path, &bytes).unwrap();
        let data = files::load(&path).unwrap();
        assert_eq!(data.text, "Hyvää\n🌿\n");
        assert!(!data.mixed);
        let d = Document::from_rope(data.text, data.format, 5);
        files::save(&d, &data.target).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
    }
    fs::write(&path, "a\nb\rc\r\n").unwrap();
    assert!(files::load(&path).unwrap().mixed);
}
#[test]
fn stale_and_linked_targets_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a");
    let target = files::destination(&path).unwrap();
    fs::write(&path, "other").unwrap();
    assert!(files::save(&doc("x"), &target).is_err());
    let opened = files::load(&path).unwrap();
    fs::write(&path, "changed").unwrap();
    assert!(files::save(&doc("x"), &opened.target).is_err());
    fs::hard_link(&path, dir.path().join("b")).unwrap();
    assert!(files::save(&doc("x"), &files::destination(&path).unwrap()).is_err());
    std::os::unix::fs::symlink(&path, dir.path().join("c")).unwrap();
    assert!(files::destination(&dir.path().join("c")).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "changed");
}
#[test]
fn failed_save_aborts_pending_new() {
    let mut a = app();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes");
    a.target = Some(files::destination(&path).unwrap());
    a.doc.insert("my text", true).unwrap();
    fs::write(&path, "other").unwrap();
    let _ = a.update(Msg::Request(Intent::New));
    assert_eq!(a.panel, Panel::Confirm);
    let _ = a.update(Msg::Save);
    assert!(a.pending.is_none());
    assert_eq!(a.doc.now.text, "my text");
    assert!(a.doc.modified());
    assert_eq!(fs::read_to_string(path).unwrap(), "other");
}
#[test]
fn invalid_open_keeps_current_document() {
    let mut a = app();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad");
    a.doc = doc("retained");
    for bytes in [vec![0xff], vec![0], vec![b'a'; 16385]] {
        fs::write(&path, bytes).unwrap();
        let _ = a.update(Msg::Request(Intent::Open(path.clone())));
        assert_eq!(a.doc.now.text, "retained");
        assert!(!a.note.is_empty());
    }
}
#[test]
fn cancel_save_as_aborts_quit() {
    let mut a = app();
    a.doc.insert("unsaved", true).unwrap();
    let _ = a.update(Msg::Request(Intent::Quit));
    let _ = a.update(Msg::Save);
    assert_eq!(a.panel, Panel::SaveAs);
    let _ = a.update(Msg::Panel(Panel::None));
    assert!(a.pending.is_none() && a.doc.modified());
    assert_eq!(a.doc.now.text, "unsaved");
}

#[test]
fn split_utf8_crlf_and_invalid_tail() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("multi");
    // Make block boundaries land on CR and every byte of a 4-byte scalar.
    for back in 1..=4 {
        let prefix = "a\r\n".repeat(21000) + "\u{00e9}".repeat((65536 - 63000 - back) / 2).as_str();
        let pad = ".".repeat(65536 - back - prefix.len());
        let source = format!("{prefix}{pad}🌿\r\nend");
        fs::write(&path, &source).unwrap();
        let data = files::load(&path).unwrap();
        assert_eq!(data.text, source.replace("\r\n", "\n"));
        assert!(!data.mixed);
        assert_eq!(data.format.ending, Ending::CrLf);
        let mut bad = source.as_bytes()[..65536 - back].to_vec();
        bad.extend_from_slice(&[0xf0, 0x9f, 0x8c, 0x00]);
        fs::write(&path, &bad).unwrap();
        assert!(files::load(&path).is_err());
        bad.pop();
        fs::write(&path, bad).unwrap();
        assert!(files::load(&path).is_err());
    }
    let source = "a\r\n".repeat(21845) + "\r\nZ\r\n";
    fs::write(&path, &source).unwrap();
    let data = files::load(&path).unwrap();
    assert_eq!(data.text, source.replace("\r\n", "\n"));
    assert_eq!(data.format.ending, Ending::CrLf);
    assert!(!data.mixed);
}

#[test]
fn long_scalar_line_across_multiple_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lines");
    let mut source = "Ä\r".repeat(20000) + &"🌿".repeat(16384);
    fs::write(&path, &source).unwrap();
    let f = files::load(&path).unwrap();
    assert_eq!(f.format.ending, Ending::Cr);
    assert_eq!(f.text.len_chars(), 56384);
    source.push('x');
    fs::write(&path, source).unwrap();
    assert!(files::load(&path).is_err());
}

#[test]
fn batch_search_agrees_with_flat_literal_reference() {
    let source = "é aaaa 🏡Δδ\n".repeat(16500);
    for (query, value, case) in [
        ("aaa", "$1", true),
        ("δ", "ZZ\n", false),
        ("δ\né", "é", true),
        ("δ\né", "🤗\n", true),
        ("a", "", true),
        ("🏡", "🏡", true),
        ("absent", "abc", true),
    ] {
        let mut d = doc(&source);
        let re = regex::RegexBuilder::new(&regex::escape(query))
            .case_insensitive(!case)
            .build()
            .unwrap();
        let expected = re.replace_all(&source, regex::NoExpand(value));
        let count = re.find_iter(&source).count();
        assert_eq!(
            d.search(query, "", case, Search::Count).unwrap(),
            format!("{count} matches")
        );
        let result = d.search(query, value, case, Search::All);
        if expected
            .split('\n')
            .any(|line| line.chars().count() > 16384)
        {
            assert!(result.is_err());
            assert_eq!(d.now.text, source);
            assert!(!d.can_undo());
            continue;
        }
        result.unwrap();
        assert_eq!(d.now.text, expected.as_ref());
        assert_eq!(d.can_undo(), expected != source);
        d.step(false);
        assert_eq!(d.now.text, source);
    }
}
#[test]
fn search_crosses_batch_boundary_and_wraps() {
    let row = "🌲".repeat(12000);
    let source = format!("{row}A🌲B\n{row}a🌲b\n{row}");
    let mut d = doc(&source);
    d.search("A🌲B", "", false, Search::Previous).unwrap();
    assert_eq!(d.now.selected(), "a🌲b");
    d.search("A🌲B", "", false, Search::Next).unwrap();
    assert_eq!(d.now.selected(), "A🌲B");
    d.search("A🌲B", "", true, Search::One).unwrap();
    assert_eq!(d.now.line(0), row);
    let before = d.now.text.clone();
    assert!(
        d.search("a🌲b", &"x".repeat(5500), false, Search::All)
            .is_err()
    );
    assert_eq!(d.now.text, before);
}
#[test]
fn coalesced_edits_leave_old_snapshots_intact() {
    let mut d = doc("abc");
    d.insert("ä", true).unwrap();
    let snapshot = d.now.text.clone();
    d.insert("ü", true).unwrap();
    assert_eq!(snapshot, "äabc");
    assert_eq!(d.now.text, "äüabc");
    d.step(false);
    assert_eq!(d.now.text, "abc");
    d.trim(0);
    d.insert("a", true).unwrap();
    d.insert("b", true).unwrap();
    assert_eq!(d.now.text, "ababc");
    assert!(!d.can_undo());
}

#[test]
fn edit_menu_does_not_cancel_save_prompt() {
    let mut a = app();
    a.doc.insert("draft", false).unwrap();
    let _ = a.update(Msg::Request(Intent::Quit));
    let _ = a.update(Msg::Panel(Panel::Edit));
    assert_eq!(a.panel, Panel::Confirm);
    let _ = a.update(Msg::Panel(Panel::None));
    assert!(a.pending.is_none());
    assert!(a.doc.modified());
}

#[test]
fn file_browser_pages_and_directory_change() {
    let mut a = app();
    let dir = tempfile::tempdir().unwrap();
    for n in 0..65 {
        fs::write(dir.path().join(format!("{n:03}")), "").unwrap();
    }
    a.panel = Panel::Open;
    a.browse(dir.path());
    assert_eq!(a.browser.visible().len(), 32);
    let _ = a.update(Msg::Page(usize::MAX));
    assert_eq!(a.browser.pages(), 3);
    assert_eq!(a.browser.visible().len(), 1);
    let empty = tempfile::tempdir().unwrap();
    let _ = a.update(Msg::Browse(empty.path().into()));
    assert_eq!(a.browser.page, 0);
    assert!(a.browser.visible().is_empty());
}

#[test]
fn clipboard_normalizes_in_place_and_preserves_history() {
    let mut a = app();
    let raw = "Å\r\n東京\r\n\r🌿\n\r\r\n".repeat(4096);
    let allocation = raw.as_ptr();
    let expected = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut bytes = raw.into_bytes();
    let clean = files::compact_paste(&mut bytes).unwrap();
    assert_eq!(clean.as_ptr(), allocation);
    assert_eq!(clean, expected);
    let token = a.doc.reveal;
    let _ = a.update(Msg::Pasted(Some("Å\r\n\r🌿".into()), token));
    assert_eq!(a.doc.now.text, "Å\n\n🌿");
    a.doc.step(false);
    assert_eq!(a.doc.now.text, "");
    a.doc.step(true);
    assert_eq!(a.doc.now.text, "Å\n\n🌿");
}

#[test]
fn multiline_overlap_and_variable_width_case_folding() {
    // The Kelvin sign folds to K, but occupies three bytes. Force a
    // straddling match and a run of overlapping candidates at the cut.
    for (unit, query, case) in [
        ("K\nk\n", "k\nk\nk", false),
        ("α\n", "α\nα", true),
        ("\n\n\n", "\n\n", true),
        ("ab\n", "b\na", false),
    ] {
        let s = format!("{}{}", ".".repeat(8191), unit.repeat(36000));
        let re = regex::RegexBuilder::new(&regex::escape(query))
            .case_insensitive(!case)
            .build()
            .unwrap();
        let mut d = doc(&s);
        let last = re.find_iter(&s).last().unwrap();
        d.search(query, "", case, Search::Previous).unwrap();
        assert_eq!(d.now.range().start, s[..last.start()].chars().count());
        assert_eq!(d.now.selected(), last.as_str());
        assert_eq!(
            d.search(query, "", case, Search::Count).unwrap(),
            format!("{} matches", re.find_iter(&s).count())
        );
        d.search(query, "Z\n", case, Search::All).unwrap();
        assert_eq!(d.now.text, re.replace_all(&s, "Z\n").as_ref());
        d.step(false);
        assert_eq!(d.now.text, s);
    }
}

#[test]
fn multiline_replacement_checks_joins_between_batches() {
    let s = format!(
        "{}\n{}\n{}",
        "x".repeat(15000),
        "y".repeat(2400),
        "abc\n".repeat(12000)
    );
    let mut d = doc(&s);
    assert!(d.search("x\ny", "xx", true, Search::All).is_err());
    assert_eq!(d.now.text, s);
    assert!(!d.can_undo());
}

#[test]
fn print_lookup_must_belong_to_current_dialog() {
    let mut a = app();
    let _ = a.show(Panel::Print);
    let id = a.printer_request;
    let _ = a.show(Panel::None);
    let _ = a.show(Panel::Print);
    let _ = a.update(Msg::Printers(id, Box::new(Err("stale".into()))));
    assert!(a.printers.is_none());
    let _ = a.update(Msg::Printers(
        a.printer_request,
        Box::new(Err("no CUPS".into())),
    ));
    let _ = a.update(Msg::Print);
    assert!(!a.printing);
    let _ = a.update(Msg::Pdf);
    assert_eq!(a.panel, Panel::Pdf);
    assert_eq!(a.input, "Untitled.pdf");
}

#[test]
fn pdf_is_a_copy_even_for_unsaved_text_and_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("notes.txt");
    let pdf = dir.path().join("notes.pdf");
    fs::write(&source, "original").unwrap();
    fs::write(&pdf, "existing").unwrap();
    let mut a = app();
    let _ = a.load_intent(Intent::Open(source.clone()));
    a.doc.insert("unsaved ", false).unwrap();
    let _ = a.show(Panel::Pdf);
    assert_eq!(a.input, "notes.pdf");
    a.input = "notes".into();
    let _ = a.submit();
    assert_eq!(a.panel, Panel::PdfOverwrite);
    assert_eq!(a.overwrite.as_ref().unwrap().path, pdf);
    let _ = a.update(Msg::Overwrite);
    assert_eq!(fs::read(&pdf).unwrap(), b"existing");
    let _ = a.show(Panel::None);
    assert!(a.overwrite.is_none());
    let _ = a.show(Panel::Pdf);
    let _ = a.submit();
    let _ = a.update(Msg::ReplacePdf);
    assert!(a.printing);
    let _ = a.update(Msg::Printed(Ok("done".into())));
    assert_eq!(a.target.unwrap().path, source);
    assert!(a.doc.modified() && a.doc.can_undo());
    assert_eq!(fs::read(source).unwrap(), b"original");
}

#[test]
fn pdf_does_not_replace_open_document_or_follow_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("notes.PDF");
    fs::write(&source, "text").unwrap();
    let mut a = app();
    let _ = a.load_intent(Intent::Open(source.clone()));
    let _ = a.show(Panel::Pdf);
    a.input = "notes.PDF".into();
    let _ = a.submit();
    assert!(a.note.contains("open document"));
    std::os::unix::fs::symlink(&source, dir.path().join("other.pdf")).unwrap();
    a.input = "other".into();
    let _ = a.submit();
    assert!(a.note.contains("link"));
    assert!(!a.printing && a.overwrite.is_none());
    assert_eq!(fs::read(source).unwrap(), b"text");
}

#[test]
fn failed_export_or_changed_target_never_publishes_partial_file() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.pdf");
    fs::write(&path, "old").unwrap();
    let target = files::destination(&path).unwrap();
    assert!(
        files::atomic_write(&target, |f| {
            f.write_all(b"partial").unwrap();
            Err("write error".into())
        })
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), b"old");
    assert!(
        files::atomic_write(&target, |_| {
            fs::write(&path, "external changes").unwrap();
            Ok(())
        })
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), b"external changes");
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

#[test]
fn pdf_paginates_wraps_and_includes_text_after_preview() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Ää.pdf");
    let target = files::destination(&path).unwrap();
    let mut d = doc(&format!(
        "Καλημέρα — Helsinki\n{}\n{}\nENDMARK\n",
        "Ångström\t123\n".repeat(145),
        "a".repeat(16000)
    ));
    d.insert("UNSAVED ", false).unwrap();
    let snapshot = d.now.text.clone();
    d.insert("LATER ", false).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime
        .block_on(printing::send(snapshot, Destination::Pdf(target)))
        .unwrap();
    let bytes = fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"%PDF-") && bytes.ends_with(b"%%EOF\n"));
    // Optional independent validation when Poppler is installed.
    if let Ok(result) = std::process::Command::new("pdftotext")
        .arg(&path)
        .arg("-")
        .output()
    {
        assert!(result.status.success());
        let s = String::from_utf8(result.stdout).unwrap();
        assert!(s.matches('\x0c').count() > 3);
        assert!(
            s.contains("UNSAVED")
                && s.contains("Καλημέρα")
                && s.contains("ENDMARK")
                && !s.contains("LATER")
        );
        assert_eq!(s.matches("Ångström").count(), 145);
        assert_eq!(s.matches('a').count(), 16000);
    }
}

#[test]
fn empty_export_and_failing_output() {
    let mut out = tempfile::tempfile().unwrap();
    pdf::render(&mut out, &ropey::Rope::new()).unwrap();
    assert!(out.metadata().unwrap().len() > 0);
    let mut readonly = fs::File::open("/dev/null").unwrap();
    assert!(pdf::render(&mut readonly, &ropey::Rope::from_str("x")).is_err());
}

#[test]
fn repeated_pdf_exports_finish_each_surface() {
    let source = ropey::Rope::from_str("Example · Åäö\n\nHelsinki — Καλημέρα\n");
    for _ in 0..40 {
        let mut file = tempfile::tempfile().unwrap();
        pdf::render(&mut file, &source).unwrap();
        assert!(file.metadata().unwrap().len() > 1024);
    }
}

#[test]
fn paste_preserves_scalars_across_all_short_mixed_endings() {
    let parts = ["\r", "\n", "ä", "🌲", "z"];
    for mut n in 0..5usize.pow(6) {
        let mut s = String::new();
        for _ in 0..6 {
            s.push_str(parts[n % 5]);
            n /= 5;
        }
        let expected = s.replace("\r\n", "\n").replace('\r', "\n");
        assert_eq!(files::compact_paste(&mut s.into_bytes()).unwrap(), expected);
    }
    let mut d = doc("a🌲bäδ");
    d.select(1..3);
    d.insert("ä🌲\nxyz", false).unwrap();
    assert_eq!(d.now.pos, 7);
    assert_eq!(d.now.text, "aä🌲\nxyzäδ");
    d.step(false);
    assert_eq!(d.now.text, "a🌲bäδ");
}

#[test]
fn find_next_preserves_cross_leaf_matches_and_wraps() {
    let mut d = doc(&"ä🌲δ\n".repeat(1500));
    let end = d.now.text.chunks().next().unwrap().chars().count();
    let query = d.now.text.slice(end - 2..end + 3).to_string();
    d.move_to(end - 2, false);
    d.search(&query, "", false, Search::Next).unwrap();
    assert_eq!(d.now.range(), end - 2..end + 3);
    d.search(&query, "", false, Search::Next).unwrap();
    assert_eq!(d.now.range(), end + 6..end + 11);
    d.move_to(d.now.text.len_chars(), false);
    d.search(&query, "", false, Search::Next).unwrap();
    assert_eq!(d.now.selected(), query);
    assert!(d.now.range().start < 4);
}

#[test]
fn large_paste_keeps_unicode_seams_and_single_undo() {
    // Uneven UTF-8 widths force blocks to cut through multibyte scalars.
    let input = "🌲ä🇫🇮東京\nαβé".repeat(90_013);
    let mut d = doc("aδline\nlast🌲");
    let before = d.now.text.clone();
    d.select(1..11);
    d.paste(input.clone()).unwrap();
    let after = format!("a{input}🌲");
    assert_eq!(d.now.text, after.as_str());
    assert_eq!(d.now.pos, 1 + input.chars().count());
    assert_eq!(d.now.pos, d.now.anchor);
    d.step(false);
    assert_eq!(d.now.text, before);
    assert!(!d.can_undo());
    d.step(true);
    assert_eq!(d.now.text, after.as_str());
    let saved = d.now.id;
    assert!(d.paste("x".repeat(1_048_577)).is_err());
    assert_eq!(d.now.id, saved);
    assert_eq!(d.now.text, after.as_str());
}

#[test]
fn literal_count_matches_flat_reference_at_all_leaf_boundaries() {
    let value = "äÄ🌲aab\naba\n東京\n".repeat(310);
    let mut d = doc(&value);
    let mut queries = vec![
        "a".to_owned(),
        "\n".to_owned(),
        "aba\n".to_owned(),
        "東京\nä".to_owned(),
    ];
    let mut end = 0;
    for chunk in d.now.text.chunks() {
        end += chunk.chars().count();
        if end + 90 >= d.now.text.len_chars() {
            break;
        }
        for start in [1, 2, 7, 23] {
            queries.push(d.now.text.slice(end - start..end + 4).to_string());
        }
    }
    for q in queries {
        let expected = value.matches(q.as_str()).count();
        assert_eq!(
            d.search(&q, "", true, Search::Count).unwrap(),
            format!("{expected} matches")
        );
    }
    assert!(d.search("", "", true, Search::Count).is_err());
    assert_eq!(d.now.text, value.as_str());
    assert!(!d.can_undo());
    for (unit, query) in [
        ("a", "aaa"),
        ("\n", "\n\n"),
        ("é🌲", "🌲é🌲"),
        ("a\na\n", "a\na"),
    ] {
        let text = unit.repeat(5200);
        let mut d = doc(&text);
        for n in [1, 2, 3, 7, 23, 64, 100] {
            let q = query.repeat(n);
            let expected = text.matches(q.as_str()).count();
            assert_eq!(
                d.search(&q, "", true, Search::Count).unwrap(),
                format!("{expected} matches")
            );
        }
    }
}

#[test]
fn nearby_find_agrees_with_unicode_literal_and_wrap() {
    // Change the query and the case flag on the same document. Include a
    // window-edge miss followed by a wrap, and unequal UTF-8 fold widths.
    let text = format!(
        "ſK Σς σΣ SK sK [.]\n🌿 İ i ß ẞ ss {}ſK\nSK ΣΣ 🌿",
        "a".repeat(2200)
    );
    let mut d = doc(&text);
    for query in [
        "aſK",
        "ASk",
        "sk",
        "ſK",
        "σσ",
        "ſK\nsk",
        "[.]\n🌿",
        "ß",
        "i",
        "İ",
        "ss",
        "absent",
        "aaa",
    ] {
        for case in [false, true] {
            let re = regex::RegexBuilder::new(&regex::escape(query))
                .case_insensitive(!case)
                .build()
                .unwrap();
            for start in [0, 3, 10, 128, 2100, d.now.text.len_chars()] {
                d.move_to(start, false);
                for _ in 0..4 {
                    let before = d.now.range();
                    let byte = d.now.text.char_to_byte(before.end);
                    let expected = re.find_at(&text, byte).or_else(|| re.find(&text));
                    let status = d.search(query, "", case, Search::Next).unwrap();
                    if let Some(hit) = expected {
                        let at = text[..hit.start()].chars().count();
                        assert_eq!(d.now.range(), at..at + hit.as_str().chars().count());
                        assert_eq!(
                            status,
                            format!("Line {}", text[..hit.start()].matches('\n').count() + 1)
                        );
                    } else {
                        assert_eq!(d.now.range(), before);
                        assert_eq!(status, "No match");
                    }
                }
            }
        }
    }
}

#[test]
fn find_next_across_leaf_and_window_after_edit() {
    let mut d = doc(&"a".repeat(4096));
    let seam = d.now.text.chunks().next().unwrap().len();
    d.edit(seam - 2..seam + 2, "Kſ🌿s", false).unwrap();
    for offset in [5, 129, 130, 131, 256] {
        d.move_to(seam - 2 - offset, false);
        d.search("ks🌿s", "", false, Search::Next).unwrap();
        assert_eq!(d.now.selected(), "Kſ🌿s");
    }
    d.step(false);
    assert_eq!(
        d.search("ks🌿s", "", false, Search::Next).unwrap(),
        "No match"
    );
    d.step(true);
    d.search("ks🌿s", "", false, Search::Next).unwrap();
    assert_eq!(d.now.selected(), "Kſ🌿s");
    assert!(d.search("", "", true, Search::Next).is_err());
}

#[test]
fn compacted_line_width_carries_across_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("width");
    for sep in ["\r", "\r\n", "\n"] {
        let prefix = format!(
            "{}{}",
            ("a".to_owned() + sep).repeat(60000 / (1 + sep.len())),
            "b".repeat(5535)
        );
        let body = format!("{prefix}{}{sep}é{sep}", "c".repeat(16384 - 5535));
        fs::write(&path, &body).unwrap();
        assert_eq!(files::load(&path).unwrap().text, body.replace(sep, "\n"));
        let invalid = format!("{prefix}{}{sep}é{sep}", "c".repeat(16385 - 5535));
        fs::write(&path, &invalid).unwrap();
        assert!(files::load(&path).is_err());
    }
}

#[test]
fn malformed_utf8_in_large_blocks_keeps_current_document() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("malformed.txt");
    let mut a = app();
    a.doc = doc("valid 🌿");
    for invalid in [
        &[0xc0, 0x80][..],
        &[0xed, 0xa0, 0x80],
        &[0xf4, 0x90, 0x80, 0x80],
        &[0xf0, 0x8f, 0x80, 0x80],
        &[0xf5, 0xbf, 0xbf, 0xbf],
    ] {
        for start in [14, 15, 16, 65533, 65534, 65535, 65536] {
            let mut input = b"abc\r\n".repeat(14000);
            input[start..start + invalid.len()].copy_from_slice(invalid);
            fs::write(&path, input).unwrap();
            let _ = a.load_intent(Intent::Open(path.clone()));
            assert!(a.note.contains("not valid UTF-8"));
            assert_eq!(a.doc.now.text, "valid 🌿");
        }
    }
}

#[test]
fn block_line_validation_matches_a_scalar_reference() {
    let max = document::MAX_LINE;
    for carry in [0, 1, 125, max - 1, max] {
        for n in [0, 1, 31, 32, 33, 4096, max - 1, max, max + 1] {
            for c in ["a", "ä", "🌲"] {
                for (prefix, tail) in [
                    ("", ""),
                    ("\n", "\na"),
                    ("a\n", "\n"),
                    ("a\n🌿\n", "x\nend"),
                ] {
                    let s = format!("{prefix}{}{tail}", c.repeat(n));
                    let expected = s.split('\n').enumerate().try_fold(0, |_, (i, line)| {
                        let count = line.chars().count() + if i == 0 { carry } else { 0 };
                        (count <= max).then_some(count)
                    });
                    assert_eq!(
                        document::check_lines(&s, carry).ok(),
                        expected,
                        "{n}, {c}, {carry}"
                    );
                }
            }
        }
    }
}

#[test]
fn matching_undo_branch_preserves_ids_selection_and_saved_state() {
    for s in ["", "δ", "🌿e\u{301}"] {
        let mut d = doc("a\n01234\nb");
        d.select(3..5);
        d.insert(s, false).unwrap();
        let id = d.now.id;
        let expected = d.now.text.clone();
        let expected_pos = d.now.pos;
        d.mark_saved();
        d.move_to(0, false);
        d.step(false);
        assert_eq!(d.now.range(), 3..5);
        d.insert(s, false).unwrap();
        assert_eq!(d.now.text, expected);
        assert_eq!(d.now.pos, expected_pos);
        assert_ne!(d.now.id, id);
        assert!(d.modified() && !d.can_redo());
        d.step(false);
        d.insert("ä", false).unwrap();
        assert_eq!(d.now.text, "a\n0ä34\nb");
        d.step(false);
        d.select(4..6);
        d.insert("ä", false).unwrap();
        assert_eq!(d.now.text, "a\n01ä4\nb");
        assert!(!d.can_redo());
    }
}

#[test]
fn cached_edit_bounds_match_rope_after_branching_and_navigation() {
    let mut d = doc("Ä\n\n1234\n🌲δ\n");
    for i in 0..480 {
        let pos = (i * 37) % (d.now.text.len_chars() + 1);
        d.move_to(pos, false);
        match i % 10 {
            1 | 4 | 7 => d.step(false),
            2 => d.step(true),
            3 => d.delete(false, false).unwrap(),
            5 => d.insert("\n", false).unwrap(),
            6 => d.insert("abc", true).unwrap(),
            _ => d.insert("🌳", false).unwrap(),
        }
        for at in [0, d.now.pos, d.now.text.len_chars(), pos] {
            d.move_to(at, false);
            assert_eq!(d.location(), d.now.location());
            assert_eq!(d.cursor_line(), d.now.location().0);
            let n = d.cursor_line();
            if let Some(bounds) = d.known_bounds(n) {
                assert_eq!(bounds, d.now.text.line_to_char(n)..d.now.line_end(n));
            }
        }
    }
}

#[test]
fn composed_input_and_zoom_label_survive_compact_messages() {
    let mut a = app();
    let altgr = keyboard::Modifiers::CTRL | keyboard::Modifiers::ALT;
    let _ = a.update(Msg::Key(None, altgr, Some("€".into())));
    let _ = a.update(Msg::Key(
        None,
        keyboard::Modifiers::empty(),
        Some("e\u{301}".into()),
    ));
    assert_eq!(a.doc.now.text, "€e\u{301}");
    assert_eq!(a.title(), "• Untitled — Metapad");
    for (delta, label) in [(1, "17 px"), (100, "48 px"), (-100, "10 px"), (0, "16 px")] {
        a.zoom(delta);
        assert_eq!(a.zoom_label, label);
    }
}

#[test]
fn grapheme_steps_agree_with_flat_text_across_rope_chunks() {
    use unicode_segmentation::UnicodeSegmentation;
    let input = format!(
        "{}{}\n{}\n\n{}",
        "éa👩‍🚀e\u{301}🇫🇮🇸🇪क्‍ष".repeat(300),
        "🇫".repeat(501),
        "Z".to_owned() + &"\u{301}".repeat(1200),
        "hello".repeat(500),
    );
    let mut d = doc(&input);
    let mut pos = 0;
    for cluster in input.graphemes(true) {
        let next = pos + cluster.chars().count();
        assert_eq!(d.now.adjacent(true, false), next);
        d.move_to(next, false);
        assert_eq!(d.now.adjacent(false, false), pos);
        pos = next;
    }
    assert_eq!(d.now.adjacent(true, false), pos);
    d.move_to(0, false);
    assert_eq!(d.now.adjacent(false, false), 0);
}

#[test]
fn trimming_keeps_nearest_history_in_both_directions() {
    let mut d = Document::new("", Format::default(), 1000);
    for _ in 0..1000 {
        d.insert("x", false).unwrap();
    }
    for _ in 0..996 {
        d.step(false);
    }
    d.trim(6);
    for expected in [5, 6, 6] {
        d.step(true);
        assert_eq!(d.now.text.len_chars(), expected);
    }
    d.step(false);
    d.trim(2);
    assert!(!d.can_redo());
    for expected in [4, 3, 3] {
        d.step(false);
        assert_eq!(d.now.text.len_chars(), expected);
    }
}

#[test]
fn single_byte_folded_counts_match_unicode_regex() {
    let source =
        (String::from("aA kKK sSſ ẞß Αα🌿\n") + &(' '..='~').collect::<String>()).repeat(600);
    let mut d = doc(&source);
    for c in (' '..='~').chain(['\n', '\t', 'K', 'ſ']) {
        let query = c.to_string();
        let re = regex::RegexBuilder::new(&regex::escape(&query))
            .case_insensitive(true)
            .build()
            .unwrap();
        let expected = re.find_iter(&source).count();
        assert_eq!(
            d.search(&query, "", false, Search::Count).unwrap(),
            format!("{expected} matches"),
            "{query:?}"
        );
    }
    d.insert("aA", true).unwrap();
    assert_eq!(
        d.search("a", "", false, Search::Count).unwrap(),
        "2402 matches"
    );
    d.step(false);
    assert_eq!(
        d.search("A", "", false, Search::Count).unwrap(),
        "2400 matches"
    );
}

#[test]
fn queued_commands_cannot_bypass_save_confirmation() {
    let mut a = app();
    a.doc.insert("draft", false).unwrap();
    let _ = a.update(Msg::Request(Intent::New));
    for stale in [Msg::Undo(false), Msg::SelectAll, Msg::Delete, Msg::Stats] {
        let _ = a.update(stale);
        assert_eq!(a.panel, Panel::Confirm);
        assert_eq!(a.doc.now.text, "draft");
    }
    let _ = a.update(Msg::Save);
    assert_eq!(a.panel, Panel::SaveAs);
    let _ = a.update(Msg::Discard);
    assert_eq!(a.panel, Panel::SaveAs);
    assert_eq!(a.doc.now.text, "draft");
    let _ = a.update(Msg::Panel(Panel::None));
    assert!(a.pending.is_none());
    let _ = a.update(Msg::Request(Intent::New));
    let _ = a.update(Msg::Discard);
    assert_eq!(a.doc.now.text, "");
}

#[test]
fn large_paste_keeps_split_crlf_and_normalized_noop() {
    // At the first cut from the end, LF belongs to the preceding CR.
    let mut raw = "🌿\r\nα\rβ\n".repeat(75_000);
    raw.push('\r');
    raw.push('\n');
    raw.push_str(&"x\n".repeat(262_143));
    raw.push('z');
    let expected = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut d = doc("old");
    d.select(0..3);
    d.paste(raw.clone()).unwrap();
    assert_eq!(d.now.text, expected.as_str());
    let saved = d.now.id;
    d.select(0..d.now.text.len_chars());
    d.paste(raw).unwrap();
    assert_eq!(d.now.id, saved);
    assert_eq!(d.now.pos, expected.chars().count());
    d.step(false);
    assert_eq!(d.now.text, "old");
}

#[test]
fn large_paste_validates_both_joins_and_interior_before_commit() {
    let full = "🌲".repeat(document::MAX_LINE);
    let filler = "x\n".repeat(525_000);
    let mut d = Document::new("xy", Format::default(), 0);
    d.move_to(1, false);
    let before = d.now.id;
    // The oversized internal line straddles the first backwards block cut.
    let seam = format!("{filler}{}\n{}", "a".repeat(16_385), "x\n".repeat(258_000));
    for raw in [
        format!("{full}\n{filler}"),
        format!("{filler}{full}"),
        format!("\0{filler}"),
        seam,
    ] {
        assert!(d.paste(raw).is_err());
        assert_eq!(d.now.text, "xy");
        assert_eq!(d.now.id, before);
        assert_eq!(d.now.range(), 1..1);
    }
    let almost = "🌲".repeat(document::MAX_LINE - 1);
    d.paste(format!("{almost}\r\n{filler}{almost}")).unwrap();
    assert_eq!(d.now.text, format!("x{almost}\n{filler}{almost}y").as_str());
    assert!(!d.can_undo());
}

#[test]
fn grapheme_hint_survives_jumps_edits_and_history() {
    use unicode_segmentation::UnicodeSegmentation;
    let input = "aé👩‍🚀\n🇫🇮e\u{301}क्‍ष".repeat(130);
    let mut d = doc(&input);
    for stage in 0..4 {
        match stage {
            1 => d.edit(0..2, "字a", false).unwrap(),
            2 => d.step(false),
            3 => d.step(true),
            _ => {}
        }
        let s = d.now.text.to_string();
        let mut stops = vec![0];
        let mut pos = 0;
        for g in s.graphemes(true) {
            pos += g.chars().count();
            stops.push(pos);
        }
        for step in (0..stops.len() - 1).step_by(7) {
            d.move_to(stops[step], false);
            let next = d.now.adjacent(true, false);
            assert_eq!(next, stops[step + 1]);
            d.move_to(next, true);
            assert_eq!(d.now.adjacent(false, false), stops[step]);
        }
    }
}
