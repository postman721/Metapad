# Developing Metapad

Start in the directory containing the Makefile. The root Cargo manifest
builds the library. app/Cargo.toml builds the iced app and its PDF helper. All offsets
in the editor model count Unicode scalar values. See the table below for
the conversions needed at storage, search and display boundaries.

## Module map

| Path | Responsibility | Important invariant |
|---|---|---|
| app/src/keys.rs | Keyboard dispatch and initial Find focus | Keep editing and command messages in the same event batch. Apply focus once during layout. |
| app/src/main.rs | CLI, application state, messages and user intents | Only a successful save or explicit Discard can resume an action that would close a modified file. |
| app/src/ui.rs | Menus, panels, commands and status | Keep the editor at the same widget-tree index so a panel toggle retains the viewport. |
| app/src/viewport.rs | Layout, selection geometry, scroll and hit testing | Rope offsets count scalars. Glyph clusters use bytes relative to the line. Screen coordinates use logical pixels. |
| app/src/document.rs | Selection, navigation, validation, snapshots and statistics | Validate before mutation. The saved ID and output format determine whether the document is dirty. |
| app/src/document/search.rs | Literal matching and transactional replacement | Single-line batches end at LF. Multiline batches look ahead by one fewer scalar than the query length. |
| app/src/files.rs | UTF-8 input, BOM, line endings, stamps and atomic writes | Retain the expected stamp across Save As when choosing the current path. |
| app/src/settings.rs | Preference migration and palette validation | Read LWM files as data. Never modify them. Keep the last good colors on malformed updates. |
| app/src/runtime.rs | Background worker and palette subscription | Keep blocking tasks off the single asynchronous worker. |
| app/src/printing.rs | Printer discovery, job selection and CUPS submission | Submit the explicitly selected queue as a separate argument. Wait for worker completion before exiting. |
| app/src/pdf.rs | Launch the private renderer | Resolve it relative to the editor. Only publish output after the pipe and process both succeed. |
| app/src/bin/metapad-pdf.rs | Cairo PDF output and Pango text layout | Keep the writer alive through surface destruction. Finish and check native output before publishing a file. |
| rust/lib.rs | Word counting and the native document ABI | Every exported unsafe function documents buffer ownership and validity requirements. |
| scripts/ | Staging and Debian package generation | Compare results of make deb. Refuse collisions with unmanaged installation paths. |

## Native startup

The editor forbids unsafe Rust. The native engine routes all five C
entry points through `with_buffers`. It checks lengths, null pointers,
address overflow and input/output overlap before borrowing any caller
memory. Read-only inputs may overlap. Empty ranges use Rust's empty
slices. One unsafe block converts the checked pointers to references
for the callback. Each entry point needs an explicit unsafe call because
only the caller can guarantee live, initialized storage and exclusive
write access. The engine rejects unused unsafe blocks at compile time.

The local iced_winit patch is scoped to the tiny-skia build. The Linux
display adapter owns the display for the renderer lifetime. Only the
editor needs a real window. Never make a fake native window pointer.
See vendor/README.md for the upstream source and patch rationale.

On a test desktop with a Wayland socket, collect a trace from the
installed package. Open a disposable file and quit normally. Keep
the trace private and delete it when finished.

    umask 077
    env -u DISPLAY WAYLAND_DEBUG=client metapad demo.txt 2>client.trace
    sh scripts/check-wayland.sh client.trace

Pass a second argument containing the GNOME Shell log excerpt from the
same launch to check for Mutter's has_last_sent_configuration assertion.
The checker expects one xdg toplevel, an initial commit after the first
ack_configure and a later frame commit with an attached buffer on that
same editor surface. A decoration buffer alone cannot satisfy it.
Run with no other editor windows in the same process.

For a slow-start regression test, monitor the trace in a disposable
GNOME VM. Pause the test process with SIGSTOP just after the first
set_window_geometry, then verify the editor surface has committed
after ack_configure and has no buffer attached yet. Resume it with
SIGCONT after six seconds, including a cleanup path to resume on test
failure. If the editor already attached a buffer, the test missed the
window and must be repeated. Save an edit, quit and check both logs.
Keep this delay in the test harness only.

## Rapid Find input

The root widget delegates to the existing column. It routes keyboard
events ignored by the children through the same iced Shell that carries
text changes and submissions. A separate keyboard subscription can run
later and change the order of Enter, Escape and F3.

