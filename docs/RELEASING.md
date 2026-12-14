# Releasing

A single annotated tag on the verified `main` commit releases the workspace.
[Release](../.github/workflows/release.yml) verifies the tag and runs the
Rust checks. It publishes `tauri-ts-generator-derive` first, waits for the
registry index, publishes `tauri-ts-generator`, then creates a public GitHub
Release with generated notes. A tag matching `v*` triggers this process.

## Repository setup

The repository's Actions secret `CARGO_REGISTRY_TOKEN` must grant publishing
access to both crates. The release job also needs permission to write GitHub
releases. Keep registry credentials out of the checkout and command history.

## Prepare the release branch

1. Update the main package version in `Cargo.toml` and the changelog.
2. If the companion changed, bump its own version and the main crate's
   dependency on it. Only the main crate gets a tag.
3. Update and inspect `Cargo.lock`. Run the checks below. For a reproducible
   client test, follow [Checking a local build](../README.md#checking-a-local-build).
4. Commit the release changes, verify both packaged crates, then push the
   branch and merge after CI and review.

```sh
cargo check --workspace -j 2
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -j 2 -- -D warnings
cargo test --locked --workspace --all-targets -j 2 -- --test-threads=2
cargo test --locked --workspace --doc -j 2 -- --test-threads=2
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --locked --no-deps -j 2
```

Run the packaging check on the committed tree with a current stable Cargo.

```sh
cargo package --workspace --locked -j 2
```

The repository also has [cargo-release settings](../release.toml) for local
version bookkeeping. They disable local publishing and pushing. If using
cargo-release for preparation, use `--no-tag` during the version bumps and
create the tag after the merge.

## Publish the verified commit

Fetch the merged commit and confirm its CI run, version and tree before
creating the tag. Replace the example version with the release version.

```sh
git fetch origin main --tags
git show origin/main:Cargo.toml
git tag -a v2.2.0 origin/main -m "chore: Release tauri-ts-generator version 2.2.0"
git push origin refs/tags/v2.2.0
```

Follow the Release workflow to completion. Check that the GitHub Release is
public and that both [the main package](https://crates.io/crates/tauri-ts-generator)
and [the derive package](https://crates.io/crates/tauri-ts-generator-derive)
have the expected versions. A tag push alone does not confirm publication.

## Recovering from errors

- If a runner was unavailable, the registry index lagged or credentials needed
  renewal, fix the cause and rerun the failed jobs on the same tag.
- If publishing succeeded but the GitHub Release failed, verify the registry
  versions and retry that workflow. It recognizes already-published versions.
- If the contents need to change, fix forward on a new patch version. Keep
  published tags and crate versions immutable.
