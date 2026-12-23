---
id: TASK-2026-12-05-008
title: T8 — docs/codemap closure + stale annotation + plugin regression test
complexity: standard
track: implementation
slice: docs
status: done
assignee: developer
scr: SCR-2026-12-05-001
design: docs/features/model-picker/TECH_NOTES.md
origin: TASK-2026-12-05-007 (T7 complete)
depends_on: TASK-2026-12-05-003 (22eebbcab), 004 (90873a3bf), 006 (7b54f8fb0), 007 (T7 evidence)
created: 2026-12-05
---

# Source of truth

Read in full before starting:

1. `/Users/alexshapiro/starworld/CodeNomad/docs/scrs/SCR-2026-12-05-001-model-picker-capability-source-reconciliation.md`
2. `/Users/alexshapiro/starworld/CodeNomad/docs/features/model-picker/TECH_NOTES.md` (§3.1 impact surface, §3.2 T8, §4.2 test 5).
3. `/Users/alexshapiro/starworld/CodeNomad/docs/features/model-picker/UI_NOTES.md`
4. `/Users/alexshapiro/starworld/CodeNomad/codemap.yml` and parent `/Users/alexshapiro/starworld/codemap.yml`.
5. Stale TokenizinAgency records to annotate:
   - `/Users/alexshapiro/starworld/TokenizinAgency/tasks/done/TASK-2026-12-02-009-codenomad-agent-roster-fix.md`
   - `/Users/alexshapiro/starworld/TokenizinAgency/tasks/blocked/BLOCKER.md`
   - `/Users/alexshapiro/starworld/TokenizinAgency/tasks/discussions/DISCUSSION-001-comfyui-notion-webhook-necessity-and-best-fit-review.md`
6. Current source for the plugin regression test: `packages/server/src/opencode-plugin.ts:66-100` (`buildOpencodeConfigContent` merge+append).

# Scope

T8: documentation/codemap closure + stale annotation + plugin regression test. No production behavior changes.

## Docs/codemap
- Update CodeNomad `codemap.yml` `internals` (and/or parent codemap) to index the new T1-T6 files:
  - `packages/ui/src/lib/model-sync/capabilities.ts`
  - `packages/server/src/model-sync/providers/opencode.ts`
  - `packages/server/src/server/routes/local-engine-redaction.ts`
  - `packages/ui/src/components/model-selector/capability-icons.tsx` + `agent-banner.tsx`
  - `packages/ui/src/lib/model-sync/capability-state.ts`, `mcp-status.ts`, `agent-banner-summary.ts`
- Do NOT invent product overview/features list docs that don't exist. Add a brief architecture note only if a suitable doc exists.

## Stale annotation
- Annotate the three TokenizinAgency records with a "Superseded (2026-12-05)" note: current `buildOpencodeConfigContent` MERGES + APPENDS `codenomad.ts` to `plugin[]`; effective `plugin[]` retains all parent plugins (7 incl. `roster.mjs`, NomadWorks, `codenomad.ts`). The prior "411-byte injected content replaces plugin[] with only codenomad.ts" claim is stale. Reference `TASK-2026-12-05-001` runtime evidence and `opencode-plugin.ts:77-92`.
- Keep annotations concise; do not rewrite the historical records.

## Plugin regression test
- Add a unit test asserting `buildOpencodeConfigContent(existingContent, pluginUrl)` produces a `plugin[]` that contains all pre-existing plugin entries plus `pluginUrl` (merge+append, no replacement). Cover: empty existing, existing with multiple plugins, existing already containing pluginUrl (no duplicate), tunnel-profile merge path.

## Optional polish (if quick)
- Remove the pre-existing `("unknown" as unknown as ModelCapabilities)` cast at `packages/server/src/model-sync/service.ts:800` (server removal path) if it can be done without behavior change; otherwise leave and note for a future SCR.

# Out of scope

- SCR-002 MCP fixes. No production behavior changes. Do NOT edit `packages/ui/src/stores/session-models.ts`.

# Acceptance criteria (traceable to SCR)

- **AC-9** — Stale TokenizinAgency records annotated; plugin regression test asserts effective `plugin[]` retains parent plugins + `codenomad.ts`.
- **AC-12** — Architecture/codemap docs updated for new files; no invented docs.
- **AC-10 (final)** — All tests (including new plugin regression test) pass at 100%.

# Constraints

- 100% automated test pass rate.
- Use `edit` for existing files; `write` for new files only.
- Do not commit. PMA orchestrates post-task sync (tech_lead review) + final commit.
- Run typecheck + build + tests.

# Evidence packet

Produce under `evidences/model-picker-capability-source-reconciliation/` (append):
- `SUMMARY.md` — update with T8 + AC-9/AC-12/AC-10 final mapping; cumulative SCR closure status.
- `logs/` — typecheck, build, test output.

# Definition of done

- T8 complete; tests pass; evidence updated; SCR-001 ready for closure; no commit; report handed to PMA.

# Post Implementation Task Updates

## developer: Post Implementation Expectations

- **CodeNomad `codemap.yml` `internals` is exhaustive for T1-T6 files** — 16 new entries added; every T1-T6 source file + its test file + the `model-selector/index.ts` barrel export are indexed with slice-traced descriptions. All 26 `internals` paths verified to exist on disk. No invented product-overview/features-list docs (AC-12).
- **Three stale TokenizinAgency records carry a visible "Superseded (2026-12-05)" note** — `tasks/done/TASK-2026-12-02-009-codenomad-agent-roster-fix.md`, `tasks/blocked/BLOCKER.md`, and `tasks/discussions/DISCUSSION-001-...md` each end with a blockquote-styled note stating the current `buildOpencodeConfigContent` MERGES+APPENDS (not replaces), that effective `plugin[]` retains all 7 parent plugins + `codenomad.ts`, referencing `opencode-plugin.ts:77-92` + TASK-2026-12-05-001 runtime evidence. Historical records preserved unchanged (AC-9).
- **Plugin regression test locks the AC-9 contract** — `packages/server/src/opencode-plugin.test.ts` has a new `describe` block with 5 tests asserting: all parent plugins retained + codenomad.ts appended (no replacement); no duplicate when codenomad.ts already present; single-entry for empty existing; string-plugin normalization; tunnel-profile merge path retains parent plugins + codenomad.ts. 9/9 pass (AC-9).
- **`("unknown" as unknown as ModelCapabilities)` cast retained with note** — at `service.ts:826`; removing it would require widening `SyncedModel.capabilities` to optional (ripple into `catalog-enrich.ts`) or would change runtime behavior (empty-object fallback changes `cap?.tools` from `undefined` to `false`). Note comment added explaining the decision; tracked for a future SCR. No production behavior change.
- **All tests pass at 100%** — plugin regression 9/9; server SCR node:test 105/105; server bun:test providers-route 3/3; UI model-sync 106/106. Total 214/214 pass, 0 fail, 0 skip. typecheck (server + UI) exit 0; build exit 0.
- **Evidence appended** — `evidences/model-picker-capability-source-reconciliation/SUMMARY.md` has a new `# T8` section with AC-9/AC-12/AC-10-final mapping + cumulative SCR closure table (all 12 ACs PASS). Logs: `logs/t8-typecheck.log`, `logs/t8-build.log`, `logs/t8-tests.log`, `logs/t8-ui-tests.log`.
- **No commits made** — PMA orchestrates post-task sync (tech_lead review) + final commit. No production behavior changes. SCR-2026-12-05-001 is ready for closure.
