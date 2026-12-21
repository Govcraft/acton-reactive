.PHONY: prepare-release package-release check-scheduler check-distributed
.PHONY: publish-all publish-test publish-macro publish-reactive publish-force

# The default target only builds and verifies local release artifacts.
prepare-release: check-scheduler check-distributed package-release

# Cargo resolves versioned paths such as acton-executor in the packaged
# manifests. Compare the shipped skill with the checked-in sources.
package-release:
	cargo package --workspace --locked
	python3 scripts/package-skill.py

# Verify both native schedulers and a separate, single-dependency application.
check-scheduler:
	scripts/check-standalone.sh
	cargo nextest run --locked -p acton-executor --no-default-features --test scheduler
	cargo nextest run --locked -p acton-executor --features std --test hosted --test native_sync
	cargo nextest run --locked -p acton-core --no-default-features --test standalone
	cargo nextest run --locked -p acton-reactive --test runtime_ownership_tests
	cargo run --locked -p acton-core --no-default-features --example standalone

# Verify the independent policies as well as the combined transport.
check-distributed:
	cargo nextest run --locked -p acton-consensus
	cargo clippy --locked -p acton-reactive --no-default-features --features ordered --all-targets -- -D warnings
	cargo clippy --locked -p acton-reactive --no-default-features --features crdt --all-targets -- -D warnings
	cargo nextest run --locked -p acton-reactive --no-default-features --features durable,portable \
		--lib --test distributed_tests --test device_gateway_tests --test durable_tests --test merge_tests
	cargo nextest run --locked -p acton-reactive --no-default-features --features distributed --example distributed_counter
	cargo run --locked -p acton-reactive --no-default-features --features distributed --example distributed_counter
	cargo run --locked -p acton-reactive --no-default-features --features ordered --example ordered_failover
	cargo run --locked -p acton-reactive --no-default-features --features crdt --example offline_counter

# Publish the verified workspace versions in dependency order. These targets
# are explicit so preparing a release never changes versions or uploads crates.
publish-all publish-force: prepare-release
	cargo publish --workspace --locked

# Keep the historical test target a preview, including its new scheduler.
publish-test: prepare-release
	cargo publish --dry-run --locked -p acton-executor -p acton_test_macro -p acton_test

publish-macro: prepare-release
	cargo publish --locked -p acton-macro

publish-reactive: prepare-release
	cargo publish --locked -p acton-reactive
