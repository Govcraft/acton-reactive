.PHONY: prepare-release package-release check-scheduler check-distributed check-edge check-esp32c6 emulate-esp32c6
.PHONY: check-wasi check-web starburst regrowth noctiluca docs-demos
.PHONY: publish-all publish-test publish-macro publish-reactive publish-force

# The default target only builds and verifies local release artifacts.
prepare-release: check-scheduler check-distributed check-edge package-release

# Cargo resolves versioned paths such as acton-executor in the packaged
# manifests. Compare the shipped skill with the checked-in sources.
package-release:
	cargo package --workspace --locked
	python3 scripts/package-skill.py

# Verify both native schedulers and a separate, single-dependency application.
check-scheduler:
	scripts/check-standalone.sh
	cargo nextest run --locked -p acton-executor --no-default-features --test scheduler
	cargo nextest run --locked -p acton-executor --features std --test hosted --test native_sync \
		--test single_thread --test turn
	cargo nextest run --locked -p acton-core --no-default-features --test standalone
	cargo nextest run --locked -p acton-reactive --test runtime_ownership_tests
	cargo run --locked -p acton-core --no-default-features --example standalone

# Verify the independent policies as well as the combined transport.
check-distributed:
	cargo nextest run --locked -p acton-consensus
	cargo clippy --locked -p acton-reactive --no-default-features --features ordered --all-targets -- -D warnings
	cargo clippy --locked -p acton-reactive --no-default-features --features crdt --all-targets -- -D warnings
	cargo clippy --locked -p acton-reactive --no-default-features --features fleet --all-targets -- -D warnings
	cargo clippy --locked -p acton-reactive --no-default-features --features wasm --all-targets -- -D warnings
	cargo nextest run --locked -p acton-reactive --no-default-features --features durable,portable,wasm \
		--lib --test distributed_tests --test device_gateway_tests --test device_client_tests --test device_durable_tests \
		--test durable_tests --test merge_tests \
		--test transaction_tests --test fleet_tests --test wasm_tests
	cargo nextest run --locked -p acton-reactive --no-default-features --features distributed --example distributed_counter
	cargo run --locked -p acton-reactive --no-default-features --features distributed --example distributed_counter
	cargo run --locked -p acton-reactive --no-default-features --features ordered --example ordered_failover
	cargo run --locked -p acton-reactive --no-default-features --features crdt --example offline_counter
	cargo run --locked -p acton-reactive --no-default-features --features wasm --example mobile_counter

# Requires the wasm32-wasip1 target and wasmtime, or another runtime named
# by WASI_RUNNER. The target has no threads, so one caller drives everything.
check-wasi: export CARGO_TARGET_WASM32_WASIP1_RUNNER ?= $(or $(WASI_RUNNER),wasmtime)
check-wasi:
	cargo clippy --locked -p acton-executor --features std --lib --target wasm32-wasip1 -- -D warnings
	cargo clippy --locked -p acton-reactive --features portable --lib --target wasm32-wasip1 -- -D warnings
	cargo test --locked -p acton-executor --features std --target wasm32-wasip1 --test single_thread
	cargo test --locked -p acton_test --target wasm32-wasip1 --test harness -- returns_a_result owns_the_calling_thread
	scripts/check-wasi.sh

# Requires the wasm32-unknown-unknown target, Node and wasm-pack. The tests
# run in Node, whose event loop takes the place of a browser page.
check-web:
	cargo nextest run --locked -p acton-web
	cargo clippy --locked -p acton-web --all-targets --target wasm32-unknown-unknown -- -D warnings
	cargo clippy --locked -p acton-reactive --no-default-features --features web --lib \
		--target wasm32-unknown-unknown -- -D warnings
	wasm-pack test --node acton-web
	cargo fmt --manifest-path demos/starburst/Cargo.toml -- --check
	cargo clippy --locked --manifest-path demos/starburst/Cargo.toml --all-targets -- -D warnings
	cargo clippy --locked --manifest-path demos/starburst/Cargo.toml --lib \
		--target wasm32-unknown-unknown -- -D warnings
	cargo nextest run --locked --manifest-path demos/starburst/Cargo.toml
	cargo fmt --manifest-path demos/regrowth/Cargo.toml -- --check
	cargo clippy --locked --manifest-path demos/regrowth/Cargo.toml --all-targets -- -D warnings
	cargo clippy --locked --manifest-path demos/regrowth/Cargo.toml --lib \
		--target wasm32-unknown-unknown -- -D warnings
	cargo nextest run --locked --manifest-path demos/regrowth/Cargo.toml
	cargo fmt --manifest-path demos/noctiluca/Cargo.toml -- --check
	cargo clippy --locked --manifest-path demos/noctiluca/Cargo.toml --all-targets -- -D warnings
	cargo clippy --locked --manifest-path demos/noctiluca/Cargo.toml --lib \
		--target wasm32-unknown-unknown -- -D warnings
	cargo nextest run --locked --manifest-path demos/noctiluca/Cargo.toml

