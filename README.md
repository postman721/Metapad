# Metapad 5.1.6

<img width="987" height="711" alt="metapad5" src="https://github.com/user-attachments/assets/052818eb-0a1f-4303-b7c4-509e8964f71f" />

A Linux UTF-8 editor with one native Rust and iced interface. The package
provides /usr/bin/metapad and the net.techtimejourney.Metapad desktop entry.
It requires neither Qt nor a Python interpreter. The tiny-skia software
renderer works on Wayland without a GPU. The older 4.x release is separate.

Version 5.1.6 speeds up sparse and absent multiline counts on large
documents. A small search index can serve different queries without
copying the file. The editor reuses line boundaries and shaped text when
typing, undoing or redoing local changes. Iced controls use smaller
messages and the zoom label is shared between redraws.
Wheel reversals reuse up to six recently displayed short lines.

## Prebuild packages

Standalone == Rust binaries. Launch with: ./Standalone/metapad

Deb == Debian package.

## Install on Debian 13 amd64

    sudo apt install ./metapad_5.1.6-1_amd64.deb
    
Launch with: metapad

This upgrades earlier 5.x and 4.x Debian packages. Remove any previous
manual installation first, especially an older /usr/local/bin/metapad
that may take precedence on PATH. Use sudo apt remove metapad to uninstall.
The new app reads compatible settings from ~/.config/metapad/metapad.conf
when iced.json does not exist. The new JSON file in the same directory
stores preferences and up to ten recent paths. XDG_CONFIG_HOME is respected.
Font choices in this version are Monospace, Sans and Serif.

## Build dependencies

Both crates use Rust 2024 and require Rust 1.85 or newer. The first
build downloads the crates pinned in Cargo.lock. Use a C/C++ toolchain
and GNU Make. The commands below include rustfmt and Clippy for
`make check`. Install the PDF libraries before building. The private PDF helper
links Fontconfig, Cairo, Pango, PangoCairo and GObject directly.
The Wayland libraries and fonts are needed to run the editor.

### Debian 13

```sh
sudo apt update
sudo apt install build-essential pkg-config rustc cargo rustfmt rust-clippy
sudo apt install libfontconfig1 libcairo2 libpango-1.0-0 libpangocairo-1.0-0 libglib2.0-0t64
sudo apt install libwayland-client0 libxkbcommon0 fonts-dejavu-core fonts-dejavu-mono

# Additional Debian packaging tools
sudo apt install bash dpkg-dev binutils gzip tar xz-utils

# Optional printer support
sudo apt install cups-client

# Optional testing tools
sudo apt install valgrind poppler-utils
```

The Debian `rust-all` metapackage is optional. The individual packages
above cover the normal build and checks.

### Arch Linux

```sh
sudo pacman -S --needed base-devel rust pkgconf
sudo pacman -S --needed fontconfig cairo pango glib2 wayland libxkbcommon ttf-dejavu

# Optional printer support
sudo pacman -S --needed cups

# Optional testing tools
sudo pacman -S --needed valgrind poppler
```

The Arch `rust` package includes Cargo, Clippy and rustfmt.

### Fedora

```sh
sudo dnf install gcc gcc-c++ make binutils pkgconf-pkg-config rust cargo rustfmt clippy
sudo dnf install fontconfig cairo pango glib2 libwayland-client libxkbcommon \
    dejavu-sans-fonts dejavu-sans-mono-fonts

# Optional printer support
sudo dnf install cups-client

# Optional testing tools
sudo dnf install valgrind poppler-utils
```

### Build and run on all three distributions

```sh
tar -xzf metapad-5.1.6.tar.gz
cd metapad-5.1.6
make
make check
./build/cargo/release/metapad
```

To install system-wide, run `sudo make install` after building.
To install for your account, run `make install PREFIX="$HOME/.local"`.
Use DESTDIR to stage the files. The Debian package installs under /usr
and a default manual installation uses /usr/local. Avoid installing both.
Each installation includes bin/metapad and libexec/metapad/metapad-pdf.
For an uninstalled build, keep the two Cargo binaries together. Run
`make` to build both before starting the editor.

### Build a Debian package

```sh
make deb
make source
make verify-deb
```

The Debian package and source archive appear under dist/. The optional
verify-deb target builds the archive in two fresh directories. It compares
both executables and the entire Debian package byte for byte. Use the same
Rust and Debian toolchain for reproduction. See DEVELOPMENT.md for details.

### Optional developer checks

The iced app lives in app/. The root crate provides the document
utilities, stable C ABI and fuzz target. With Valgrind installed,
`make validate-pdf-memory` checks single-page and multipage exports,
malformed input and disk write failures. It also checks possible losses
against the two native allocation paths described in DEVELOPMENT.md.
Installing Poppler enables automatic PDF text and pagination checks
during `make check`. For fuzzing, coverage and Miri, use a rustup
environment with a stable default toolchain and add the nightly tools.

