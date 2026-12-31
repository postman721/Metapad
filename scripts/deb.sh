#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-only
set -eu
export LC_ALL=C
umask 022
mkdir -p build dist
stage=$(mktemp -d build/pkg.XXXXXX)
trap 'rm -rf "$stage"' EXIT
chmod 755 "$stage"
sh scripts/install.sh "$PWD/$stage/usr"
gzip -n -9 "$stage/usr/share/man/man1/metapad.1"
arch=$(dpkg --print-architecture)
ver=$(sed -n 's/^version = "\(.*\)"/\1/p' app/Cargo.toml)
rev=${PACKAGE_REVISION:-1}
case "$rev" in ''|*[!0-9]*|0*) echo 'Invalid revision' >&2; exit 1;; esac
libc=$(readelf --version-info --wide "$stage/usr/bin/metapad" \
    "$stage/usr/libexec/metapad/metapad-pdf" |
    sed -n 's/.*Name: GLIBC_\([0-9.]*\) .*/\1/p' | sort -V | tail -1)
size=$(find "$stage/usr" -printf '%y %s\n' |
    awk '{k += ($1 == "f" ? int(($2+1023)/1024) : 1)} END {print k}')
test -n "$libc"
mkdir "$stage/DEBIAN"
cat > "$stage/DEBIAN/control" <<EOF
Package: metapad
Version: $ver-$rev
Architecture: $arch
Section: editors
Priority: optional
Maintainer: JJ Posti <jjposti@techtimejourney.net>
Installed-Size: $size
Depends: libc6 (>= $libc), libgcc-s1, libwayland-client0, libxkbcommon0, fonts-dejavu-core,
 libfontconfig1, libcairo2, libpango-1.0-0, libpangocairo-1.0-0, libglib2.0-0t64
Recommends: fonts-dejavu-mono, libx11-6, libx11-xcb1, libxkbcommon-x11-0,
 libxcursor1, libxi6, libxrandr2
Suggests: cups-client
Description: Metapad UTF-8 plain text editor
 Native Rust editor with an iced interface, line numbers, search and
 replace, printer selection, PDF export and live LWM palette support.
EOF
(cd "$stage"; find usr -type f -print0 | sort -z | xargs -0 md5sum >DEBIAN/md5sums)
cat > "$stage/DEBIAN/preinst" <<'PRE'
#!/bin/sh
set -eu
case "${1:-}" in install|upgrade) ;; *) exit 0;; esac
if [ -e /opt/metapad/.install-manifest.json ]; then
    echo "Remove the previous manual Metapad installation first." >&2
    exit 1
fi
PRE
package_paths() {
    (cd "$stage" && find usr -type "$1" | sort | sed 's@^@/@' | tr '\n' ' ')
}
printf 'for dir in %s; do\n' "$(package_paths d)" >> "$stage/DEBIAN/preinst"
echo '    if [ -L "$dir" ] || { [ -e "$dir" ] && [ ! -d "$dir" ]; }; then exit 1; fi
done' >> "$stage/DEBIAN/preinst"
printf 'for file in %s; do\n' "$(package_paths f)" >> "$stage/DEBIAN/preinst"
cat >> "$stage/DEBIAN/preinst" <<'PRE'
    if [ -e "$file" ] || [ -L "$file" ]; then
        if [ "$(dpkg-query -S "$file" 2>/dev/null || true)" != "metapad: $file" ]; then
            echo "Refusing to overwrite an unmanaged file $file" >&2
            exit 1
        fi
    fi
done
PRE
chmod 755 "$stage/DEBIAN/preinst"
# dpkg clamps newer files, but even older source or cached files must
# receive the same mtime. Normalize directory and control entries too.
find "$stage" -exec touch -h -d "@${SOURCE_DATE_EPOCH:?use make deb}" {} +
dpkg-deb --threads-max=1 -Zxz -z6 --root-owner-group --build "$stage" \
    "dist/metapad_${ver}-${rev}_${arch}.deb"
