# Bundled runtime maintenance

- `.node-version` exactly pins CI and Tauri's bundled Node. The shared OpenCode
  daemon never inherits the backend's `ELECTRON_RUN_AS_NODE`
  (`DAEMON_EXCLUDED_ENVIRONMENT`). A new application release delivers runtime
  changes to installed applications.
- `.npm-version` exactly pins Tauri's npm, independently of the Node archive,
  so fixes in npm's own dependency tree ship without waiting for a Node release
  that bundles them. `scripts/bundled-npm.cjs` downloads that registry
  package (the tarball carries npm's bundled dependencies and license) over HTTPS
  from `registry.npmjs.org`, requires the registry's canonical tarball URL and a
  matching sha512 `dist.integrity` from the same registry's metadata, and checks
  the extracted name, version, `bin/npm-cli.js` and every bundled dependency.
  Treat this as registry-byte integrity only.
  Extraction is the same system `tar` that unpacks POSIX Node archives
  (Windows' own `System32\tar.exe`, never a GNU tar from PATH); it refuses `..`
  members and strips a leading `/`, and the extracted tree is refused unless it holds
  only npm's `package/` directory of regular files and directories. Every entry,
  the `package/` root first, is checked with `lstat` and never followed, and a file
  with more than one hard link is refused: the archive's integrity covers its own
  bytes, so a linked root or file that would substitute host content, and every
  device, fails closed. `scripts/prepare-node-runtime.cjs` places
  it where `bundledNpm()` (`opencode-update/npm-runtime.ts`) looks: beside Tauri's
  Node as in the official archive (`node_modules/npm` on Windows,
  `lib/node_modules/npm` on POSIX). Before writing any resources it fails when
  that npm's `engines.node` rejects `.node-version`.
  `scripts/verify-bundled-node.cjs` checks the packaged npm version against the pin.
- npm scripts and their children receive temporary `npm` and `npx` commands tied
  to the selected npm package and Node runtime. Tauri's bundled `node` answers
  from PATH, even with `ELECTRON_RUN_AS_NODE=1`; an executable not named `node`
  also receives a temporary `node` command. Installation and native
  upgrade share these adapters, scope them to their child environment and clean
  them after completion; interrupted installers retain their adapters and prefix
  lock for safe manual recovery. The commands live in an
  installer directory inside the npm prefix (`.codenomad-npm-*` for direct npm,
  `.codenomad-upgrade-*` beside the native upgrade's npm shim), never the system
  temporary directory, which may be mounted noexec.
- On Windows, every server child process that may start a console program sets
  `windowsHide: true`; a call that must not (a browser launch, the standalone
  CLI's terminal, POSIX-only commands) carries a `console-window: <reason>`
  comment, and `child-process-windows-hide.test.ts` enforces both.
- The packaged-resources smoke (`scripts/smoke-packaged-resources.cjs`, run by
  the Tauri prebuild and the release Linux package checks) fails unless the
  bundled npm matches `.npm-version` and its `engines.node` accepts the Node
  version the server runtime reports; npm itself only warns.
- Dependabot covers every dependency of the Cargo workspace `packages/tauri-app`
  and of the npm workspaces (root lockfile), plus the Cloudflare deployment worker
  (`packages/cloudflare`, separate lockfile), against the default branch
  (`dev`). Keep `target-branch` omitted for npm and Cargo so security updates
  share the configuration. Each entry's `allow` rule uses `dependency-type: all`;
  Cargo includes transitive crates. Its minor/patch update types select version
  updates only while a job's limit permits them. Routine major migrations require an explicit maintainer decision.
  [`allow.update-types`](https://docs.github.com/en/code-security/reference/supply-chain-security/dependabot-options-reference#update-types-allow)
  filters version updates only: security fixes remain eligible for every package,
  including fixes requiring a major. Matching allow rules combine their permitted
  update types. Security PRs target the default branch (`dev`) as advisories arise.
  The explicit `tauri-security` (`tauri`, `tauri-*`, `wry`) and `fastify-security`
  (`fastify`, `@fastify/*`) families group related fixes at every SemVer level;
  unmatched dependencies receive individual PRs. These
  [security group rules](https://docs.github.com/en/code-security/how-tos/secure-your-supply-chain/secure-your-dependencies/configure-security-updates#grouping-dependabot-security-updates-into-a-single-pull-request)
  take priority over repository/organization blanket grouping for the configured
   Cargo workspace and root npm directory (`/`). Cloudflare's separate job groups
   only its related `wrangler`, `miniflare`, `workerd` and `@cloudflare/*` security
   updates; other worker fixes stay individual. Review related dependency versions
   together before merging.
- The npm roots follow actual installations: root workspaces and the separately
  installed Cloudflare release worker. The source plugin packaging manifest at
  `packages/server/src/opencode/session-pruning/package.json` is qualified with
  the plugin build: `build-session-pruning.mjs` bundles application dependencies
  from the root installation and externalizes the daemon's native SDK/Effect.
  Cargo's workspace covers its application and regression members; local vendor
  manifests and lockfiles remain under the vendored-patch qualification policy.
 - Routine version updates are off: each of the four Dependabot jobs sets
   `open-pull-requests-limit: 0`, so Dependabot opens security updates only,
   under GitHub's separate fixed security-update limit. Toolchain and other
   routine upgrades are maintainer-initiated. `allow` also filters security
   updates, so its all-dependency rules stay in place. Root workspaces and the
   Cloudflare worker have separate npm jobs. The version-update groups below
   apply again only if a job's limit is raised: routine minor/patch updates are
   grouped only by related toolchain: the Tauri family
  (`tauri`, `tauri-*`, `wry`, including the runtime regression fixture's
  `tests/windows-runner-refcount` requirements), the
   `@tauri-apps/*` packages and the OpenCode client/schema/plugin SDK family in
   the root lockfile. Other crate and npm proposals are individual. A parent
   update can also change its transitive dependencies, so every PR needs review.
   Routine groups explicitly apply to version updates; `allow.update-types`
   controls which versions are proposed. Every merge is manual.
 - An OpenCode SDK proposal also qualifies the independently installed source
   plugin manifest at `packages/server/src/opencode/session-pruning/package.json`
   and the native plugin's shared Effect contract. Keep the required pins aligned
   across those consumed contracts before merging.
- For a Tauri crate update, the maintainer reviews the Tauri, runtime, Wry, Tao
  and plugin release notes of every version crossed, re-qualifies the
  vendored crates (`packages/tauri-app/vendor/README.md`) and keeps
  `@tauri-apps/api` and the plugin JavaScript packages (`packages/ui/package.json`)
  on the crates' major/minor: the CLI's version check runs from
  `packages/tauri-app` and does not see them. Update the `@tauri-apps/*` packages
  together with the matching `tauri` crates so the packages never trail the
  crates' minor. The vendored Tao and updater are
  path patches, which Dependabot does not update;
  `packages/tauri-app/scripts/vendored-patches.test.mjs` fails a PR whose
  lockfile stops resolving them. Platform crates shared with Wry (`webview2-com`,
  `windows-core`, `webkit2gtk`, `gtk`) and with the dialog plugin (`rfd`) are
  direct dependencies on the versions Tauri and its plugins resolve; an update
  that moves them needs a manual manifest change.
- WebView2 (Evergreen runtime on Windows), WKWebView (macOS) and WebKitGTK
  (Linux) are system components updated by the operating system.
- GitHub Actions updates are maintainer-initiated; Dependabot proposes only
  security updates for them. Composite actions that follow their upstream
  `stable`/latest major stay on those supported references.
- **CI download caches.** PR Build Validation and SignPath Test Signing declare
  `cache-mode: read`: they restore caches and never write them. **Download
  Caches** (`.github/workflows/download-cache.yml`) runs from `dev` on pushes that
  change `package-lock.json` or `packages/tauri-app/Cargo.lock`, every Monday and
  Thursday and on manual dispatch. On each runner OS and architecture it seeds
  setup-node's npm cache, Cargo's registry index and `.crate` files, and the
  AppImage type2 runtime, and restores the Tauri bundler tools, which only the
  nightly Develop Pre-Release build saves. Each run restores within GitHub's
  7-day eviction of unused caches. Jobs restore through
  `.github/actions/download-cache` before the tool that downloads; on a miss the
  tool downloads as usual.
- Restored files are checked as fresh downloads are: `.crate` files that do not match
  `Cargo.lock` are deleted, so Cargo downloads and verifies them. The AppImage
  runtime (`LDAI_RUNTIME_FILE`) and the Tauri bundler's AppImage plugin come from
  releases updated in place: their caches are keyed by, and used only with, the
  SHA-256 GitHub publishes for the current asset. Tauri re-checks `NSIS.exe` and
  its plugin DLL by SHA-1; its AppRun and linuxdeploy carry no checksum, so the
  dev-only writers are their trust boundary.
- **Bundled Runtime Maintenance** runs daily (07:23 UTC, subject to GitHub's
  scheduling delays) and on manual dispatch, on the default branch only.
  It selects newer LTS releases within the pinned Node major only, and npm's
  latest published release. It never upgrades an installed application or OpenCode.
- Each update creates a version-specific **regular (non-draft) PR** changing one
  pin only: `.node-version` (branch `maintenance/node-<version>`) or
  `.npm-version` (`maintenance/npm-<version>`); review and merge are manual.
  GitHub creates the PR Build Validation runs of a pull request opened with
  `GITHUB_TOKEN` in an approval-required state: a maintainer with write access
  selects **Approve workflows to run** on the PR, or closes and reopens it with
  their own account. The proposal rereads the pin from the default branch and
  writes nothing when it changed; existing proposals, including closed ones, are
  left alone. A proposal branch without a pull request (a run that stopped after
  creating it) fails every later run with a message naming the branch until a
  maintainer opens its PR or deletes it; maintenance never overwrites,
  force-pushes or deletes it.
- An npm release is proposed only when its `engines.node` includes the runtime
  it would run under: `.node-version` (CI and Tauri). The npm proposal also
  requires that file unchanged on the default branch. Otherwise the job warns and
  names the rejected runtime; updating that runtime first unblocks the proposal. The proposal and job summary state that `engines.node`
  is npm's compatibility declaration only; behavioural validation requires the PR build
  and maintainer's checklist. Major
  npm releases are proposed too, because npm ships fixes on its current major
  only, but never adopted from the engines check: their title and body say
  "maintainer qualification needed", and the body lists the breaking-change,
  lifecycle-script and fixture checks to complete before merging (the PR build
  runs first installation with the bundled npm; install, upgrade and
  legacy-replacement fixtures against the packaged Tauri host run locally).
- The check audits the pinned npm CLI and its bundled dependencies, and the
  proposed npm when there is one, using an isolated temporary lockfile with
  installation scripts disabled, separately from the application's dependency
  audit. Advisories in the pinned npm are warnings; the npm proposal body
  summarizes both audits. A proposal needs its candidate's audit: when that audit
  cannot complete, the job warns and opens no npm proposal that run, while the
  Node check and the pinned audit proceed. The JSON reports are retained as one Actions artifact
  for seven days.
- Version lag and advisory counts need applicability review.
- Failed metadata requests and a failed pinned-npm audit fail the job; updates and advisories only emit
  warnings, a job summary and proposals, never an unrelated PR build gate.

Repository settings must allow GitHub Actions to create pull requests.
The audit job has read-only repository permissions. A separate trusted proposal
job requests `contents: write` and `pull-requests: write`; never add a personal
token or automatic approval.
Run `npm run check:runtime` locally for the same read-only assessment.

## Agent conventions

- Preserve all-package security coverage with `dependency-type: all`; restrict routine majors through `allow.update-types`. Never add package/version ignores that hide security fixes, blanket security groups or automatic merges. General-library majors and new ecosystems require a maintainer decision. Run `node --test .github/scripts/dependabot-policy.test.cjs` when editing the policy.
- Bundled runtime maintenance keeps `.node-version` and `.npm-version` exact. It proposes only same-major Node LTS upgrades and newer npm releases whose `engines.node` includes `.node-version`, each as a regular, non-draft PR changing that one pin, without automatic merge; a major npm proposal says "maintainer qualification needed" in its title and body. Never present `engines.node` as behavioural validation, adopt an npm major without qualification, bundle npm from another source than the verified `.npm-version` registry package, extract it with anything but the system `tar` plus the extracted-tree check, resolve `latest` at build time, skip the engines guard, auto-fix dependencies, merge or publish from the check, overwrite or delete a proposal branch, or report a failed audit as clean. Application runtime changes require reviewed builds/releases.
- Documents reference `.node-version` and `.npm-version` and never restate the pinned Node or bundled npm version: maintenance updates only those files.
- Only trusted `dev` runs write CI caches: a workflow triggered by pull requests or building a selectable ref declares `cache-mode: read` and restores through `.github/actions/download-cache`. Key each cache by what determines its content (locked package versions, the `Cargo.lock` hash, the published runtime digest). Never cache Cargo's `target/` or `registry/src`, give version-exact caches restore keys, or use a restored file that its tool does not verify without checking it first. Run `node --test .github/scripts/download-cache.test.cjs` when editing them.
- Documents never restate Tauri crate or CLI versions: they point to `packages/tauri-app/Cargo.toml`/`Cargo.lock` and the `@tauri-apps/*` entries of `packages/tauri-app/package.json` and `packages/ui/package.json`. Never merge a Tauri update whose vendored crates fail re-qualification or whose `@tauri-apps/*` packages trail the crates' minor.
