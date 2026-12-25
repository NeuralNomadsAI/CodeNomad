# Evidence — TASK-2026-12-24-001: Per-instance OpenCode auth (opencode-sdk/instance.ts)

## What was built

A new single source of truth for per-instance OpenCode auth:
`packages/server/src/opencode-sdk/instance.ts`, exporting:

- `getServerAuthHeaders(instance, resolver)` — resolves an instance's own
  `Authorization` header from the workspace manager; returns `{}` when the
  instance has none. It NEVER reads `process.env`/`OPENCODE_SERVER_*`, so there
  is no global default an unconfigured instance could fall back to.
- `createOpenCodeClient(instance, { authorization, fetch })` — bakes that
  per-instance header into every request, so a client for instance A can never
  send instance B's credentials.

The primary consumer, `OpenCodeAgentAdapter`
(`packages/server/src/lib/agent-session-dispatch.ts`), was refactored to route
its `/session`, `/prompt_async`, and status-poll calls through
`createOpenCodeClient` + `getServerAuthHeaders`, so the abstraction is wired into
real runtime behavior (not shadow code).

## Premise finding (important)

The task's stated "bug" (a file `opencode-sdk/instance.ts`, functions
`createOpenCodeClient`/`getServerAuthHeaders`, and a "global default auth header"
fallback) **did not exist** in this codebase: the server already used per-instance
HTTP-proxy auth via `WorkspaceManager.getInstanceAuthorizationHeader(id)`
(keyed by instance id, no global default) across `agent-session-dispatch.ts`,
`http-proxy-instance.ts`, `instance-events.ts`, `background-processes/manager.ts`,
and `local-engine-providers.ts`. PMA approved implementing the abstraction
as a new single source of truth; this is the implementation.

## Acceptance criteria coverage

| AC | Requirement | Evidence |
|----|-------------|----------|
| AC-1 | `createOpenCodeClient` uses per-instance auth headers | `getServerAuthHeaders` + `headersFor()` bake the per-instance header into every request; asserted in `opencode-sdk-auth.test.ts` ("AC-1: every request carries the per-instance Authorization header"). |
| AC-2 | No global default when per-instance is missing | `getServerAuthHeaders` returns `{}` and reads no `process.env`; asserted with a global `OPENCODE_SERVER_*` credential set and confirmed the client sends no `Authorization` ("AC-2: ... no global fallback"). |
| AC-3 | No cross-instance leakage | Resolver keyed strictly by instance id; two instances each send only their own header ("AC-3: two instances each send only their own header"). |

## Files

- `packages/server/src/opencode-sdk/instance.ts` (new, 138 lines)
- `packages/server/src/opencode-sdk/opencode-sdk-auth.test.ts` (new, 7 tests)
- `packages/server/src/lib/agent-session-dispatch.ts` (refactored to use the module)
- `codemap.yml` (registered the new module + test; updated adapter entry)

## Verification logs

See `logs/verification.log`:

- New module test: **7 pass / 0 fail**.
- Refactor preserved: `__tests__/agent-sessions.test.ts` **20 pass / 0 fail**.
- Co-located auth source: `src/workspaces/opencode-auth.test.ts` **3 pass / 0 fail**.
- Server typecheck (`tsc --noEmit`): clean (exit 0).

## Pre-existing, unrelated failures (NOT caused by this change)

The full server suite has 3 pre-existing source failures in `model-sync`
(`resolveApiKey` precedence / auth.json) plus many Bun-vs-`node:test` errors in
`dist/` compiled artifacts. These fail identically with the changes stashed
(verified via `git stash`), so they are independent of this task.

## Note on `nomadworks_validate`

`nomadworks_validate` is not available as a tool or binary in this environment,
so the structural/codemap validation could not be run. The codemap was updated by
hand to register the new module and test (exhaustive-manifest rule).
