#!/bin/bash
# SPDX-License-Identifier: GPL-2.0-only
# Keep host paths out of file!(), panic locations and linked dependencies.
# cargo's unit separator also permits spaces in the project and cache paths.
set -euo pipefail
export LC_ALL=C TZ=UTC CARGO_INCREMENTAL=0
export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-1798588800}
[[ $SOURCE_DATE_EPOCH =~ ^[0-9]+$ ]] || { echo "Invalid SOURCE_DATE_EPOCH" >&2; exit 1; }
umask 022
root=$(pwd -P)
cache=$(realpath -m "${CARGO_HOME:-$HOME/.cargo}")
target=$(realpath -m "${CARGO_TARGET_DIR:-build/cargo}")
export CARGO_TARGET_DIR="$target"
printf -v flags '%s\037' "--remap-path-prefix=$root=/usr/src/metapad" \
    "--remap-path-prefix=$cache=/usr/share/cargo" \
    "--remap-path-prefix=$target=/usr/src/metapad/target"
export CARGO_ENCODED_RUSTFLAGS=${flags%$'\037'}
cargo build --manifest-path app/Cargo.toml --release --locked
sh scripts/deb.sh
