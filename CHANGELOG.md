# 5.1.6 · Final source package

- Validate every native buffer range before borrowing caller memory.
  Centralize pointer conversion in one unsafe block and test address
  overflow, shared inputs and empty ranges inside the output.
- Check possible PDF memory losses by allocation stack and block count.
  Include a successful multipage export in the Valgrind tests.
- Wait for Pango to release the font map before Fontconfig shutdown.
  Preserve disk errors while Cairo finishes cleaning up the PDF stream.
  Skip font initialization for empty PDFs and check both buffered and
  streaming write failures under Valgrind.
- Check paragraph release after scrolling, changing fonts, switching
  documents and closing the view. Add `make validate-font-memory` to
  run the regression under Valgrind.
- Reuse cached paragraphs before evicting rows during wheel reversals.
  Apply pending scrollbar jumps before the next wheel event. Add
  regression tests and a six-row scrolling measurement.
- Check large pastes one block at a time, keeping CRLF pairs and UTF-8
  scalars together. Validate all line joins before changing the document.
- Reuse the last grapheme offset within a revision and skip repeated row
  searches for visible cursor moves. Filter nearby Find Next candidates
  when both variants of the first letter are ASCII.
- Forbid unsafe Rust in the editor, remove the optional allocator hint
  and share checked buffer handling across all five engine entry points.
- Use checked UTF-8 conversion for files and pasted text. Share the
  portable literal matcher across rope chunks and their boundaries.
- Recover from invalid layout offsets and missing overwrite targets.
  Reject overlapping native buffers before writing to them.
- Limit retained print diagnostics to 8 KiB and handle pipe and worker
  failures. Keep PDF input validation outside the native drawing calls.
- Remove duplicate release files and fix source archive generation.
  Enforce Clippy checks for unwrap and expect in production code.
- Keep vertical arrow movement in the same column after horizontal
  scrolling. Map clicks, selections and carets across Unicode paragraph
  separators in styled text.
- Avoid copying long lines for most grapheme steps and count common
  single-letter case-insensitive searches directly in the rope.
- Trim undo and redo history in batches. Ignore stale edit and discard
  commands while confirming a save.
- Check the encoded file size before writing and enforce the editor's
  line limit in the PDF helper.
- Add regression tests and a navigation and counting probe to `make perf`.
- Use a bounded index for rare Unicode characters during exact multiline
  counts. Recheck the whole literal across rope boundaries. Invalidate
  the index whenever the revision changes.
- Reuse validated scalar positions during local edits and history steps.
  Swap the last two shaped rows directly during undo and redo when safe.
  An identical re-edit can reuse a rope from the discarded redo branch
  while retaining normal undo, save point and cursor behavior.
- Shrink iced messages, reuse zoom labels, size browser lists up front
  and release printer data when leaving the print panel.
- Cover sparse Unicode searches, changing and repeated history branches,
  cursor movement outside a changed line and composed keyboard input.

# 5.1.5 · Multiline counting and redraws

- Skip gutter calculation and rope access on unchanged layouts. Check
  document identity, dimensions, scroll position, navigation and every
  style input before reusing the view.
- Filter candidate positions for frequent multiline literals in parallel
  on x86-64. Keep exact Unicode byte comparisons and non-overlapping
  matches across rope leaves. Cache one exact count on large files.
- Reduce the size of messages stored by iced controls, avoid copying
  the whole keyboard event and allocate the footer and column once per
  view build.
- Add regression tests for vector tails, cache invalidation across
  editing and history, and gutter changes at line-count boundaries.

# 5.1.4 · Rapid Find input and long lines

- Process keyboard shortcuts in order with field edits. Preserve typing
  and clipboard input that arrives before Find receives focus. Keep F3
  and Shift+F3 available while the field is focused.
- Resolve nearby matches in the current rope leaf and skip unnecessary
  boundary copies when counting. Check long runs of short lines in blocks.
- Search ordered glyph positions directly on long lines. Reuse unchanged
  rows after edits, keep the full reflow path when wrapping changes and
  avoid building hidden controls or allocating static status labels.

