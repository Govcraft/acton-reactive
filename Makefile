.PHONY: publish-all publish-test publish-macro publish-reactive publish-force prepare-release check-scheduler

# Check if a directory has changes since the last commit or tag
has_changes = $(shell git diff --quiet HEAD -- $(1) || echo "changed")

# Cargo resolves versioned paths such as acton-executor in the packaged
# manifests. Verify the whole workspace without rewriting the source files.
prepare-release: check-scheduler
	cargo package --workspace --locked --allow-dirty

# Both release paths must exercise the native scheduler without a host runtime.
# The dependency check excludes test-only Tokio and Embassy integrations.
check-scheduler:
	@deps="$$(cargo tree --color never --locked --no-default-features -p acton-core -p acton-executor --edges normal,build --prefix none --format '{p}')" || exit 1; \
	if printf '%s\n' "$$deps" | grep -E '^(tokio|embassy-executor|embassy-futures|futures-executor|async-std|smol) '; then \
		echo "Standalone actor execution pulled in an external runtime." >&2; \
		exit 1; \
	fi
	cargo nextest run --locked -p acton-executor --no-default-features --test scheduler
	cargo nextest run --locked -p acton-core --no-default-features --test standalone
	cargo run --locked -p acton-core --no-default-features --example standalone

# Command to check, bump, and publish acton-test if there are changes
publish-test: check-scheduler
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
