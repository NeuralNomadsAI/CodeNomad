# Missions engine

`crates/codenomad-missions` is the Rust engine meant to run Missions from the CodeNomad server. The [OpenCode plugin](MISSIONS.md) runs every Mission of the application. The server runs the engine only for Missions recorded in `missions.sqlite`, in its data directory; nothing in the application creates that file.

The crate knows neither HTTP nor OpenCode. The server reads sessions and sends messages; the crate records what must survive a crash and decides what is owed next.

## Record

One SQLite file (`src/schema.sql`), one transaction per change.

| Notion | Meaning |
|---|---|
| Plan revision | Every step change opens one. An earlier revision stays readable. |
| Step | Stable key, dependencies and a kind: a delegated task or a child Mission. A retired key never comes back. |
| Stage and round | The part of the work a step belongs to, and which time around the loop it is. Each round adds its own steps, with their own brief and result; parallel steps share a round. |
| Pass | One execution. Its `cause` names the exact tick or event, which launches once. One pass per Mission can be open. |
| Attempt | One execution of one step, with the plan revision it followed. Once final, it never changes. |
| Turn | A message owed to a coordinator, saved before it is sent. |

An attempt keeps three facts apart: its technical state, its business `verdict` and the identity of its external `effect`. When a response is lost, or the pass ends during a delivery, the attempt is `unconfirmed`. It stays open until someone checks it, and no pass of the Mission can start that step, or that effect under another step. `failed` and `cancelled` state that the effect did not happen.

A Mission is its own workflow: steps and their dependencies are the nodes and links of a graph that changes while it runs. The coordinator rearranges it; a user can change what a node contains. An attempt keeps the plan revision it followed, so a later change never rewrites what was done.

## Continuing an agent

1. Read the latest `idle` message of the conversation, its background jobs, its inbox, its activity, then the latest `idle` message again. Work moves in that direction, so work that escapes one read shows in a later one. Between the end of a job and its result, OpenCode shows neither: the turn can then arrive just before the result, and the agent receives both.
2. `next_move` answers wait, pause or continue. It pauses when the agent was interrupted, when its last turn failed, and after five turns in a row that neither started nor settled an attempt. The pass keeps the reason; only the user resumes.
3. To continue, `prepare_turn` saves the message under an ID derived from the pass and the observed stop. Send it with that ID, then call `confirm_turn`.
4. After a restart, observe again. If the agent is still at the same stop, the saved turn is sent with the same ID, which OpenCode delivers once. If it moved on, the saved turn is obsolete and the new stop decides.
5. Pass the stop that calls for a pause to `pause`. When the user resumes, `resume` saves the turn for that stop in the same change, so neither a crash nor a late observation pauses the Mission again.

`GET /api/experimental/session/:id/log` returns no past events because OpenCode does not retain them by default; the `idle` messages are durable.

## In the server

`packages/server-rs/src/missions/engine/` checks each running Mission every three seconds. `observe.rs` makes the reads above; an answer that is missing or has an unknown shape is an error, never an idle agent. Most checks stop after the first read, because the turn owed for the latest stop was already sent.

`direct::delivery::send_guarded` sends the turn to `POST /api/session/:id/synthetic` (`delivery: queue`) behind the same gates as a Direct reply: the conversation belongs to an open project, no cleanup, move or worktree deletion is under way, and its environment and permissions are current. A Mission whose project is closed therefore waits. After a refusal or a lost answer, the saved turn waits 30 seconds, then the conversation is read again.

A deleted coordinator conversation pauses the Mission.

`scripts/test-missions-engine-native.mjs` (`test:native:missions-engine`) exercises the server loop against a private OpenCode daemon while killing and restarting `codenomad-rs`.