# Builds the sky of stars and serves it to this machine only. Requires
# the wasm32-unknown-unknown target, wasm-pack and Python 3.
starburst:
	wasm-pack build demos/starburst --target web --release --no-pack --out-dir web/pkg -- --locked
	@echo "The sky is at http://localhost:8787. Ctrl-C stops the server."
	python3 -m http.server 8787 --bind 127.0.0.1 --directory demos/starburst/web

# Builds the three tissues and serves them to this machine only. Requires
# the same tools as the sky.
regrowth:
	wasm-pack build demos/regrowth --target web --release --no-pack --out-dir web/pkg -- --locked
	@echo "The tissues are at http://localhost:8789. Ctrl-C stops the server."
	python3 -m http.server 8789 --bind 127.0.0.1 --directory demos/regrowth/web

# Builds the glowing sea and serves it to this machine only. Requires the
# same tools as the sky.
noctiluca:
	wasm-pack build demos/noctiluca --target web --release --no-pack --out-dir web/pkg -- --locked
	@echo "The sea is at http://localhost:8791. Ctrl-C stops the server."
	python3 -m http.server 8791 --bind 127.0.0.1 --directory demos/noctiluca/web

# Builds all demos into the docs site, which serves them under /demos.
# Requires the same tools as the sky.
docs-demos:
	python3 -B acton-docs-site/scripts/build-demos.py

# Host-only checks never access a serial port or Wi-Fi credentials.
check-edge:
	cargo nextest run --locked -p acton-core --no-default-features --features secure-link
	cargo fmt --manifest-path devices/monitor/Cargo.toml --all -- --check
	cargo fmt --manifest-path devices/monitor/firmware/Cargo.toml -- --check
	cargo clippy --manifest-path devices/monitor/Cargo.toml --locked --workspace --all-targets -- -D warnings
	cargo nextest run --manifest-path devices/monitor/Cargo.toml --locked --workspace

# Requires the riscv32imac-unknown-none-elf target. Never flashes hardware.
check-esp32c6:
	RUSTFLAGS="$(RUSTFLAGS) -C link-arg=-Tlinkall.x" cargo clippy --manifest-path devices/monitor/firmware/Cargo.toml \
		--locked --release --target riscv32imac-unknown-none-elf --no-default-features --features esp32c6 -- -D warnings
	RUSTFLAGS="$(RUSTFLAGS) -C link-arg=-Tlinkall.x" cargo build --manifest-path devices/monitor/firmware/Cargo.toml \
		--locked --release --target riscv32imac-unknown-none-elf --no-default-features --features esp32c6

# Boot the release firmware with Espressif's virtual Wi-Fi access point.
emulate-esp32c6: check-esp32c6
	cargo build --manifest-path devices/monitor/Cargo.toml --locked -p monitor-host
	python3 -B devices/monitor/emulate.py

# Local Cargo publishing targets use local credentials. For trusted publishing
# from a release tag, see RELEASING.md and .github/workflows/publish.yml.
publish-all publish-force: prepare-release
	cargo publish --workspace --locked

# Keep the historical test target a preview, including its new scheduler.
publish-test: prepare-release
	cargo publish --dry-run --locked -p acton-executor -p acton_test_macro -p acton_test

publish-macro: prepare-release
	cargo publish --locked -p acton-macro

publish-reactive: prepare-release
	cargo publish --locked -p acton-reactive
