# Agent instructions

The repository is https://github.com/NanJishen/jshot. Before planning feature or UX work, read [DESIGN.md](DESIGN.md) for the product design and the current interaction decisions, and update it when agreed interactions change.

Routine validation must leave the user's desktop usable: prefer unit and offscreen checks (`cargo test --locked`). Never launch cursor/focus-driving smoke, theme, stroke replay, preview, or showcase scripts on the user's desktop unless they have explicitly made it available for that run. An instruction to test or validate alone does not make the desktop available. These scripts can require exclusive pointer ownership throughout execution, not just startup; do not automatically retry if the user moves the mouse. Keep real input, focus, clipboard, and presentation qualification separate from offscreen results.

## Releasing

Releases are built by `.github/workflows/release.yml` when a `vX.Y.Z` tag is pushed. To release: bump the version in `Cargo.toml`, `Cargo.lock` (the `jshot` package), `assets/jshot.rc` (`FILEVERSION`, `PRODUCTVERSION`, `FileVersion`, `ProductVersion`) and `assets/jshot.manifest`; add a `## [X.Y.Z]` section to `CHANGELOG.md` (it becomes the release notes); run `cargo test --locked` (the `the_version_is_the_same_everywhere` test fails if any of them disagree); commit, then `git tag vX.Y.Z && git push origin main vX.Y.Z`. The workflow tests, runs `tools/Package.ps1` (which enforces the size budget) and publishes the ZIP and its SHA-256. A tag with a suffix such as `v1.2.0-rc1` is published as a pre-release.

