#!/bin/sh
# Run from the workspace root. Check downstream feature resolution separately
# from the workspace, where adapters can enable unrelated development features.
set -eu

check_graph() {
    graph=$(cargo tree --locked --color never --target all --edges normal,build \
        --prefix none --format '{p}' "$@")
    if printf '%s\n' "$graph" | grep -E '^(tokio|embassy|async-std|smol|async-executor|futures-executor)(-| )'; then
        echo "An external runtime entered the standalone dependency graph." >&2
        exit 1
    fi
}

check_graph -p acton-executor -p acton-core --no-default-features
check_graph -p acton-reactive -p acton_test --no-default-features
check_graph -p acton-reactive -p acton_test
check_graph -p acton-reactive -p acton_test -p acton-core -p acton-executor -p acton-consensus --all-features

# Offline updates use the merge protocol without the ordered replica engine.
merge_graph=$(cargo tree --locked --color never --target all --edges normal,build \
    --prefix none --format '{p}' -p acton-reactive --no-default-features --features crdt)
if printf '%s\n' "$merge_graph" | grep -E '^acton-consensus '; then
    echo "The CRDT-only dependency graph includes the ordered replica engine." >&2
    exit 1
fi

# Native placement must keep the WebAssembly interpreter optional.
fleet_graph=$(cargo tree --locked --color never --target all --edges normal,build \
    --prefix none --format '{p}' -p acton-reactive --no-default-features --features fleet)
if printf '%s\n' "$fleet_graph" | grep -E '^(wasmi|wasmparser|wat) '; then
    echo "The native placement dependency graph includes a Wasm engine." >&2
    exit 1
fi

# Compile the exact example users can copy into their own crate. No dev
# dependencies, implicit imports, or features from this workspace can help it.
root=$(pwd -P)
app=$(mktemp -d "${TMPDIR:-/tmp}/acton-standalone.XXXXXXXX")
trap 'rm -rf -- "$app"' EXIT
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
cargo init --quiet --bin --edition 2021 --name acton-standalone --vcs none "$app"
cp "$root/Cargo.lock" "$app/Cargo.lock"
cp "$root/acton-reactive/examples/standalone_managed/main.rs" "$app/src/main.rs"
cargo add --quiet --manifest-path "$app/Cargo.toml" \
    --path "$root/acton-reactive" --no-default-features
cargo run --locked --manifest-path "$app/Cargo.toml"
cargo run --locked --manifest-path "$app/Cargo.toml" --features acton-reactive/default
if rustc --print cfg | grep -qx unix; then
    check_graph --manifest-path "$app/Cargo.toml" \
        --features acton-reactive/default,acton-reactive/portable,acton-reactive/durable,acton-reactive/wasm,acton-reactive/ipc-messagepack
    cargo run --locked --manifest-path "$app/Cargo.toml" \
        --features acton-reactive/default,acton-reactive/portable,acton-reactive/durable,acton-reactive/wasm,acton-reactive/ipc-messagepack
fi