Ctrl+F may arrive in the same batch as the whole query. In that case
App edits the pending query until the next layout. The first layout
consumes the one-shot focus request, selecting a prefilled query or
leaving the caret after the new input. The mounted text input then owns
editing. Run the keys module tests after changing event handling. They
exercise all 128 ways to split the eight-key regression case across
redraws, plus Unicode erasure, clipboard and backward searches.

## Redraws and control size

Editor::current compares the stored revision, document origin, window
size and shaping inputs before looking up any text. A matching revision
also fixes the line count, which determines the gutter. Keep StyleKey,
current and the layout invalidation tests in sync. A current screen can
still need a new selection, scroll position or cursor reveal. Check the
region and navigation token before returning early.

Each button holds its Msg inline. The keyboard route keeps a logical
character for Ctrl shortcuts and the composed text for typing, including
AltGr. Named keys can carry text too. Preserve this distinction and the
batch ordering in keys.rs. Keep the zoom caption synchronized in App::zoom.
The printer list moves from the discovery message into the print panel
in the same box. Closing the panel releases the box.

### Editing and history

For a single grapheme step, Revision::local_grapheme gives GraphemeCursor
the absolute byte offsets of the caret and its rope chunk. Going left
uses the chunk containing the preceding scalar. Within one revision,
reuse the last boundary's byte offset only at its matching scalar
position. Count only the scalars crossed by the step. A new revision
starts with an empty hint. When a chunk lacks context, retry on the
logical line. LF separates graphemes in the normalized model.
Word motion still uses the line's Unicode word boundaries.

Document::trim drops distant redo revisions before old undo revisions.
The next redo is at the back of the vector. Removing the prefix in one
operation preserves the order of the surviving steps.

LineEdit records the two revision IDs, the replaced scalar range, the
line number, its common start and both ends. The end is the position
before LF or at EOF. Use these bounds only if the requested revision
matches and the entire requested range falls inside the line.
A change spanning a newline needs a new lookup. Cursor motion does
not change a revision, so checking the line extent is essential.

After undo, matching_redo checks both IDs and the exact replacement
range, then compares every inserted scalar against the redo rope.
The retained suffix determines the insertion end even if the user moved
the cursor before undo. Reuse only the rope. Commit normally to create
a new revision, invalidate redo and respect the current typing group.
A different replacement must take the regular edit path.
The viewport can swap the last displaced row with the current one when
text identity, line number and height match, selection is empty and
style is unchanged. The general layout pass handles height changes.

## Tracing a change

1. An iced button or keyboard event emits a message. Route both through
   the same update branch. Text fields consume their own keystrokes.
2. Document edits validate the retained joins, the new text and the
   resulting size. Commit once per editing operation. Consecutive typing
   can reuse the current rope because the previous revision is already in
   history. A held print snapshot must remain readable after a new edit.
3. Cursor movement increments the reveal counter but leaves the revision
   ID alone. The layout cache can then skip traversing an unchanged region.
   Undo restores a previous ID. Opening a document creates a new origin,
   so cached text is discarded even when the new document looks similar.
4. Layout stores visible paragraphs in widget state until painting finishes.
   Do not allocate a temporary paragraph only in draw. A six-entry cache
   keeps recently displaced unselected lines up to 256 bytes for reversing
   a scroll or undoing an edit. When scrolling down, consume cached
   bottom rows before adding displaced top rows. Reuse positions only
   while revision, style and selection still match. Add any new shaping
   input to StyleKey.
   Row reuse requires a matching revision and line number or an actual
   text comparison. The single-line fast path checks both revision IDs
   and shifts subsequent rows by the change in scalar count. For a change
   of selection, compare the selected interval clipped to each line.
   The visible deque stays consecutive. Its caret positions are relative
   to each paragraph, so a scroll or shifted document offset stays valid.
   For an edit that leaves row height unchanged, replace just that row
   and adjust later offsets. Height changes still require reflow. On long
   ordered runs, use binary search in the shaped glyphs. Preserve the
   linear fallback for bidirectional or noncontiguous runs.
5. Saving writes through a temporary file in the same directory. Check
   the stamp before and after the write. A failed save must retain the
   current text and cancel the pending intent.

## Layout and memory

Iced shares a font database and parsed font faces across windows and
documents. Font fallback can load additional faces as new scripts appear.
Metapad owns the visible paragraphs and at most six recently displaced
rows. Switching fonts or documents drops both sets on the next layout.
Keep the shared font system intact while the renderer can use it.

Run `make validate-font-memory` on Linux with Valgrind to check paragraph
lifetimes. Weak references let the test verify reuse during scrolling
and release after eviction, font changes, document changes and viewport
destruction. The test exercises text layout without opening a window.

