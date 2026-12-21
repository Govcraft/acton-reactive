.PHONY: publish-all publish-test publish-macro publish-reactive publish-force prepare-release check-scheduler check-distributed

# Check if a directory has changes since the last commit or tag
has_changes = $(shell git diff --quiet HEAD -- $(1) || echo "changed")

# Cargo resolves versioned paths such as acton-executor in the packaged
# manifests. Verify the whole workspace without rewriting the source files.
prepare-release: check-scheduler check-distributed
	cargo package --workspace --locked --allow-dirty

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
	cargo run --locked -p acton-reactive --no-default-features --features distributed --example distributed_counter
	cargo run --locked -p acton-reactive --no-default-features --features ordered --example ordered_failover
	cargo run --locked -p acton-reactive --no-default-features --features crdt --example offline_counter

# Command to check, bump, and publish acton-test if there are changes
publish-test: check-scheduler check-distributed
	@if [ "$(call has_changes, acton_test)" = "changed" ]; then \
		echo "Changes detected in acton-test, publishing..."; \
		cd acton_test && cargo release beta --dependent-version upgrade --no-push --quiet; \
	else \
		echo "No changes in acton-test, skipping publish."; \
	fi

# Command to check, bump, and publish acton-macro if there are changes
publish-macro: publish-test
	@if [ "$(call has_changes, acton-macro)" = "changed" ]; then \
		echo "Changes detected in acton-macro, publishing..."; \
		cd acton-macro && cargo release beta --dependent-version upgrade --no-push --quiet --execute; \
	else \
		echo "No changes in acton-macro, skipping publish."; \
	fi

# Command to check, bump, and publish acton-reactive if there are changes
publish-reactive: publish-macro
	@if [ "$(call has_changes, acton-reactive)" = "changed" ]; then \
		echo "Changes detected in acton-reactive, publishing..."; \
		cd acton-reactive && cargo release beta --dependent-version upgrade --no-push --quiet --execute; \
	else \
		echo "No changes in acton-reactive, skipping publish."; \
	fi

# Command to publish all components in the correct order
publish-all: publish-test publish-macro publish-reactive

# Command to force publish all components regardless of changes
publish-force: prepare-release
	@echo "Force publishing all components..."; \
	cd acton_test && cargo release beta --dependent-version upgrade --no-push --quiet --execute; \
	cd ../acton-macro && cargo release beta --dependent-version upgrade --no-push --quiet --execute; \
	cd ../acton-reactive && cargo release beta --dependent-version upgrade --no-push --quiet --execute;
