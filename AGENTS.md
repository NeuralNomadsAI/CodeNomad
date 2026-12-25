# AGENT NOTES

## Bun WebSocket Gotcha (Critical)

Bun's native `WebSocket` constructor does **not** pass custom `headers` to the server. This silently drops `Authorization` headers, causing OpenAI (and any header-requiring WebSocket API) to reject connections with auth errors.

**Rule:** When making outbound WebSocket connections that require custom headers (e.g., OpenAI Realtime API), always use the `ws` npm package instead of Bun's native WebSocket:

```typescript
// ❌ BROKEN under Bun — headers silently dropped
const ws = new WebSocket(url, protocols, { headers: { Authorization: `Bearer ${key}` } })

// ✅ CORRECT — use the ws package
import WebSocket from "ws"
const ws = new WebSocket(url, protocols, { headers: { Authorization: `Bearer ${key}` } })
```

The `ws` package is already a dependency. Server-side WebSocket *servers* (`WebSocketServer`) work fine with Bun — this only affects outbound client connections with custom headers.

## Styling Guidelines
- Reuse the existing token & utility layers before introducing new CSS variables or custom properties. Extend `src/styles/tokens.css` / `src/styles/utilities.css` if a shared pattern is needed.
- Keep aggregate entry files (e.g., `src/styles/controls.css`, `messaging.css`, `panels.css`) lean—they should only `@import` feature-specific subfiles located inside `src/styles/{components|messaging|panels}`.
- When adding new component styles, place them beside their peers in the scoped subdirectory (e.g., `src/styles/messaging/new-part.css`) and import them from the corresponding aggregator file.
- Prefer smaller, focused style files (≈150 lines or less) over large monoliths. Split by component or feature area if a file grows beyond that size.
- Co-locate reusable UI patterns (buttons, selectors, dropdowns, etc.) under `src/styles/components/` and avoid redefining the same utility classes elsewhere.
- Never use rounded corners in UI styling; keep corners square unless the user explicitly requests otherwise for a specific change.
- Document any new styling conventions or directory additions in this file so future changes remain consistent.
- Per-instance skins live in `src/styles/skins/<name>.css` and apply only under `html[data-skin="<name>"]`, by redefining the `--sw-*` brand variables of `tokens-starworld.css` (as the Prestix silo does). The server sets `data-skin` from `CODENOMAD_UI_SKIN`; add new names to `UI_SKINS` in both `packages/server/src/server/ui-skin.ts` and `packages/ui/src/lib/ui-skin.ts`, and the sign-in page parts to `packages/server/src/server/routes/auth-pages/skins/<name>.{head,brand}.html`.

## Coding Principles
- Favor KISS by keeping modules narrowly scoped and limiting public APIs to what callers actually need.
- Uphold DRY: share helpers via dedicated modules before copy/pasting logic across stores, components, or scripts.
- Enforce single responsibility; split large files when concerns diverge (state, actions, API, events, etc.).
- Prefer composable primitives (signals, hooks, utilities) over deep inheritance or implicit global state.
- When adding platform integrations (SSE, IPC, SDK), isolate them in thin adapters that surface typed events/actions.

## Multi-Language Support (i18n)

The UI uses a small custom i18n layer (no ICU/messageformat). When building features, never hardcode user-visible strings.

- **Runtime API:** use `useI18n()` in components (`const { t } = useI18n();`) and `tGlobal(...)` in stores/non-component code.
  - Implementation: `packages/ui/src/lib/i18n/index.tsx`
- **Where messages live:** `packages/ui/src/lib/i18n/messages/<locale>/` as TypeScript objects (`"flat.dot.keys": "string"`).
  - Each locale has an `index.ts` that merges message parts; duplicate keys throw at build time.
  - Merge helper: `packages/ui/src/lib/i18n/messages/merge.ts`
- **Adding a new string:** add it to the appropriate `.../messages/en/*.ts` part file, then add the same key to each other locale’s corresponding file.
  - Missing translations fall back to English (and finally to the key), so gaps can be easy to miss.
- **Interpolation:** placeholders are simple `{name}` replacements (word characters only). Avoid placeholders like `{file-name}`.
- **Pluralization:** handle manually via separate keys like `something.one` / `something.other` and choose in code.
- **Adding a new language:** add a new `messages/<locale>/` folder + `index.ts`, register it in `packages/ui/src/lib/i18n/index.tsx`, and add it to the language picker in `packages/ui/src/components/folder-selection-view.tsx`.
- **Locale persistence:** the selected locale is stored in app preferences (`locale`) and persisted via the server config (default `~/.config/codenomad/config.json`).
- **Avoid English-only paths:** do not import `enMessages` directly in feature code; always go through `t(...)` so locale changes apply.

## File Length Guidelines (Highlight Only)

We track file size as a refactoring signal. When you touch or create files, highlight oversized files so the team can plan refactors when time permits.

- Source files: warn after ~500 lines; target limit ~800 lines
- Test files: highlight after ~1000 lines

Behavior for agents:
- Do not refactor solely to satisfy these thresholds.
- When a change touches a file that exceeds the warning/limit, mention it in your final response and include the file path and approximate line count.
- When creating new files, aim to stay under the thresholds unless there's a clear reason.

## Server Tests

