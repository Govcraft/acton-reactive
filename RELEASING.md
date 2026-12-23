# Releasing Acton

The ten workspace crates share a version and a source commit. The
[Publish workflow](.github/workflows/publish.yml) runs on manual dispatch
with the matching `acton-reactive-v<version>` tag. Pushing a branch or a
tag by itself does not upload a crate.

## Check the release locally

Start from a clean checkout. Update the changelog, migration guide,
skill and examples together with the workspace version. Run the
[Criterion comparison](scripts/criterion/README.md) on an idle machine.
Use a separate output directory for each set of worker counts. The
target against v10 is at least 10% less median time per case and no
slower pairs.

Use a separate Cargo target directory for each candidate commit. When
two commits share a version, Cargo can reuse the first commit's unpacked
sources while verifying dependencies from its temporary workspace registry.
The following commands keep those sources separate without clearing any
other build caches.

```sh
export CARGO_TARGET_DIR="$PWD/target/release-checks/$(git rev-parse HEAD)"
cargo fmt --all -- --check
cargo clippy --workspace --locked --all-features --all-targets -- -D warnings
cargo nextest run --workspace --locked --all-features --run-ignored all
cargo test --doc --workspace --locked --all-features
make prepare-release
cargo publish --workspace --locked --dry-run
```

`make prepare-release` verifies standalone scheduling, distributed
operation, the monitor host and all Cargo packages. It also compares
the skill inside the main crate with the source files and produces
`package/acton-reactive-<version>.skill` under Cargo's target directory.
The [Rust workflow](.github/workflows/rust.yml) also checks
Windows, bare-metal targets and emulated devices.

## Publish the checked commit

1. Push the release commit to `main` and check the Rust and documentation
   workflows. Create a signed annotated tag for each package on that
   commit with `git tag -s <package>-v<version> -m "Release <package> v<version>"`.
   Use the Cargo package names, including `acton_test` and `acton_test_macro`.
   Verify the signatures and push the ten tags together.
2. Run **Publish** from the framework tag and select `workspace`. For
   example, the command below selects every crate for a fresh release.
   Cargo orders the uploads by dependency.
3. If some versions are already on crates.io, verify their source
   revision and select only the remaining names, separated by spaces.
   Publish prerequisites before selecting dependents. Never reuse a
   published version for different source code.
4. Verify the registry packages in a fresh consumer. Create the GitHub
   release on the framework tag, attach the matching `.skill` and benchmark
   results, and check the installation instructions and published docs.

```sh
version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["workspace"]["package"]["version"])')
gh workflow run publish.yml --ref "acton-reactive-v${version}" -f packages=workspace
```

## Adding a new crate

[Trusted publishing](https://crates.io/docs/trusted-publishing) is set up
per crate. For a new name, first publish its dependencies, then run
`cargo publish --locked -p <new-package>` with local credentials. In the
crate's settings, trust `Govcraft/acton-reactive`, set the workflow filename
to `publish.yml` and leave the environment blank. Resume **Publish** with
the remaining package names.

The verification job builds every archive without publishing privileges.
Only the upload job can exchange a GitHub identity for a temporary
crates.io token. It uses the same revision and skips the redundant build.
Keep long-lived registry tokens out of repository secrets.
