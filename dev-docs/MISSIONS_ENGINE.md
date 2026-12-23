# Missions engine

`crates/codenomad-missions` is the Rust engine meant to run Missions from the CodeNomad server. The application does not use it yet: the [OpenCode plugin](MISSIONS.md) runs every Mission.

The crate knows neither HTTP nor OpenCode. The server reads sessions and sends messages; the crate records what must survive a crash and decides what is owed next.

## Record

One SQLite file (`src/schema.sql`), one transaction per change.

| Notion | Meaning |
|---|---|
| Plan revision | Every step change opens one. An earlier revision stays readable. |
| Step | Stable key, dependencies and a kind: a delegated task or a child Mission. A retired key never comes back. |
| Pass | One execution. Its `cause` names the exact tick or event, which launches once. One pass per Mission can be open. |
| Attempt | One execution of one step, with the plan revision it followed. Once final, it never changes. |
| Turn | A message owed to a coordinator, saved before it is sent. |

An attempt keeps three facts apart: its technical state, its business `verdict` and the identity of its external `effect`. When a response is lost, or the pass ends during a delivery, the attempt is `unconfirmed`. It stays open until someone checks it, and no pass of the Mission can start that step, or that effect under another step. `failed` and `cancelled` state that the effect did not happen.

A Mission is its own workflow: steps and their dependencies are the nodes and links of a graph that changes while it runs. The coordinator rearranges it; a user can change what a node contains. An attempt keeps the plan revision it followed, so a later change never rewrites what was done.

## Continuing an agent

1. Read the latest `idle` message of the conversation, its background jobs, its inbox, its activity, then the latest `idle` message again. Work moves in that direction, so work that escapes one read shows in a later one. Between the end of a job and its result, OpenCode shows neither: the turn can then arrive just before the result, and the agent receives both.
2. `next_move` answers wait, pause (the user interrupted the agent) or continue.
3. To continue, `prepare_turn` saves the message under an ID derived from the pass and the observed stop. Send it with that ID, then call `confirm_turn`.
4. After a restart, observe again. If the agent is still at the same stop, the saved turn is sent with the same ID, which OpenCode delivers once. If it moved on, the saved turn is obsolete and the new stop decides.
5. Pass the interrupted stop to `pause`. When the user resumes, `resume` saves the turn for that stop in the same change, so neither a crash nor a late observation pauses the Mission again.

`GET /api/experimental/session/:id/log` returns no past events because OpenCode does not retain them by default; the `idle` messages are durable.