- Run them with `npm test` in `packages/server`, or pass `--isolate` to `bun test`. Without it all files share one process, and `mock.module` or `fetch` mocks from one file break others.
- Modules that read `process.env` at load need the env set before a dynamic `await import(...)`: static imports are hoisted above the assignments. `mock.module` factories must then list every export the loaded code imports.
- Tests must not write to the repo's `tasks/`; work in a temp directory.

## Tooling Preferences
- Use the `edit` tool for modifying existing files; prefer it over other editing methods.
- Use the `write` tool only when creating new files from scratch.

## Commit Message Guidelines
- When creating commits, use detailed commit messages: a concise conventional-style subject followed by body paragraphs that explain the user-visible behavior change, the implementation approach, important edge cases or platform considerations, and the verification or test coverage added.
- Prefer messages that explain why the change exists and how regressions are prevented, not just a list of touched files.

## Sidecar Creation

When creating a new sidecar service, follow the `starworld-sidecar-creation` skill. Key rules:

1. **Directory**: `scripts/<sidecar-name>/{routes,plugins,lib,__tests__}`
2. **Server**: `node:http` createServer, route table, default-export handlers
3. **Registration**: Add to `CodeNomad/packages/server/src/sidecars/defaults.ts` (auto-registers on boot)
4. **Tunnel**: Add ingress to `scripts/sync-tunnel-ingress.sh` + DNS CNAME
5. **LaunchAgent**: Create plist for auto-start

Quick reference:
- Server port env: `<SIDECAR>_PORT`
- Tunnel hostname: `<sidecar>.tokenizin.com`
- Verify: `curl -s http://localhost:<PORT>/health`

## Learned User Preferences

- Settings dialog opens at full viewport width on desktop, is draggable and resizable, and resets to full width each time it opens; at ≤640px it stays a fixed full-screen layout only.
- OpenCode landing and empty-session page bodies should use the full page width, not a narrow centered column.
- Ultron should be the default voice engine with legacy engines kept in the fallback chain; expose engine selection and live status in the voice UI.
- Destructive actions triggered from voice (git push, deploy, etc.) require explicit approval through the shared voice-tool-guard on every entry point.
- New voice, channel-monitor, and Ultron HUD surfaces should use Tokenizin `--sw-*` tokens (`tokens-starworld.css`, `STARWORLD_BRAND_GUIDE.md`): square corners on dense panels, rounded glass only for the voice orb and monitor cards.
- Sync Google provider model catalogs from the live API and downgrade or remove entries that routinely hang or timeout on direct API keys.

## Learned Workspace Facts

- Ultron sidecar listens on port 9978; CodeNomad reads `ULTRON_API_BASE` (default `http://127.0.0.1:9978`) and `ULTRON_API_KEY` from `~/starworld/.env` and must call Ultron server-side on loopback (public hostname can return phone-not-paired).
- Voice realtime uses WebSocket `/api/voice/session` in `tokidapp-voice-socket.ts` and `tokidapp-socket.ts`; target fallback chain is `ultron → openai → deepgram → local → browser`, overridable via `VOICE_FALLBACK_CHAIN` / `VOICE_DEFAULT_ENGINE`.
- Ultron has no duplex realtime API; the `ultron` engine is a server-side turn pipeline (VAD, STT, streamed chat, TTS) over the existing WS protocol while CodeNomad executes guarded workspace tools locally.
- Channel monitoring: collectors for Ultron (`/v1/ultron/monitor/*`) and `wa` (:9989), server routes under `/api/monitor/*`, workspace SSE `monitor.updated`, and notification category `channels`.
- Worktrees must load during local-engine hydrate even when OpenCode is down; local-engine runs use `getWorktreeDirectoryForSession` as cwd and can persist `worktreeSlug` without OpenCode.
- Channel monitor sources: `ultron`, `wa`, `codenomad` (local-engine sessions), `nomadworks` (task lanes via `listTasks`), `opencode` (per-workspace `/session` on each ready instance). wa data routes need the loopback-only read-only bearer `WA_MONITOR_TOKEN` (in `starworld/.env.local`, exported by `scripts/wa-sidecar-launchd-wrapper.sh`, enforced by `wa/src/monitor-token.ts`); without it the wa row says "auth required". Monitor layout is `styles/panels/monitor.css` (cards) + `monitor-layout.css` (3 columns above 960px, tabbed single pane below).
- Co-developed Ultron stack lives in `openultron-voice` (monitor routes, HUD) and `openultron` (Kiri compose/deploy); brand source of truth is starworld `docs/product/STARWORLD_BRAND_GUIDE.md`.
- NomadWorks PMA preamble paths (`src/lib/nomadworks/capability-router.ts`, `scripts/nomadworks-delegation-preflight.ts`, `tasks/todo`, `tasks/current.md`) are StarWORLD-root relative and exist in `~/starworld`, not in this CodeNomad tree. From a CodeNomad cwd, run preflight as `cd ~/starworld && bun scripts/nomadworks-delegation-preflight.ts <agent-id>`. CodeNomad itself keeps flat `tasks/TASK-*.md` files; `~/starworld/CodeNomad` is a symlink to this checkout, so `{file:../../.nomadworks/...}` resolves to StarWORLD only when the config is opened through that symlink location. Interim note: `evidences/TASK-2026-12-23-005-reconcile-orchestration-preamble/DIVERGENCE.md`.
