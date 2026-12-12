# release
A release is made by CI from a push to `main`, never by hand. Only when the user says.

## The version
`Cargo.toml`'s `version` is the one source. Between releases each change adds its lines under `## Unreleased` at the top of `CHANGELOG.md` (made when missing; sections as step 3), and `version` stays the previous release's. Semver: major when a project must change its files or its code (the public surface: `docs/internal/library.md`), minor for something new, patch for a fix.

The places that repeat it are `VERSION_PLACES` in `src/release.rs`; its tests (`cargo test --release`) fail on any place that differs from `Cargo.toml`, on a version tag (`v` and three numbers, or a `tag` key's value) in any other tracked file but `CHANGELOG.md` and the lock files, on a top entry of `CHANGELOG.md` that is neither `## Unreleased` above `## <version> (<date>)` nor that entry itself, and on released headings not each a version once, newest first.

## Steps
1. Bump `version` in `Cargo.toml`; `cargo build --release` updates `Cargo.lock`, `cargo build --release --manifest-path example/Cargo.toml --target-dir target` updates `example/Cargo.lock`.
2. Write the new version in every other place of `VERSION_PLACES`.
3. Turn `## Unreleased` into `## X.Y.Z (YYYY-MM-DD)`, today's date, above the previous entries. The entry says, in sections **New**, **Changed**, **What a project must change**: what is new, what a caller sees differently, what a project must change ("Nothing" when nothing).
4. Run the checks of `AGENTS.md` (Run and test): tests, clippy (root and `example/`: CI fails on either), the example's build with `--locked`, `electron format --check` in the root and in `example/`.
5. Commit and push to `main`.

## What CI does
The job `release` of `.github/workflows/test.yml` runs after the tests pass, on a push to `main` only. When `CHANGELOG.md`'s top entry is `## <version> (` and the tag `v<version>` does not exist, it creates that tag on the pushed commit and publishes the GitHub release titled `<version>`, its notes the entry's body; otherwise it does nothing, so a push again releases nothing twice. Only this job may write to the repo (`contents: write`).

The notes are printed by `.github/changelog-entry.sh <version>` (from the root): the lines after the entry's heading up to the next `## `, without the blank lines at its end. Run it before pushing to read the notes as they will be published.

Never create a tag or a release by hand: a tag that exists stops CI from releasing that version.
