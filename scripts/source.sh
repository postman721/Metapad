#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Archive only release inputs. Build trees, local caches and fuzz crashes
# must never leak into a published source archive.
set -euo pipefail
export LC_ALL=C TZ=UTC
umask 022
version=$(sed -n 's/^version = "\(.*\)"/\1/p' app/Cargo.toml)
[[ $version =~ ^[0-9]+[.][0-9]+[.][0-9]+$ ]] || exit 1
mkdir -p dist
archive=$(mktemp dist/.source.XXXXXX)
trap 'rm -f -- "$archive"' EXIT
tar --sort=name --format=gnu --owner=0 --group=0 --numeric-owner \
    --mtime="@${SOURCE_DATE_EPOCH:-1798588800}" --mode='u+rwX,go+rX,go-w' \
    --transform="s,^,metapad-$version/," \
    -cf - .cargo/config.toml .gitignore Cargo.toml Cargo.lock Makefile \
    CHANGELOG.md DEVELOPMENT.md README.md Copyright LICENSE \
    ICON-LICENSE LWM-THEME-CLIENT-LICENSE THIRD-PARTY.txt PROVENANCE.json clippy.toml \
    app/Cargo.toml app/src app/tests data fuzz/Cargo.toml fuzz/Cargo.lock \
    fuzz/fuzz_targets rust scripts vendor \
    | gzip -n -9 >"$archive"
chmod 644 "$archive"
mv -fT -- "$archive" "dist/metapad-$version.tar.gz"