Memcheck reports errors and fails the target for definite and indirect
leaks. It can classify allocations in the shared font system as possibly
lost at exit. Compare runs with the same fonts and scripts. Investigate
growth after warm-up and check stack traces before attributing these
allocations to an open document.

Colors::fixed stores the three original RGB values used in paragraph
spans. Changing these, the font face, zoom, wrapping width or syntax
mode invalidates shaped lines. Treat a palette as immutable after
construction. Build a new one for live updates. Each palette initializes
its own iced theme on first use and later frames clone the shared theme.

Line::text borrows the first line of the iced paragraph whenever it has
the same contents as the original logical line. A rich-text paragraph
can split at Unicode separators. In that case the line retains its full
source for selection and byte offsets. Keep the paragraph alive until
painting completes. Avoid copying all visible strings into a second cache.

When rich text splits a logical line, SplitSource stores the original
string and the start byte of each rendered paragraph. For a pointer hit,
add that paragraph's start to the renderer's local byte index. For a
selection or caret, find the paragraph first and subtract the start.
Screen::hit takes unscrolled text coordinates. Add the horizontal scroll
offset when converting a pointer location, never for a caret position.

Document::paste rejects clipboard input above 16 MiB. Below 1 MiB,
use the ordinary edit path, compacting carriage returns only if present.
For larger input, build a temporary rope backwards in 512 KiB blocks.
Keep each UTF-8 scalar and CRLF pair together. Compact each block in
place, reject NUL and check the normalized UTF-8 once before borrowing
it as text. Carry the leading line width of the validated suffix into
the next check and include the document prefix in the final block.
Check the resulting byte size before committing a single revision.
Errors leave the document and its history unchanged.

Shrink the clipboard allocation as blocks enter the rope. The allocator
controls when freed pages return to the OS. Short labels borrow the
supplied text where possible. The status bar and window title still
mark modified documents.

## Opening files

Each normalized block ends on a scalar boundary. When no standalone LF
has appeared, CR compaction already knows the longest run in bytes and
the offset of the last unfinished line. If that byte bound plus the
incoming width fits the scalar limit, only the tail needs counting.
Otherwise use the general line validator. This preserves limits for
long multibyte lines and files with mixed endings.

The decoder validates each normalized block with the checked
`simdutf8::basic::from_utf8` API before appending to the rope.
The fuzz target compares the file validator against
`std::str::from_utf8`.

## Saving files

The rope uses LF alone as a line break. Its line count includes the
possibly empty last line, so the CRLF expansion is exactly one byte per
line after the first. Include the optional three-byte BOM before checking
the output size. Keep Ropey's optional Unicode line breaks disabled.

## Find Next

For a literal up to 32 bytes, start in the rope leaf containing the end
of the selection. Resolve both the offset and line from that leaf for a
local match. Exact matching can scan the remaining leaf. When the first
simple-fold class consists of exactly two ASCII bytes, scan up to 516
bytes for either value and verify the suffix with Unicode classes. For
all other folded queries, try up to 129 scalar positions.
At a nearby leaf boundary, keep
enough overlap for a split match and scan through the end of the last
candidate. Case-insensitive searches compare Unicode simple-fold classes
from regex-syntax, also used by the regex engine. One input scalar still
corresponds to one query scalar even when their byte widths differ.

A miss triggers the normal search from the original start, including
wraparound. Reuse that compiled pattern for subsequent sparse searches.
Never cache a document slice or a result offset across edits.

## Counting literals

For a case-insensitive ASCII query of one byte, inspect its Unicode
simple-fold class. One or two ASCII alternatives can be counted directly
in each chunk. Fall back to the full matcher for wider classes, including
the Kelvin sign and long s. The differential test checks printable ASCII
queries against the regex engine.

Short case-sensitive counts bypass regular expression construction.
A literal of N bytes needs at most N − 1 unmatched bytes from the previous
chunk and N − 1 bytes from the current one. A boundary match consumes
the relevant prefix before searching the rest of the chunk. After the
last match only the remaining unmatched suffix may carry over. The
window can start inside a UTF-8 scalar because it is compared as bytes.
A valid UTF-8 literal always starts and ends at scalar boundaries.
Skip the carry buffer when the suffix lacks the first literal byte.
The 256-byte cutoff bounds that window to 510 bytes. Longer and folded
queries keep the general batched path and its scalar lookahead.

One `memchr::memmem::Finder` serves the entire count, including
cross-chunk comparisons. Record the end of the last complete hit in
each chunk so the seam search preserves non-overlap. Check the result
against flat strings for dense matches and long unmatched tails.

