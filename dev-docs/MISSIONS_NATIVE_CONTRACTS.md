# Missions native contract boundaries

`packages/opencode-plugins/src/missions-v3/` consumes only public `@opencode/plugin/effect` and `@opencode/schema` contracts from OpenCode:

- **`ctx.storage`** (`get`, `set`, `remove`, `scan`): stores each Mission as a JSON document at `missions-v3/<projectToken>/<missionID>` and reads legacy `codenomad-missions/` keys once during first-load migration (`migrate.ts`).
- **`ctx.session`** (`get`, `create`, `prompt`, `command`, `interrupt`, `remove`, `hook("context")`, `hook("experimental.idle")`): inspects parent ancestry and project membership, creates and manages root Mission sessions, sends opening prompts and upward `[Sub-mission · <title>]` reports with `delivery: "queue"`, arms/pauses/clears `/goal`, injects bounded `<mission-context>` and filters `mission_*` tools per role, and detects idle transitions.
- **`ctx.experimental.automation`** (`list`, `create`, `delete`): reads native calendar rules during migration and registers session-bound ticks returning `codenomad.mission_tick` results as Automation state. OpenCode's `/api/experimental/automation` protocol exposes `create`, `list`, `get`, `pause`, `resume`, `run`, and `delete`; schedule edits replace registrations by creating a generation-fenced Automation and withdrawing obsolete, consumed one-shot, `paused`, or `done` registrations.
- **`ctx.rpc(Goal.Definition)`**: reads `/goal` state and subscribes to `changed` events for live reconciliation.
- **`ctx.rpc.register(CODENOMAD_MISSIONS_V3_RPC, ...)`**: serves `list`, `get`, `create`, `update`, `control`, `delete`, `playbooks` and emits `changed` events.
- **`ctx.tool.transform`**: registers the `mission` Code Mode namespace (`tools.mission.manage`, `tools.mission.read`, `tools.mission.task`, `tools.mission.report`, enforcing per-role authorization at execution time) and the session-scoped Code Mode tick tool `tools.codenomad.mission_tick`.

## Event source readers
[`events.ts`](../packages/opencode-plugins/src/missions-v3/events.ts) evaluates optional schedule event conditions (`files-changed`, `branch-commits`, `remote-branch-commits`, `repository-activity`, GitHub activity) with bounded file reads (4 MiB cap, symlink/traversal refusal) and authenticated forge transports (`src/forge/`).
