// SPDX-License-Identifier: GPL-2.0-only
//! Opt-in release probes. Run each in a fresh process for meaningful peak RSS.
//! This exercises the actual layout routines without a compositor or GPU.
use super::*;
use crate::{Search, files, settings};
use std::io::Write;
use std::time::Instant;

fn sample(name: &str, start: Instant) {
    let micros = start.elapsed().as_micros();
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let kib = |key: &str| {
        status
            .lines()
            .find(|line| line.starts_with(key))
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
    };
    println!("probe {name} {micros} {} {}", kib("VmRSS:"), kib("VmHWM:"));
}

#[test]
#[ignore = "release performance probe"]
fn unicode() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    let line = "Ääkköset Καλημέρα 🌲 Helsinki 東京 abcdefghijklmnopqrstuvwxyz 0123456789\r\n";
    let block = line.repeat(1024);
    let mut out = std::io::BufWriter::new(&mut file);
    out.write_all(b"\xef\xbb\xbf").unwrap();
    for _ in 0..160 {
        out.write_all(block.as_bytes()).unwrap();
    }
    out.write_all("unique 🔭\r\n".as_bytes()).unwrap();
    drop(out);
    sample("ready", Instant::now());
    let t = Instant::now();
    let data = files::load(file.path()).unwrap();
    let mut doc = Document::from_rope(data.text, data.format, 100);
    sample("open", t);
    assert_eq!(doc.now.text.len_lines(), 163842);
    let t = Instant::now();
    for _ in 0..100 {
        doc.search("Helsinki", "", false, Search::Next).unwrap();
    }
    sample("find100", t);
    assert_eq!(doc.now.location().0, 99);
    let t = Instant::now();
    assert_eq!(
        doc.search("Helsinki", "", true, Search::Count).unwrap(),
        "163840 matches"
    );
    sample("count", t);
    let t = Instant::now();
    doc.search("unique", "one", true, Search::All).unwrap();
    sample("sparse", t);
    assert_eq!(doc.now.line(163840), "one 🔭");
    let t = Instant::now();
    doc.search("Helsinki", "Helsingfors", true, Search::All)
        .unwrap();
    sample("dense", t);
    assert!(doc.now.line(0).contains("Helsingfors"));
    doc.step(false);
    assert!(doc.now.line(0).contains("Helsinki"));
}

#[test]
#[ignore = "release performance probe"]
fn layout() {
    use std::fmt::Write as _;
    let mut lines = String::new();
    for i in 0..90000 {
        writeln!(
            lines,
            "{i:05} Ääkköset Καλημέρα 🌲 Helsinki 東京 0123456789"
        )
        .unwrap();
    }
    let mut doc = Document::new(&lines, crate::Format::default(), 100);
    drop(lines);
    let prefs = Prefs::default();
    let colors = settings::themes();
    let size = Size::new(960., 720.);
    let mut s = Screen::default();
    macro_rules! view {
        ($d:expr) => {
            Editor {
                doc: $d,
                prefs: &prefs,
                colors: &colors[0],
                active: true,
                python: false,
            }
        };
    }
    view!(&doc).prepare(&mut s, size);
    let t = Instant::now();
    for _ in 0..3000 {
        view!(&doc).prepare(std::hint::black_box(&mut s), size);
    }
    sample("relayout3000", t);
    let t = Instant::now();
    for i in 0..1500 {
        doc.move_to(i % 35, false);
        view!(&doc).prepare(&mut s, size);
    }
    sample("move1500", t);
    let t = Instant::now();
    for i in 0..300 {
        let v = view!(&doc);
        v.scroll(&mut s, if i % 2 == 0 { 72. } else { -72. }, size);
        v.prepare(&mut s, size);
    }
    sample("scroll300", t);
    assert_eq!(s.first, 0);
    let t = Instant::now();
    for _ in 0..250 {
        doc.insert("x", true).unwrap();
        view!(&doc).prepare(&mut s, size);
        doc.step(false);
        view!(&doc).prepare(&mut s, size);
        doc.step(true);
        view!(&doc).prepare(&mut s, size);
        doc.step(false);
        view!(&doc).prepare(&mut s, size);
    }
    sample("editReplay250", t);

    // Reversing a larger wheel step used to evict the rows about to
    // reappear. Include the first visit so both paths measure cold rows.
    let view = view!(&doc);
    let step = view.lh() * 6.;
    let t = Instant::now();
    for _ in 0..150 {
        view.scroll(&mut s, step, size);
        view.prepare(&mut s, size);
        view.scroll(&mut s, -step, size);
        view.prepare(&mut s, size);
    }
    sample("scrollSixRows300", t);
    assert_eq!((s.first, s.skip), (0, 0.));
}

#[test]
#[ignore = "release performance probe"]
fn paste_and_search() {
    let mut app = crate::App::new(Prefs::default(), settings::themes());
    let line = "Ääkköset Καλημέρα 🌲 Helsinki 東京 abcdefghijklmnopqrstuvwxyz 0123456789\r\n";
    let input = line.repeat(163840);
    let token = app.doc.reveal;
    let t = Instant::now();
    let _ = app.update(crate::Msg::Pasted(Some(input), token));
    sample("paste", t);
    assert_eq!(app.doc.now.text.len_lines(), 163841);
    let t = Instant::now();
    let count = app.doc.search("6789\nÄä", "", true, Search::Count).unwrap();
    sample("multiline", t);
    assert_eq!(count, "163839 matches");
}

// The two loops exclude initial shaping and exercise cache hits and misses.
#[test]
#[ignore = "release performance probe"]
fn long_caret() {
    use std::hint::black_box;
    let doc = Document::new(&"Ääδ🌲".repeat(4096), crate::Format::default(), 10);
    let prefs = Prefs::default();
    let colors = settings::themes();
    let mut screen = Screen::default();
    let view = Editor {
        doc: &doc,
        prefs: &prefs,
        colors: &colors[0],
        active: true,
        python: false,
    };
    view.prepare(&mut screen, Size::new(960., 720.));
    let line = &screen.lines[0];
    assert_eq!(line.end, 16384);
    let expected = line.caret(line.end - 3);
    assert!(expected.y > 720.);
    let t = Instant::now();
    for _ in 0..500 {
        let p = black_box(line).caret(black_box(line.end - 3));
        assert_eq!(p, expected);
    }
    sample("sameCaret500", t);
    let t = Instant::now();
    for i in 0..500 {
        black_box(black_box(line).caret(black_box(line.end - 1 - (i % 40))));
    }
    sample("movingCaret500", t);
}

/// Exercise model operations without text shaping or disk access. Alternating
/// queries keep the count probe independent of the last-result cache.
#[test]
#[ignore = "release performance probe"]
fn navigation_and_counts() {
    let mut doc = Document::new(&"aé👩‍🚀".repeat(3000), crate::Format::default(), 10);
    let t = Instant::now();
    for right in [true, false] {
        for _ in 0..9000 {
            let at = doc.now.adjacent(right, false);
            doc.move_to(at, false);
        }
        assert_eq!(doc.now.pos, if right { 15000 } else { 0 });
    }
    sample("grapheme18000", t);

    let mut doc = Document::new(
        &"Aa Bb K ſ 🌲\n".repeat(100_000),
        crate::Format::default(),
        10,
    );
    let t = Instant::now();
    for q in ["a", "B"].into_iter().cycle().take(10) {
        assert_eq!(
            doc.search(q, "", false, Search::Count).unwrap(),
            "200000 matches"
        );
    }
    sample("foldedSingle10", t);
}
