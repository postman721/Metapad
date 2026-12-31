#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
# Inspect a private WAYLAND_DEBUG=client trace of one editor launch.
# Pass the compositor log excerpt covering *only* this process lifetime
# as argument two when checking Mutter. Never print input or filenames.
set -eu
test "$#" -ge 1 || { echo "Usage: $0 client.trace [mutter.log]" >&2; exit 2; }
# Match the editor's wl_surface, not a decoration or pointer buffer.
awk '
/\.get_xdg_surface\(new id xdg_surface/ {
    id = $0
    sub(/^.*wl_surface[#@]/, "", id)
    sub(/[^0-9].*$/, "", id)
}
/\.get_toplevel\(new id xdg_toplevel/ { top++ }
/\.set_app_id\("net.techtimejourney.Metapad"\)/ { app++ }
/xdg_surface[#@][0-9]+\.ack_configure\(/ { configured = 1 }
configured && id != "" && $0 ~ ("wl_surface[#@]" id "\\.attach\\(wl_buffer") { attached = 1 }
configured && $0 ~ ("wl_surface[#@]" id "\\.commit\\(") {
    if (attached) mapped = 1
    else ack_committed = 1
}
END { if (top != 1 || !app || !ack_committed || !mapped) {
    print "Expected one toplevel with separate ack and frame commits, saw", top+0, "toplevels"
    exit 1
} }
' "$1"
if [ "$#" -gt 1 ]; then
    test -r "$2"
    awk '/has_last_sent_configuration/ { bad=1 }
         END { if (bad) { print "Mutter startup assertion detected"; exit 1 } }' "$2"
fi
echo "Single Wayland toplevel verified"