# 5.1.3 · Find Next and Unicode files

- Find short literals close to the cursor without first compiling a
  regular expression. Use the same Unicode simple folding tables for
  both paths. Preserve cross-chunk matches, wrapping and backward search.
- Validate large UTF-8 blocks with SSE2 on x86-64. Retain the standard
  decoder for other targets, small blocks and error reporting. Reuse CR
  and CRLF boundaries to avoid counting the same lines twice.
- Borrow short iced labels and format selected cursor positions in one
  step. On glibc, return unused heap pages when a document switch
  reduces the text size by at least 4 MiB.
- Add Unicode search, byte validity, failed open, line width and label
  tests. Check the UTF-8 predicate against Rust in the fuzz target.

# 5.1.2 · Layout, counting and clipboard memory

- Use a compact layout key and share the generated iced theme across
  frames. Preserve live LWM updates and reflow when shaping inputs change.
- Search short, case-sensitive literals directly in the rope. A small
  window covers matches across chunks, including multiline literals.
- Borrow visible text from shaped paragraphs when the stored text
  matches the original. Keep an exact fallback for paragraph separators.
- Convert large pastes to rope blocks while releasing the original
  clipboard allocation. Preserve a single undo step for each paste.
- Add regression tests for layout invalidation, palette reuse, exact
  counts, Unicode paste boundaries, undo, redo and failed edits.

# 5.1.1 · Font cleanup and editor performance

- Run PDF exports in a bundled helper that releases Pango and Fontconfig
  after each job. Stream the document and check output before saving.
- Retain one queue of visible paragraphs. Reuse unchanged selection spans
  and caret coordinates when scrolling or navigating Unicode documents.
- Find nearby matches directly in a rope chunk, preserving matches across
  chunk boundaries. Avoid redundant scans when opening and pasting text.
- Add a Valgrind check for successful and failed exports. Include both
  executables in installation and reproducibility checks.

# 5.1.0 · Printer selection and PDF export

- Show the default printer below the controls in File → Print. Choose
  another CUPS queue for one job without changing system preferences.
  The main button now reads “Print entire document”.
- Add Print to PDF and Ctrl+Shift+P. Export the entire current buffer
  to a searchable, paginated A4 PDF, including any unsaved changes.
  The PDF option works offline without a printer or CUPS.
- Reuse the file browser and atomic save checks. Confirm PDF replacement
  separately and preserve the original document, undo stack and save status.
- Check printer availability asynchronously and distinguish a missing
  client from an empty printer list. Keep the 4,096-character preview.
- Add a print section to the manual, document dependencies for Debian,
  Arch and Fedora and add native PDF libraries to the Debian package.
- Keep Rust 2024, Rust 1.85 and iced 0.13.1. No new Rust crates are needed.

# 5.0.2 · Native Wayland startup and reproducible packages

- Use the Linux display handle directly to start tiny-skia. Create one
  editor toplevel and avoid the unused window and its decoration surfaces.
- Commit the initial Wayland acknowledgment before decorations and text
  layout so Mutter can apply it even on a slow first frame.
- Put the engine and editor in one Cargo workspace. Remap build paths,
  normalize Debian metadata and add make source and make verify-deb.
- Compact CRLF runs in place during loading and paste. Validate inserted
  lines in blocks while retaining the existing document and line limits.
- Reuse unaffected visible rows during single-line edits, undo and redo.
  Skip redundant layout work and preserve scalar offsets across revisions.
- Scan multiline literal queries with bounded lookahead. Include tests
  for overlapping matches and variable-width Unicode case folding.
- Include a native Wayland trace check and document the local iced change.

# 5.0.1 · Lower peak memory and faster editing

- Stream UTF-8 input into the document in blocks up to 64 KiB. Preserve
  scalar boundaries, BOM and CRLF pairs across read boundaries.
- Cache the last search pattern, scan complete lines in batches and share
  unchanged rope segments across replacements and undo.
- Reuse previously shaped text during navigation, scrolling, undo and redo.
  Keep a bounded cache of short lines. Skip unchanged viewport layouts.
- Limit the async executor to one worker. Wake the GUI on palette changes
  and run print submission on a blocking worker.
