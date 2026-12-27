# Quality investigations

Find the affected decision in the [transition map](TRANSITIONS.md) and its owner in the [architecture map](architecture.md). Compare the code, callers and relevant dependency pins with the last revision that exercised the same case.

## What belongs in a guide?

Ask what a maintainer could get wrong after reading the local code. Keep the
answer where that decision is made.

| Finding | Where it belongs |
|---|---|
| Two components appear to own the same state | Name the owner, the evidence it accepts and what the other component may change in the area guide. |
| Several failures share a cause | Explain the principle once. Link one representative case and the opposite order. Keep a local exception when it changes the safe action. |
| A value, call sequence or UI layout changes often | Link the implementation or fixture. Spell out a threshold when crossing it changes the decision. |
| A run exposed a defect | Keep versions, commands, captures and results with the change. Retain the reproducible condition and expected outcome in the test. |

For example, [lost receipts](TRANSITIONS.md#what-actually-committed) share a
diagnostic question. Ordinary prompts and Direct replies have different
retry contracts. Keep each contract with its owner and link to it from the
comparison. Drop a repeated walkthrough when it adds no decision or evidence.

After moving code or changing scripts, run `bun run check:dev-docs` with the locked dependencies installed. It checks local Markdown file targets in `dev-docs/*.md`, literal repository paths to `.rs`, `.ts` and `.mjs` sources under `packages/`, `crates/` and `scripts/` outside `dist/`, and standalone inline `test:`, `build:` and `check:` script names. Review anchors, abbreviated paths and the actual behavior of the linked code separately.

Document new conventions where agents will find them: rules that apply everywhere belong in [AGENTS.md](../AGENTS.md); an area's contract belongs in that area's document, under **Agent conventions** when it fits nowhere else in the body (create the document and add it to [AREAS.md](AREAS.md) when none fits).

`AGENTS.md` is loaded into every conversation. Add a rule there only when breaking it causes harm in any area; everything else is read on demand from its document.

Documentation (`AGENTS.md`, `dev-docs/`, skills) describes the current state only. Keep no history: removed features and their names, former behavior ("formerly", "no longer", "replaced by"), PR/commit/date provenance, dated validation logs or abandoned designs; Git holds them. Code that reads older data is described as current behavior. Do not add sentences denying something ("X is not Y", "this does not prove…"); when one would counter a statement elsewhere, correct or delete that statement instead. Prohibitions that tell an agent what never to do remain instructions.

## Platform parity

Start with one observable result for the person or agent on Windows, macOS, Linux, Android, iOS and Web. Share the decision and its regression case. Keep device operations in adapters. A different gesture can achieve the same result.

Run the same case on the affected clients, including the opposite path. For example, open a project file externally: check the original on the project's computer, a separate copy on a paired device, and no copy on cancellation before download. Record the client separately from the server. An Ubuntu server paired with a Windows app exercises the Windows client.

In the PR, write `Platforms:` followed by the clients exercised and how (device, simulator or browser), then any code-only checks and untried clients. Group clients with the same evidence. For an OS or browser constraint, give the reason and the equivalent action. For missing behavior, start the companion change alongside this one and link its PR or issue with an owner and a case that proves the gap closed. Keep it open until that client passes.

The [platform review](../.github/workflows/platform-review.yml) flags changes to platform adapters, target conditions and unsupported paths for review. Review shared code too: a new caller can bypass an existing adapter.

## Check a change without compiling

These tools read the source only and answer in seconds. Run the ones that match the change before opening the pull request.

| Question | Tool |
|---|---|
| Is the format right? | `rustfmt +1.99.1 --edition 2024 --config skip_children=true --check <changed files>` and `git diff --check` |
| Did a file grow too large, or two domains start depending on each other? | `bun run check:structure` |
| Does every caller follow a changed signature? | `git grep -n <name>` on the branch merged with the current `dev`. Two branches can merge without a conflict and no longer compile together. |
| Is the code copied, unused or more complex? | `jscpd`, `cargo machete` and `scc`, with the commands [below](#choose-a-measurement); `rust-code-analysis-cli -m -p <file> -O json` for the complexity of each function |
| Did a changed `Cargo.toml` or `Cargo.lock` bring a vulnerable, withdrawn or duplicate crate? | `cargo +1.99.1 deny --locked check advisories bans sources` and `cargo +1.99.1 tree --locked -d`, at the root and with `--manifest-path packages/server-rs/Cargo.toml` (before `check`). Both print warnings on an unchanged `dev` (Git sources, duplicates): look for new ones. An older toolchain can fail with `no matching package named rune`. |

## Compile once before merging, when it is worth it

A line that does not compile stops every test of `dev` until it is found. The person who merges judges whether the change carries that risk. Some pointers, not rules:

- Worth a build: a signature, type, trait or enum variant used elsewhere; code inside a macro such as `json!`; a module moved or split; a dependency or feature changed; two ready pull requests in the same code, or a branch far behind `dev`.
- Rarely worth it: documentation, translations, a constant, a few lines using what the function already uses.
- Code limited to another operating system stays invisible to this build: read it more closely and watch its CI job.

When it is worth it, merge the ready pull requests together in a local checkout of the current `dev` and check once that they compile. One operating system is enough, and only the workspace they touch. Add `--features` when an optional feature changed.

```bash
cargo +1.99.1 check --locked --all-targets --keep-going --manifest-path packages/server-rs/Cargo.toml
cargo +1.99.1 check --locked --all-targets --keep-going --workspace
```

The [Rune workflow](../.github/workflows/rune-native.yml) then builds `dev` and runs its tests on Windows, macOS and Linux. The author of the change repairs what it breaks. Any other local build reproduces a bug, measures a cost or tries the application, once per attempt.

## File length

File size is a refactoring signal, never by itself a reason to refactor. When a change touches a source file over ~500 lines (target limit ~800) or a test file over ~1000, mention its path and approximate line count in your final response; keep new files under these thresholds unless there is a clear reason.

## What the structure check counts

From the repository root with the [pinned Bun](../CONTRIBUTING.md#prerequisites):

```sh
bun run check:structure
bun run check:structure --triangles
```

[`check-structure.mjs`](../scripts/check-structure.mjs) reads tracked and non-ignored untracked sources, excluding `vendor/`. It compares source and test sizes, reciprocal pairs and Missions global keys with the [baseline](../scripts/structure-baseline.json). It classifies Rust test modules using paths and module declarations, including `#[cfg(test)]`. `--update` tightens the baseline after a successful check; review that diff separately.

For `packages/rune-app/src` and `packages/server-rs/src`, a domain is a top-level module. The extractor follows explicit production `crate::` references. A reciprocal pair has edges in both directions. A triangle has three distinct domains, for example `a → b → c → a`. The optional report prints one file per edge in that order. Start at those files, then follow all the callers of the symbol before moving it. A single import can participate in several triangles.

Both counts describe the source references visible to this extractor. Re-exports, macros, target-specific compilation, references through a crate root and longer paths require separate inspection. When cutting a cycle, check which module owns the decision and which one performs the effect. Moving the import behind a re-export can change the count while leaving the dependency intact.

## Choose a measurement

These are optional, local investigations. Compare the same paths, feature sets and tool versions on both revisions. The root Cargo workspace excludes `packages/server-rs`, so inspect both dependency trees.

| Question | Starting point | What to verify |
|---|---|---|
| Where did size or complexity grow? | `scc --by-file --include-ext rs,ts packages/rune-app/src packages/server-rs/src crates/codenomad-client/src crates/rune-theme-codenomad/src crates/codenomad-desktop-webview/page` | Separate production code, embedded tests, fixtures and generated files. Follow the branching decisions in the largest changes. |
| Which code might be duplicated? | `jscpd --min-lines 25 --min-tokens 180 --format rust,typescript --reporters json --output target/duplicates packages/rune-app/src packages/server-rs/src crates/codenomad-client/src crates/rune-theme-codenomad/src crates/codenomad-desktop-webview/page` | Compare the matched fragments, their inputs and failure handling. Check for test helpers and generated bindings. Report counts with the thresholds; shorter matches are filtered out. |
| Can a dependency go? | `cargo machete`, `cargo tree --locked -d`, `cargo tree --locked --manifest-path packages/server-rs/Cargo.toml -d` | Check `cargo tree -i name@version` against the relevant manifest, platform features, build scripts and macro use. Several versions can serve distinct targets. |
| Can a function go? | Start with the [Clippy invocations](../CONTRIBUTING.md#3-validate-your-changes) and reference search. For a focused pass add `-W dead_code -W unreachable_pub -W clippy::complexity -W clippy::perf` to the lint flags. | Check public consumers, re-exports, bindings and platform-specific callers. `cargo llvm-cov` shows which paths a workload executed. A cold path may still protect recovery or migration. |
| Did runtime cost change? | [Rune qualification](../scripts/rune/QUALIFICATION.md) for latency, `samply` for CPU samples, `cargo bloat --release` for native code size on a supported target. | Keep binary size, resident memory and interaction latency separate. Record the executable, provider, workload, cold/warm state and observed endpoint. |

For latency, follow the same marker from provider emission through native events, server relay and client rendering. Verify delivery counts before comparing percentiles. The CPU probe ends at the painted buffer; GPU submission and presentation have different boundaries. Use the same input sequence and load for CodeNomad and the OpenCode TUI. Check memory again after the application returns to idle.
