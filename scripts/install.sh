#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
set -eu
prefix=$1
case "$prefix" in /*) ;; *) echo "Use an absolute installation prefix." >&2; exit 1 ;; esac
bin=${CARGO_TARGET_DIR:-build/cargo}/release
install -Dm755 "$bin/metapad" "$prefix/bin/metapad"
install -Dm755 "$bin/metapad-pdf" "$prefix/libexec/metapad/metapad-pdf"
# Only install the release metadata, even if a local build has extra files.
for path in applications/net.techtimejourney.Metapad.desktop \
    icons/hicolor/scalable/apps/metapad.svg \
    metainfo/net.techtimejourney.Metapad.metainfo.xml man/man1/metapad.1; do
    install -Dm644 "data/$path" "$prefix/share/$path"
done
dir="$prefix/share/doc/metapad"
install -d "$dir"
install -m644 README.md LICENSE ICON-LICENSE LWM-THEME-CLIENT-LICENSE "$dir"
install -m644 vendor/iced_winit/LICENSE "$dir/ICED-LICENSE"
install -m644 vendor/winit/LICENSE "$dir/WINIT-LICENSE"
install -m644 Copyright "$dir/copyright"
gzip -n -9c THIRD-PARTY.txt >"$dir/THIRD-PARTY.txt.gz"