- Page large directories, protect save prompts from the editor context
  menu and release file-picker state after failed saves.
- Add module documentation, regression tests and make perf for Linux.
  Keep Rust 2024, Rust 1.85 and iced 0.13.1.

# 5.0.0 · Rust and iced

- Replace the PyQt5 and PyQt6 launchers, editor, menus and dialogs with
  one Rust 2024 executable using iced 0.13.1 and tiny-skia.
- Provide a virtualized editor with Unicode grapheme navigation, line
  numbers, soft wrapping, literal find and replace, statistics, go to line,
  file browsing, atomic saves, print submission and Python highlighting.
- Share UTF-8 rope snapshots across revisions. Preserve the saved revision
  across undo and redo. Treat typing over a selection as one group.
- Keep the six appearance choices, live LWM exports and saved palettes.
  Import compatible 4.x settings and store new preferences in iced.json.
- Build a single architecture-specific Debian package with no Python or
  Qt dependencies. Retain the Rust engine API and cargo-fuzz target.

# 4.6.4 · Faster Unicode opening, undo and redo

- Keep paired UTF-16 units together when passing compressed history
  pages to Qt. This avoids converting every character in a page to a
  four-byte string and back when a supplementary character is present.
  Search, editing and saving still use ordinary Unicode text.
- Fall back to the standard Unicode decoder on other runtimes and
  when the optional CPython constructor is unavailable.
- Check every supplementary scalar, multilingual editing around emoji,
  combining marks, CRLF and BOM preservation, and bulk replay on PyQt5
  and PyQt6. Add a balanced comparison of two or three Rust builds.

# 4.6.3 · Faster large-document editing

- Accelerate case-insensitive Replace All with bounded regular expression
  substitutions. Keep replacement text literal and retain size checks
  before editing. Count ASCII queries in mixed UTF-8 batches directly
  when their case rules agree with the Unicode matcher.
- Read large documents from the current compressed undo revision for
  statistics, searches and saves. Rejoin paragraphs split across pages.
  Use the optional system Zstandard codec on Unicode pages as well.
- Count ASCII words eight bytes at a time in Rust while preserving
  Python whitespace semantics. Keep the existing five C entry points.
- Add a reproducible 8 MiB editing benchmark and regression checks for
  Unicode case matching, page boundaries and literal replacements.

# 4.6.2 · Lower peak memory during Replace All

- Process large single-line searches in batches of complete paragraphs,
  including Unicode and replacements that change length. Compress the
  output as it is produced and commit it as a single undo step.
- Check every batch before changing the document. An oversized result or
  a line that becomes too long leaves the cursor and redo history intact.
- Add regression tests for Unicode history, sparse matches after emoji,
  late validation failures and saved bytes. Add a 16 MiB memory benchmark
  and an explicit installed module path for desktop tests.
- Test the Rust Debian package on GNOME Shell and KDE Plasma with PyQt6
  and native Wayland.

# 4.6.1 · Lower memory use on large files

- Decode large files in batches of complete lines and reuse their compressed
  pages for the first undo revision. Group pages for initial Qt insertion
  to reduce memory use during subsequent bulk edits. Validate the entire
  input before replacing the open document.
- Stream word, line, character and UTF-8 byte counts for the document
  and selection. Avoid whole-document copies during large single-line
  match counts, selection size checks and when turning undo back on.
- Add regression tests for Unicode, boundary-spanning lines, invalid input
  in the last batch, BOM and newline preservation, and saving with undo off.
- Add a repeatable [Debian 13 and Wayland check](docs/debian-wayland.md)
  and a memory benchmark in `tests/qt_statistics_memory.py`.

# 4.6.0 · Rust 2024 and editor reliability

- Require Rust 1.85 or newer for the Rust build. Keep the existing five
  C exports and the Python-only build. Add Cargo manifests, lockfiles,
  Clippy, rustfmt, rustdoc, Valgrind, Miri, AddressSanitizer, coverage,
  cargo-fuzz, Qt integration tests and performance comparisons.
