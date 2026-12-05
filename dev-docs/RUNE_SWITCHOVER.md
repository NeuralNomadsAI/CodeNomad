# Rune Switchover and Rollback Procedure

Operational procedure for promoting the native Rune client (`codenomad-rune`) and Rust server (`codenomad-rs`) from `rust` to `dev` while archiving the Tauri/Electron/Node codebase on `legacy`, with a deterministic rollback path.

## Branch Topology

| Branch | Phase 1 (Coexistence) | Phase 2 (Rune-only) |
|---|---|---|
| `main` | Stable releases (`vX.Y.Z`) and public help site (`help-pages.yml`) | Stable Rune + `codenomad-rs` releases and Rune-only public help site |
| `dev` | Active Rust/Rune development (promoted from `rust`); unified `vX.Y.Z-dev-*` prereleases | Active Rust/Rune development; Rune + `codenomad-rs` prereleases |
| `legacy` | Archived Tauri/Electron/Node codebase; supplies legacy desktop + npm builds during coexistence | Read-only archive |

## Pre-Cutover Gates

Verify every gate before executing Phase 1:

1. **Unified release green**: the latest unified coexistence release on `main` (and unified `vX.Y.Z-dev-*` prerelease on `dev`) completes with all expected Tauri, Electron, Rune Desktop, Android APK, and standalone `CodeNomad-Server-*` assets uploaded, plus signed `latest.json`, `latest-rune.json`, and `latest-rune.json.sig`.
2. **Public help verified**: `node scripts/test-help.mjs` passes across all 10 locales, and `.github/workflows/help-pages.yml` publishes from `main`.
3. **Rust workspace clean**: `cargo check --workspace --all-targets` and `cargo check --manifest-path packages/server-rs/Cargo.toml --all-targets` compile with zero Rust compiler warnings, and test suites pass.
4. **Updater continuity verified**: installed Rune desktop builds (`Preview` and `Alpha` channels) and `codenomad-rs --upgrade` accept unified tags carrying `latest-rune.json` + `.sig`.

## Phase 1: Coexistence Branch Cutover

Execute only after the coexistence release on `main` is published and verified:

1. **Snapshot and archive `dev` into `legacy`**:
   ```sh
   git fetch origin main dev rust
   git tag -a pre-rune-cutover-dev origin/dev -m "Snapshot of dev before Rune cutover"
   git push origin pre-rune-cutover-dev
   git push origin origin/dev:refs/heads/legacy
   ```
2. **Promote `rust` to `dev`**:
   - Ensure `rust` contains every release workflow and coexistence help change present on `dev`.
   - Update `dev` to `origin/rust` (fast-forward or merge commit preserving `rust` as the tree) and protect `legacy` against accidental force-pushes.
3. **Point coexistence workflows at `legacy` for Tauri/Electron/npm**:
   - In `.github/workflows/release.yml` and `.github/workflows/dev-release.yml`, build Tauri, Electron, and the legacy npm server package from `legacy` while building Rune Desktop, Android, and standalone `codenomad-rs` from `dev`/`main`.
   - Keep `.github/workflows/help-pages.yml` deploying only from `main` (with `github-pages` environment branch policy allowing `main` and `dev` for `workflow_run`).
4. **Post-cutover verification**:
   - Trigger one manual `dev-release.yml` run on the new `dev` and verify that the published `vX.Y.Z-dev-*` prerelease contains Tauri, Electron, Rune, Android, `CodeNomad-Server-*`, `latest.json`, `latest-rune.json`, and `latest-rune.json.sig`.
   - Verify a clean in-app update check on Windows, macOS, and Linux, and verify clean shutdown (`codenomad:shutdown` returns `CODENOMAD_SHUTDOWN_STATUS:complete` with exit code `0` and zero residual processes).

## Phase 2: Final Rune-Only Switchover

Execute once macOS notarization is green and coexistence is no longer required:

1. Rebase the Rune-only help and download pages (`docs/help/downloads.json`, `docs/help/*/download.md`, `scripts/resolve-help-release.mjs`, `scripts/build-help.mjs`) onto `dev`, keeping standalone `CodeNomad-Server-*` assets and 10-locale parity; verify with `node scripts/test-help.mjs`.
2. Retire the Tauri/Electron build jobs from `.github/workflows/release.yml` and `.github/workflows/dev-release.yml` so releases publish Rune Desktop, Mobile, and `codenomad-rs` only.
3. Mark `legacy` read-only and open the release PR from `dev` to `main`.

## Rollback Procedure

If a blocking regression appears after Phase 1 cutover:

1. **Freeze releases**: cancel any in-progress `release.yml` or `dev-release.yml` run.
2. **Restore `dev` to the pre-cutover snapshot**:
   ```sh
   git fetch origin --tags
   git push --force-with-lease origin pre-rune-cutover-dev:refs/heads/dev
   ```
   *(If branch protection blocks force-push on `dev`, revert the cutover merge commit on `dev` via a standard PR so `dev` matches `pre-rune-cutover-dev` identically.)*
3. **Verify recovery**:
   - Confirm `git diff pre-rune-cutover-dev origin/dev` is empty.
   - Run `dev-release.yml` on `dev` to confirm legacy + coexistence packaging succeeds cleanly.
   - Because `main` and `help-pages.yml` only advance on explicit release PR merges, the public download site and stable release remain unaffected unless a broken release was merged to `main`; in that case, publish a hotfix patch release from `legacy` or revert the release PR on `main`.