On files of at least 64 KiB, LastCount retains the last literal and
its count. It also keeps a bounded AnchorIndex for exact multiline
queries. Sample one middle leaf to choose an uncommon scalar. A missing
scalar in the sample proves nothing about the document. Search every
leaf for the full UTF-8 scalar and keep at most 256 sorted u32 byte
offsets for one scalar. At the 257th occurrence, discard the partial
list and use the full matcher. Up to eight proven absences and eight
frequent scalars can guide further queries. The latter only suppress
unhelpful sampling. No snapshots or document slices are retained.

A new literal containing the indexed scalar can use these same positions.
Subtract the scalar's byte offset in the query, verify the full literal
and skip starts already consumed. A candidate may be inside a scalar,
so compare bytes and avoid unchecked string indexing. On a revision
change, reset both the last count and the index before lookup. Test
coalescing, equal-length edits, undo and redo. Folded matching still
uses the general search path.

## Printing and export

Opening the print panel launches a bounded printer query using the C
locale. Only the matching request ID can populate the current panel.
The default and the selected destination are independent. If the default
is absent or unavailable, the user must actively choose another queue.
Do not silently redirect to a fallback when a printer disappears.

The printer worker starts lp with the queue as a separate argument.
It writes UTF-8 rope chunks to standard input while draining diagnostics.
CUPS handles formatting for the physical printer. Keep both lookups and
submissions on blocking workers. A submission timeout can be ambiguous,
so check the queue before retrying.

PDF export uses File → Print → Print to PDF or Ctrl+Shift+P. This path
does not run lpstat or lp when opened directly. It shares the browser
and files::atomic_write with Save As, and uses a separate overwrite
message. A PDF must never call mark_saved or consume a pending intent.
The worker owns the immutable input snapshot while the user continues
editing. Both the text save and PDF paths verify the target again after
writing and before replacing it.

The editor streams normalized UTF-8 from the rope through a buffered
pipe. The private metapad-pdf process receives the open temporary output
file as stdout. Keep diagnostic messages on stderr. Drain stderr while
sending text. Retain up to 8 KiB for error messages and drain the rest.
Check both the writer result and the helper exit status.

The helper validates the first line before rendering. Empty input needs
only Cairo and produces one blank page. For text, release the layout,
context and surface, then clear the thread's default PangoCairo font map.
A font matching worker can still hold the map. A GObject destroy callback
signals when the last reference is gone. Call FcFini only when safe.
If font setup fails or the map survives five seconds, leave global cleanup
to process exit. Keep this process-wide cleanup out of the GUI.

The PDF ABI declarations live in app/src/bin/metapad-pdf.rs. The linker receives
versioned library names. Pango wraps each bounded logical line at word
or character boundaries. Every rendered row uses its measured baseline
and height, including fallback fonts. Keep the layout, context and PDF
surface on one thread. Never reuse a borrowed line after changing the
layout text. On a write error the callback records the first failure
and discards further bytes so Cairo can finish releasing its stream.
Stop reading input and fail the export on either a callback error or
a final flush error. Never publish a partial PDF.

### Interpreting PDF memory checks

`make validate-pdf-memory` prints each Memcheck report. It fails on
memory errors, definite or indirect losses, and unexpected possible
losses. Empty exports skip Pango and must have no possible losses.
For text exports, two native allocations can appear once each per helper.

- Pango caches the default language using a pointer inside the allocation.
  The language is borrowed. Never free it from the renderer.
- The Pango font worker can still be exiting after the map is released.
  Its thread-local storage belongs to the system loader. Pango owns the
  thread and provides no join handle to the renderer.

On x86-64 with Pango 1.56.3 and glibc 2.41 these were 26 and 368 bytes.
The check uses stack frames and block counts because sizes vary. If a
library update changes a stack, inspect the full report before changing
the check. To compare shutdown timing, repeat the check with
`VALGRIND_OPTS="--fair-sched=yes --scheduling-quantum=10000"`.

### Print regression checklist

1. Use isolated test queues with output paused. Set one as default,
   print there, then choose the other. Compare both spooled documents
   with the unsaved LF-normalized input and check the default is unchanged.
2. With no CUPS client, check the panel opens, the physical print button
   stays disabled and PDF export still works.
3. Include Greek and accented text, a long unbroken word and a marker
   beyond the preview. Check page count with pdfinfo and extracted text
   with pdftotext. Compare the source file with its original bytes.
4. Cancel a PDF overwrite, test an externally changed file, and undo the
   unsaved edit after export. Confirm the editor still targets the source.

## Performance checks