- Keep the caret outside UTF-16 surrogate pairs after replacement,
  undo and redo. Report an incompatible native library with rebuild steps.
- Speed up ASCII word counting and case-insensitive match counting.
  Decode one history page once for an insertion, use ASCII offsets
  directly and skip the full page scan at the end of the document.

# 4.5.1 · Rust packaging and Wayland verification

- Record the glibc version required by the compiled Rust library in Debian
  package dependencies. Recommend the Qt Wayland platform plugin.
- Add `make test-wayland` for the selected backend. Require native Wayland
  and real window focus in the widget suite.

# 4.5.0 · LWM themes and document fixes

- Choose LWM Graphite, Dark and Blue from View → Appearance or use
  `--theme`. List presets and additional palette exports with `--list-themes`.
- Keep Python documents clean when switching themes. Skip syntax
  recoloring when the highlighting colors stay the same.
- Check the original file version even if its path becomes a symlink.
- Preserve nonbreaking spaces and U+2028 during replacement and saving.
  Apply the same Unicode case rules to Replace and Replace All.
- Enforce UTF-8 byte limits when editing across multiple paragraphs.
  Speed up Unicode line validation and avoid rescanning multiline pastes.

# 4.4.0 · Large files with undo disabled and faster saves

- Process large Replace All operations in paragraph batches with undo
  disabled. Validate the entire update before changing the document.
- Reuse the current compressed output for saves and discard it on edits.
- Stream ASCII bytes to the atomic writer. Use system Zstandard when
  available for large ASCII pages, with zlib as the fallback.
- Show the active backend, PyQt binding and version, Qt runtime and display
  platform in Help → About Metapad.
- Add repeated save timings and tests for runtime details, stale saves,
  Unicode boundaries and failed replacements.

# 4.3.0 · Large document performance

- Transfer large documents to Qt in chunks when loading and restoring history.
- Reuse identical pages for ASCII counts and equal-width replacements.
  Stream large ASCII saves through the existing atomic file writer.
- Compress differences between related undo pages. Use a single base
  per page and keep an independent copy when the difference is large.
- Speed up ASCII line validation and avoid unnecessary newline scans.
- Measure CPU time alongside resident memory and add a dense benchmark
  with different content on every line.

# 4.2.0 · Bounded undo history and dense replacements

- Set a persistent history limit in Edit, including zero to disable undo.
- Share compressed document pages across revisions. Preserve one undo
  group per Replace All and keep the saved state separate from history.
- Avoid Qt undo fragments during dense edits. Stream Unicode insensitive
  replacements and use a direct single-byte path in Rust.
- Extend the rendered 16 MiB benchmarks with high match counts, history
  eviction, case options, saved-byte checks and undo/redo checks.

# 4.1.1 · Qt memory and Wayland verification

- Replace spaced-out matches in reverse order within one undo group. Track
  positions in a bounded array and retain the bulk edit for high match counts.
- Update the gutter width only when necessary and reuse font measurements
  and colors throughout each line-number paint pass.
- Test undo, redo, Unicode, rejected replacements and gutter rendering.
- Add a rendered memory benchmark, raw results and native Wayland and
  Debian installation checks.

# 4.1.0 · File formats and memory use

- Choose line endings and the UTF-8 BOM from File → Save format.
- Count literal matches and search backwards in the Find and replace dialog.
  Unchanged Replace All results preserve the selection and undo history.
- Write Rust replacement output directly to a checked caller buffer and
  avoid copying unchanged results. Handle malformed native inputs explicitly.
- Detect line endings without building a match list, normalize before decoding,
  and save in bounded chunks while retaining atomic file replacement.
- Add Unicode, native buffer, file format and widget regressions and a
  repeatable Linux benchmark.

# 4.0.0 · Standalone build

- Extracted the LWM Wayland 0.11.0 editor into a standalone Metapad project.
- Added interchangeable Python and Rust text processing with a shared PyQt interface.
- Added recent files, reload, document and selection counts, date and time insertion,
  zoom and Edit menu clipboard commands.
- Added a Makefile, installer, manual page, desktop entry, AppStream metadata,
  Debian packaging and backend tests.