```sh
rustup toolchain install nightly
rustup component add --toolchain nightly miri llvm-tools-preview
cargo install cargo-fuzz --locked
cargo install cargo-llvm-cov --locked
make perf
make validate-rust-fuzz
make validate-rust-memory
```

## Editing

Use File, Edit, View and Help in the top bar. Esc closes an open panel.
The file browser accepts absolute paths, including hidden files. It lists
up to 2,000 non-hidden entries per directory in pages of 32. The status bar provides quick
access to appearance and save format. Right-click opens edit actions.

| Shortcut | Action |
|---|---|
| Ctrl+N, Ctrl+O, Ctrl+R | New, open, reload |
| Ctrl+S, Ctrl+Shift+S | Save, save as |
| Ctrl+Z, Ctrl+Y or Ctrl+Shift+Z | Undo, redo |
| Ctrl+A, Ctrl+C, Ctrl+X, Ctrl+V | Select all, copy, cut, paste |
| Ctrl+F or Ctrl+H | Literal find and replace with optional case matching |
| F3, Shift+F3 | Next, previous match |
| Ctrl+G, Ctrl+Shift+C | Go to line, count words and characters |
| Ctrl+plus, Ctrl+minus, Ctrl+0 | Increase, decrease, reset size |
| F5 | Insert local date and time |
| Ctrl+P | Preview text, select a printer or print to PDF |
| Ctrl+Shift+P | Open the PDF save dialog directly |
| Ctrl+Q | Quit with an unsaved-changes prompt |

Python comment
and string highlighting applies to .py and .pyw documents up to 1 MiB.

The editor uses a UTF-8 rope with shared snapshots for undo and redo. The
viewport shapes visible logical lines with iced. Edit → Undo limit controls
the number of groups retained from 0 to 1,000 (default 100). A replacement
of all matches is one group. Save keeps history. Changing the save format
does not edit the text and is independent of the undo stack.

Files are limited to 16 MiB including the encoded output, and lines to
16,384 Unicode scalar values. NUL and invalid UTF-8 are rejected. Uniform
LF, CRLF or CR endings and the UTF-8 BOM are preserved. Mixed endings
require confirmation before conversion. Saving uses a same-directory
temporary file, checks for external changes and then renames it. Opening
a symlink resolves its target. Save As refuses to replace a symlink.
Save a copy for hard links and files owned by another user. As with other
rename-based editors, extended attributes and ACLs may be lost.

## Printing and PDF export

Open **File → Print** or press **Ctrl+P**. The printer selector lists
CUPS queues accepting jobs. The default printer appears underneath the
controls and is preselected when available. Choose another printer for
just this job using the list or the up and down arrow keys. Click
**Print entire document** or press Enter to submit. If no default is
configured, select a queue explicitly. Reopen the panel to refresh it.

Printing uses `lpstat` for discovery, `lp` to submit plain text and
`timeout` from coreutils to limit waits. It requires the CUPS client
and a configured local or remote print service that accepts text.
Install the optional printer package above if needed. Check destinations
with `lpstat -a` and the default with `lpstat -d`. A successful submission
means the queue accepted the job. Check `lpstat -o` for pending jobs.

Choose **Print to PDF…** or press **Ctrl+Shift+P** to bypass the queue.
Choose a folder, enter a filename and click **Save PDF**. Metapad adds
.pdf if omitted and asks before replacing an existing PDF. A PDF cannot
replace the open document. This works offline without CUPS or a PDF
printer. Export uses A4 portrait pages, 10-point monospace text, wrapping,
and automatic page breaks. For additional scripts or emoji, install fonts
covering the required characters. A short-lived helper renders each
job, which keeps PDF libraries and their font caches out of the editor.

The preview shows the first 4,096 characters as plain text. Both actions
include the full document and unsaved edits as they were at submission.
They leave the text file, undo history and save status alone. You can
continue editing during the job. Wait for it to finish before quitting.

## Appearance

Use View → Appearance or metapad --list-themes. The built-in IDs are
desktop (Follow LWM), lwm-graphite, lwm-dark, lwm-blue, light and dark.
For example, metapad --theme lwm-blue notes.txt selects and saves LWM Blue.
Follow LWM checks ~/.config/lwm-wayland/app-palette.json every two seconds.
An absolute LWM_APP_PALETTE_FILE overrides that path. The default fallback
is Night. Put additional version 1 LWM palette exports up to 4,096 bytes
in the themes/ folder beside that file and reopen Appearance to see them.
The command-line IDs are palette- followed by the filename without .json.

## Source and notices

The program is GPL-2.0-only. See Copyright, LICENSE and THIRD-PARTY.txt.
The launcher icon and LWM client notices are separate. The original source
reference is recorded in PROVENANCE.json. The historical upstream snapshot
is excluded from the build and Debian package.

## Development

See DEVELOPMENT.md in the source archive for the module map, memory
invariants and manual Wayland checks. Run make perf on Linux to measure
the release-mode viewport and document workloads.