Run make perf on Linux. Each ignored test runs in a separate process.
The probe columns are operation, elapsed microseconds, current RSS in KiB
and process peak RSS in KiB. Peak RSS is cumulative within a test.
The navigation_and_counts probe walks a long mixed Unicode line in both
directions, then alternates single-letter case-insensitive counts. Its
two timings exclude construction of the documents and all rendering.
The Unicode fixture exercises loading, repeated Find Next, counting,
one sparse replacement and a dense replacement. The paste probe sends
a large CRLF string to the app message handler, then counts a multiline
pattern. A multiline batch returns a searchable slice and a cut position.
Resume at the larger of that cut and the last match end to avoid matching
overlapping literals twice. The layout fixture uses
90,000 distinct numbered rows. It measures layout and wheel reversals
of three and six rows without compositor timing. The edit benchmark
includes preparing the viewport after each edit, undo, redo and final
undo.

For comparisons use the same Rust toolchain, locked dependencies, CPU,
fonts and zoom. Alternate version order and compare medians. To test
5.1.4 and 5.1.5, use their matching release probes. Run each ignored
test individually with
cargo test --manifest-path app/Cargo.toml --release --locked followed by
the test name and -- --ignored --nocapture --test-threads=1.

## Reproducing the package

Run make deb from the project root for the Debian release build. Run
make source for the deterministic source archive. Run make verify-deb
for a clean comparison of two extractions. It also writes the verified
package under dist/. This takes two full builds and needs room for two
independent Cargo targets. The download cache can be shared. Set
CARGO_NET_OFFLINE=true only after fetching the locked Linux dependencies.

The root Cargo.lock pins the app and engine. Both paths and the local
iced_winit and winit dependencies are below the same workspace root to avoid embedding
absolute paths in Cargo's crate identities. The fuzz workspace keeps a
separate lock. Use the same architecture, Rust compiler, native linker,
Debian build utilities, source files, PACKAGE_REVISION and SOURCE_DATE_EPOCH.
The default revision is 1. The default epoch is 1798588800, midnight UTC
on 30 December 2026. Update the epoch in scripts/release.sh and
scripts/source.sh together for a future release.

The Debian build sets its own encoded Rust flags to remap the source,
target and Cargo cache directories. The regular make rust target retains
developer settings. Compare like-for-like release packages. scripts/deb.sh
sorts the maintainer script paths, calculates installed size from file
lengths, normalizes timestamps, uses root ownership and selects one xz
thread. scripts/reproduce.sh varies the extraction paths, input mtimes,
time zone and umask. The comparison fails on any byte difference.

## Testing a release

- Run make check and make validate-pdf-memory. The latter runs Memcheck
  on the renderer itself. Check definite and indirect losses on all paths.
  Use make validate-rust-memory and make validate-rust-fuzz
  separately for native engine diagnostics. The latter requires cargo-fuzz
  and nightly Rust. The project and production build use stable Rust.
- Build with make deb. Install the package in a clean Debian 13 VM, then
  repeat in a separate VM starting with the previous package. Run dpkg -V
  metapad, apt-get check and desktop-file-validate on the desktop entry.
- Test each desktop with DISPLAY unset, an active Wayland session and
  WAYLAND_DEBUG=client for the test process. Check the application ID,
  title and buffer attachment. Keep protocol logs private because they
  can contain filenames and input events.
- Use a disposable file with a UTF-8 BOM, non-ASCII text and CRLF endings.
  Type, save, undo and save, then compare the file with the original bytes.
  Redo and save, and compare with the expected edit. Check Ctrl+Q exits.
- Test a conflicting external save, a mixed-ending file, a partially written
  palette and a missing palette. Check the existing user configuration
  survives package upgrade and removal.

### Reproducing the Find timing failure

Run the keys tests without a compositor first.

```sh
cargo test --manifest-path app/Cargo.toml --release --locked keys::tests
```

For the integration check, open a disposable two-line file with
`xHelsinki` followed by `Row 000 Helsinki`. Keep case matching off.
Send Ctrl+Home, Ctrl+F, h, e, Enter, Escape, F3, x and Ctrl+S without
waiting for a frame after Ctrl+F. The first line must stay unchanged.
The second must read `Row 000 xlsinki`. Undo and save, then compare the
complete file with its original bytes. Repeat with BOM and CRLF.

A virtual keyboard driver should queue key-down and key-up together.
A slow synchronous round trip between these events can trigger normal
key repeat in the compositor. Check the timestamps of both events when
diagnosing duplicated input. Keep the driver's timings and any failed
runs with the release test notes.
