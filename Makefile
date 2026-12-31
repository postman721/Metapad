# SPDX-License-Identifier: GPL-2.0-only
PREFIX ?= /usr/local
APP := --manifest-path app/Cargo.toml
CARGO_TARGET_DIR ?= build/cargo
export CARGO_TARGET_DIR
BINARY := $(CARGO_TARGET_DIR)/release/metapad
NIGHTLY ?= rustup run nightly
FUZZ_RUNS ?= 100000

.PHONY: all rust run install deb check fmt test clippy validate-rust-core validate-rust-fuzz
.PHONY: validate-rust-memory validate-rust clean
all: rust
rust:
	cargo build $(APP) --release --locked
run: rust
	"$(BINARY)" $(ARGS)
install: rust
	sh scripts/install.sh "$(DESTDIR)$(PREFIX)"
deb:
	bash scripts/release.sh
fmt:
	cargo fmt --all --check
	cargo fmt --manifest-path fuzz/Cargo.toml --check
test:
	cargo test --locked --release --workspace
clippy:
	cargo clippy --locked --release --workspace --all-targets -- \
	    -D warnings -D clippy::undocumented_unsafe_blocks
check: fmt clippy test rust
	"$(BINARY)" --version
	"$(BINARY)" --list-themes
validate-rust-core: check
validate-rust: check validate-rust-memory validate-rust-fuzz
MEMCHECK = valgrind --error-exitcode=77 --leak-check=full --errors-for-leak-kinds=definite,indirect
.PHONY: validate-font-memory validate-pdf-memory
validate-font-memory:
	cargo test $(APP) --locked --bin metapad --config 'target."cfg(unix)".runner="$(MEMCHECK)"' -- \
	    --exact viewport::tests::releases_displaced_paragraphs --test-threads=1
validate-pdf-memory: rust
	sh scripts/check-pdf-memory.sh
validate-rust-memory:
	mkdir -p build/validation
	rustc --edition=2024 --test -D warnings -g rust/lib.rs -o build/validation/unit
	$(MEMCHECK) build/validation/unit --test-threads=1
	$(NIGHTLY) cargo miri test --locked --lib
	$(NIGHTLY) cargo llvm-cov --locked --lib --fail-under-lines 90
validate-rust-fuzz:
	mkdir -p build/validation/artifacts build/validation/corpus
	cargo clippy --locked --manifest-path fuzz/Cargo.toml --all-targets -- \
	    -D warnings -D clippy::undocumented_unsafe_blocks
	printf '🌿é\034🌿é' > build/validation/corpus/unicode
	$(NIGHTLY) cargo fuzz run --target-dir build/fuzz --sanitizer address document \
	    build/validation/corpus -- -runs=$(FUZZ_RUNS) -seed=5000 -max_len=4096 \
	    -artifact_prefix=build/validation/artifacts/
clean:
	rm -rf build dist

# Separate processes give each probe a fresh resident-memory high-water mark.
.PHONY: perf
perf:
	@set -e; for probe in navigation_and_counts unicode layout paste_and_search long_caret; do \
	    cargo test $(APP) --release --locked "viewport::performance::$$probe" -- \
	        --exact --ignored --nocapture --test-threads=1; \
	done

.PHONY: source verify-deb
source:
	bash scripts/source.sh
verify-deb: source
	bash scripts/reproduce.sh
