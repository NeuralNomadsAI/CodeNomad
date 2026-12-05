# Winget release automation

CodeNomad publishes WinGet updates from the stable GitHub release pipelines. `.github/workflows/reusable-release.yml` calls `.github/workflows/update-winget.yml` after the Tauri release assets finish uploading. The stable Rune workflow calls the same relay after it publishes a release containing a release-signed Rune installer.

## Trigger

- Runs as a reusable workflow from the stable release pipeline, after `build-and-upload` completes.
- Resolves the target release by tag through the GitHub API, then exits early for draft or prerelease releases.
- Can also be run with `workflow_dispatch` by supplying the stable release tag and optionally the release id, `asset_name_template`, and `package_identifier`.
- Waits for the expected Windows installer because the release record can exist before all assets finish uploading.

## Required configuration

### Repository secret

- `WINGET_GITHUB_TOKEN`: GitHub token with write access to the configured fork (for example, a classic PAT with `public_repo` scope or a GitHub CLI OAuth token with `repo` scope).
  - The token owner must own the fork that submits to `microsoft/winget-pkgs`.
  - Komac-based submission cannot open the PR with a fine-grained token today.

### Repository variables

- `WINGET_PACKAGE_IDENTIFIER` (default fallback in workflow: `NeuralNomadsAI.CodeNomad`)
- `WINGET_FORK_OWNER` (default fallback in workflow: `pascalandr`)
- `WINGET_WINDOWS_ASSET_NAME_TEMPLATE` (default fallback in workflow: `CodeNomad-Tauri-windows-x64-{version}.exe`)
- `WINGET_RUNE_PACKAGE_IDENTIFIER` (default: `NeuralNomadsAI.CodeNomadRune`): the separate WinGet package for Rune. WinGet Releaser requires an initial version of that package in `microsoft/winget-pkgs`.
- `WINGET_ASSET_WAIT_TIMEOUT_SECONDS` (optional, default fallback: `900`)
- `WINGET_ASSET_POLL_INTERVAL_SECONDS` (optional, default fallback: `15`)

`{version}` is taken from the release tag after trimming `v` (Tauri) or `rune-v` (Rune). Both the Rune caller and manual `rune-v` releases use `CodeNomad-Rune-windows-x64-{version}-setup.exe` and the separate Rune package by default. Register the [Rune installer artifact configuration](../../.signpath/artifact-configurations/rune-windows-installer.xml) in SignPath before enabling `SIGNPATH_RELEASE_SIGNING`.

## Runtime flow

1. Resolve the target release by tag through the GitHub API, then derive the package version from the resolved release tag.
2. Poll the release API until exactly one uploaded asset matches the selected installer template.
3. Download the matched asset and compute its SHA-256. For Rune, a Windows job checks the same bytes and a trusted release Authenticode signature, including on manual runs.
4. Verify the token owner matches `WINGET_FORK_OWNER`, that `${WINGET_FORK_OWNER}/winget-pkgs` is a fork of `microsoft/winget-pkgs`, and that the token can create and delete a temporary branch.
5. Invoke `vedantmgoyal9/winget-releaser@v2`, which uses Komac to update the selected WinGet package and open the PR.

## Notes

- The workflow does not depend on a persistent local `winget-pkgs` clone.
- Tauri's direct `.exe` payload is an `nsis` installer. Rune's direct `.exe` payload is a per-user installer with a `--silent` switch; its WinGet manifest uses `exe` and declares that switch.
- When Windows release signing is enabled (`CODE_SIGNING.md`), the release asset is already the Authenticode-signed installer when this workflow runs, so the hash submitted to Winget is that of the signed file.
- If a maintainer publishes a release outside the standard release workflow, they should manually run `Update Winget` for that stable tag.
