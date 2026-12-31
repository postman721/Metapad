#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Two clean extractions, no shared target cache. Only the download cache
# may be shared. Compare the executables and the complete Debian archive.
set -euo pipefail
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
version=$(sed -n 's/^version = "\(.*\)"/\1/p' app/Cargo.toml)
package=metapad_${version}-${PACKAGE_REVISION:-1}_$(dpkg --print-architecture).deb
unset CARGO_TARGET_DIR
export CARGO_HOME=$(realpath -m "${CARGO_HOME:-$HOME/.cargo}")
for name in first second-build; do
    mkdir "$tmp/$name"
    tar -xf "dist/metapad-$version.tar.gz" -C "$tmp/$name" --strip-components=1
    (
        cd "$tmp/$name"
        if [[ $name == second-build ]]; then
            umask 077
            export TZ=Pacific/Auckland
            # Also vary mtimes of all extracted inputs.
            find . -exec touch -h -d '@1546300800' {} +
        fi
        bash scripts/release.sh
    )
done
for file in build/cargo/release/metapad build/cargo/release/metapad-pdf "dist/$package"; do
    cmp "$tmp/first/$file" "$tmp/second-build/$file"
    sha256sum "$tmp/first/$file"
done
cp "$tmp/first/dist/$package" dist/
