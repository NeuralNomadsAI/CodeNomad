# Mission schedules and event triggers

Mission schedules live directly inside `MissionDocV3.schedules[]` (`packages/opencode-plugins/src/missions-v3/schema.ts`) and execute inside OpenCode via native Automations (`ctx.experimental.automation`).

## Schedule kinds
- `mission`: starts the Mission session with its opening prompt and the stored continuation driver. A final report returns it to `idle` for the next tick.
- `prompt`: sends a scheduled prompt to the Mission session (with event summary when conditions triggered) using the same driver.
- `shell`: executes a bounded command (`windowsHide: true`, 60 s timeout) in the project directory and records a `MissionRunV3` entry without invoking the LLM.

## Triggers and conditions
- The shared Mission form reads the full title, parent and editable launch policy from the detail revision. A single conditional update saves the playbook, profiles, text, parent and scheduling. An omitted launch keeps all schedule identities and checkpoints; explicit `null` removes scheduling. Between passes `scheduleEnabled` selects `idle` or `paused`. The coordinator session stays attached.
- Native triggers: `cron` (`cron`, `tz`), `every` (`every`, optional `tz`), and `at` (`at`, optional `tz`).
- Each enabled schedule on a `running` or `idle` Mission registers an OpenCode Automation that calls `tools.codenomad.mission_tick(args)` in the Mission's session and returns the result in native Automation state (`runtime-helpers.ts`, `runtime-schedule.ts`). Pausing, stopping, or deleting the Mission removes its registered Automations cleanly.
- Optional `conditions[]` (`events.ts`) evaluate deterministic checkpoints before firing:
  - `files-changed`: SHA-256 digest of relative project files (path-traversal and symlink rejected, 4 MiB cap)
  - `branch-commits`: local `git rev-parse --verify <ref>`
  - `remote-branch-commits`, `repository-activity`, `github-*`: authenticated forge API queries via `src/forge/`
- If a Mission is already `running` when a tick arrives, the tick records `lastOutcome: "skipped"` rather than overlapping runs.
- For the `autonomy` driver, stalling after five turns without task progress, execution errors (including exhausted quota retries and undelivered continuations) and inactivity timeouts fail the running scheduled pass and return the Mission to `idle` (keeping enabled Automations active) or `failed` once no schedule remains enabled, cancelling running tasks, interrupting their workers and notifying any waiting parent. User interruptions and token-budget exhaustion pause the Mission and remove Automations until resumed.
- For the native Goal driver, a pass also ends when its coordinator goes idle without a final report: a cleared or completed goal completes it, a goal OpenCode paused (a refused prompt, no progress) fails it with the goal's reason (`idlePassEnd`); a goal paused by a restart that the runtime still resumes keeps it running. The idle hook applies this; a paused-goal event, startup reconciliation and the next tick apply it too when the session went idle after the pass started, covering a failed execution without idle event and an idle event missed across a restart. A goal paused by a restart that will not be resumed ends the pass without that idle check.
- Profiles follow CodeNomad's contract on every write (IDs of 1–240 characters, roles from the template's playbook, two distinct Compare models): one invalid row would fail CodeNomad's whole Missions list.
- The coordinator session is switched to `profiles.coordinator` (agent, model and variant) before any `/goal` command or opening prompt wakes it; `profiles.roles` reaches the coordinator through its Mission context so it runs each task with that role's execution. Playbook role IDs are CodeNomad's profile role IDs.
