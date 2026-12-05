# Rune Switchover and Rollback Procedure

Branch topology, release gates, and rollback procedure for CodeNomad 2.0.0 (`codenomad-rune` and `codenomad-rs`) on `dev` and `main`, with the Tauri/Electron/Node codebase archived on `legacy`.

## Branch Topology

| Branch | Role |
|---|---|
| `main` | Stable Rune + `codenomad-rs` releases (`vX.Y.Z`) and public help site (`help-pages.yml`) |
| `dev` | Active Rust/Rune development; nightly and manual `vX.Y.Z-dev-*` prereleases (`dev-release.yml`) |
| `legacy` | Read-only archive of the 1.3.x Tauri/Electron/Node branch (`pre-rune-cutover-dev` snapshot) |

## Pre-Release Gates

Verify every gate before merging `dev` into `main`:

1. **Pre-release green on `dev`**: `dev-release.yml` publishes a complete `vX.Y.Z-dev-*` prerelease containing all 5 Rune Desktop packages, Android arm64 APK, unsigned iPhone `.ipa`, all 5 standalone `CodeNomad-Server-*` archives, `latest-rune.json`, and `latest-rune.json.sig`.
2. **CI green across hosts**: `rune-native.yml` (Windows, macOS, Linux), `rune-ios.yml`, and `pr-build.yml` (`tests-server-rs`, `tests-release-version`) pass on `dev`.
3. **Public help verified**: `node scripts/test-help.mjs` passes across all 10 locales, and `.github/workflows/help-pages.yml` publishes from `main`.
4. **Updater and shutdown continuity verified**: installed Rune desktop builds (`Preview` and `Stable` channels) and `codenomad-rs --upgrade` accept `vX.Y.Z` / `vX.Y.Z-dev-*` tags carrying `latest-rune.json` + `.sig`, and desktop shutdown returns `CODENOMAD_SHUTDOWN_STATUS:complete` with exit code `0` and zero residual processes.

## Cutover Sequence (1.3.0 to 2.0.0)

1. **Snapshot and archive `dev` into `legacy`**:
   ```sh
   git fetch origin --prune --tags
   git tag -a pre-rune-cutover-dev origin/dev -m "Snapshot of dev before Rune 2.0.0 cutover"
   git push origin pre-rune-cutover-dev
   git push origin origin/dev:refs/heads/legacy
   ```
2. **Promote `rust` into `dev` preserving history (no squash)**:
   - Verify `git log origin/rust..origin/dev` is empty.
   - Merge `origin/rust` into `dev` with a merge commit (`git merge --no-ff origin/rust`) and protect `legacy` against pushes and deletion.
3. **Update `dev` for 2.0.0 Rune-only workflows, version, and public help**:
   - Bump workspace version to `2.0.0` and point `release.yml`, `reusable-release.yml`, `dev-release.yml`, `reusable-rune-release.yml`, `rune-alpha-release.yml`, `rune-native.yml`, `rune-ios.yml`, and `pr-build.yml` at `dev`/`main` Rune-only builds.
   - Update `docs/help/` across all 10 locales (`downloads.json`, `download.md`, `remote-access.md`, `voice.md`, `security.md`, `desktop.md`, `browser-sidecars.md`) and help scripts to publish Rune Desktop, Android, and standalone `CodeNomad-Server-*` downloads.
4. **Post-cutover verification**:
   - Trigger one manual `dev-release.yml` run on `dev` and verify every uploaded asset, updater manifest signature, and clean in-app update check on Windows, macOS, and Linux.

## Rollback Procedure

If a blocking regression appears after cutover:

1. **Freeze releases**: cancel any in-progress `release.yml` or `dev-release.yml` run.
2. **Restore `dev` to `pre-rune-cutover-dev`**:
   ```sh
   git fetch origin --tags
   git push --force-with-lease origin pre-rune-cutover-dev:refs/heads/dev
   ```
   *(If branch protection blocks force-push on `dev`, revert the cutover merge commit via a standard PR so `dev` matches `pre-rune-cutover-dev` identically.)*
3. **Verify recovery**:
   - Confirm `git diff pre-rune-cutover-dev origin/dev` is empty.
   - Because `main` and `help-pages.yml` advance only on explicit release PR merges, stable releases and the public download site remain on the previous `main` commit unless a release PR was merged; in that case, publish a hotfix from `legacy` or revert the release PR on `main`.
