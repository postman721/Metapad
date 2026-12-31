#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# Exercise the shipping renderer, including its error paths. A normal
# export failure returns 1. Valgrind errors use a distinct exit code.
set -eu
renderer=${CARGO_TARGET_DIR:-build/cargo}/release/metapad-pdf
log=$(mktemp)
trap 'rm -f "$log"' EXIT

# Keep the full report. Check origins and block counts, since allocation
# sizes vary with the locale, architecture and dynamic loader.
check_possible() {
    awk -v fonts="$1" '
    /are possibly lost in loss record/ {
        if (!fonts || $5 != 1) bad = 1
        record = 1
        language = tls = thread = 0
        next
    }
    record && $2 == "by" {
        if ($4 == "pango_language_from_string") language = 1
        if (language && $4 == "pango_language_get_default") { languages++; record = 0 }
        if ($4 == "_dl_allocate_tls") tls = 1
        if (tls && $4 == "g_thread_new") thread = 1
        if (thread && $4 == "pango_cairo_font_map_get_default") { workers++; record = 0 }
    }
    record && NF == 1 { bad = 1 }
    /possibly lost:/ { blocks = $7 }
    /ERROR SUMMARY: 0 errors/ { complete = 1 }
    END {
        if (!complete || bad || record || languages > 1 || workers > 1 ||
            blocks + 0 != languages + workers) exit 1
    }' "$log" || { echo "Unexpected or incomplete Memcheck report for $2" >&2; exit 1; }
}

check() {
    echo "Testing $1"
    result=0
    valgrind --log-fd=3 --num-callers=24 --leak-check=full \
        --show-leak-kinds=definite,indirect,possible \
        --errors-for-leak-kinds=definite,indirect --error-exitcode=77 \
        "$renderer" >"$2" 3>"$log" || result=$?
    cat "$log" >&2
    test "$result" = "$3"
    check_possible "${4:-1}" "$1"
}
printf 'Helsinki — Καλημέρα 🌲\nCafé, Москва, åäö, 51 €, العربية\n\n' | check unicode /dev/null 0
check empty /dev/null 0 0 </dev/null
# Exercise both the final buffered flush and an error inside Cairo's
# callback while writing a multi-page document with embedded fonts.
check flush-error /dev/full 1 0 </dev/null
pages() {
    awk 'BEGIN {
        for (i = 0; i < 160; i++) print i, "Helsinki — Καλημέρα 🌲 Café, Москва, åäö, 51 €, العربية"
    }'
}
pages | check multipage /dev/null 0
pages | check stream-error /dev/full 1
printf 'Helsinki\n\377\n' | check invalid-input /dev/null 1
