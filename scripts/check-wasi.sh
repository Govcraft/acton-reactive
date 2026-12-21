#!/bin/sh
# Run from the workspace root. Build the example users copy for a WebAssembly
# target without threads and run it in a WASI runtime. The target has no
# worker pool and no timer thread, so the caller of block_on does all the work.
#
# Requires the wasm32-wasip1 target. Set WASI_RUNNER to use a runtime other
# than wasmtime.
set -eu

target=wasm32-wasip1
root=$(pwd -P)
app=$(mktemp -d "${TMPDIR:-/tmp}/acton-wasi.XXXXXXXX")
trap 'rm -rf -- "$app"' EXIT
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
export CARGO_TARGET_WASM32_WASIP1_RUNNER="${WASI_RUNNER:-wasmtime}"
cargo init --quiet --bin --edition 2021 --name acton-wasi --vcs none "$app"
cp "$root/Cargo.lock" "$app/Cargo.lock"
cp "$root/acton-reactive/examples/standalone_managed/main.rs" "$app/src/main.rs"
cargo add --quiet --manifest-path "$app/Cargo.toml" \
    --path "$root/acton-reactive" --no-default-features

# The example asserts its own result and exits nonzero on a trap. Also
# require its last line, so a runner that skips the module cannot pass.
run() {
    output=$(cargo run --locked --manifest-path "$app/Cargo.toml" --target "$target" "$@")
    printf '%s\n' "$output"
    if ! printf '%s\n' "$output" | grep -q '^Acton OK: supervised sensor peaked at 34 C'; then
        echo "The WASI example did not report its result." >&2
        exit 1
    fi
}

run
run --features acton-reactive/default,acton-reactive/portable
