// Usage: node scripts/test-session-goal-native.mjs <absolute-isolated-cli>
import assert from "node:assert/strict"
import { mkdir } from "node:fs/promises"
import path from "node:path"
import { until as waitFor } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"

const objective = "Reach the fixture objective"
const changedType = "rpc.opencode.goal.changed"

const result = await withCodenomadRs({ cli: process.argv[2] }, async ({
  client, root, fetch, openWorkspace, subscribeEvents, signal,
}) => {
  const until = (check, label, timeout) => waitFor(check, label, timeout, signal)
  const workspace = await openWorkspace()
  const otherDirectory = path.join(root, "elsewhere")
  await mkdir(otherDirectory)
  const other = await openWorkspace(otherDirectory)
  const events = []
  await subscribeEvents(event => events.push(event))
  await until(() => events.some(event => event.type === "instance.eventStatus" &&
    event.instanceId === workspace.id && event.status === "connected"), "the Rust relay connects")

  const session = await client.session.create({ location: workspace.location }, { signal })
  const read = id => fetch(`/api/workspaces/${id}/sessions/${session.id}/goal`)
  const readOwned = async () => {
    const response = await read(workspace.id)
    assert.equal(response.status, 200)
    const result = await response.json()
    assert.equal(result.status, "goal", JSON.stringify(result))
    return result
  }
  const command = text => fetch(`${workspace.proxyPath}/api/session/${session.id}/command`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ name: "goal", text, delivery: "steer" }),
  })
  const accepted = async text => {
    const response = await command(text)
    assert.equal(response.status, 204, await response.text())
  }
  const refused = async (text, reason) => {
    const response = await command(text)
    assert.equal(response.ok, false, `Expected /goal ${text} to fail`)
    assert.match(await response.text(), reason)
  }
  const changes = () => events.filter(({ type, event }) =>
    type === "instance.event" && event.type === changedType && event.data.sessionID === session.id)

  assert.deepEqual(await readOwned(), { status: "goal", goal: null }, "a new session has no goal")
  const foreign = await read(other.id)
  assert.equal(foreign.status, 403, await foreign.text())
  await refused("pause", /No active goal to pause/)

  // The provider's plain reply is no verdict, so the reviewer pauses the goal.
  await accepted(objective)
  const active = await until(() => changes()[0], "setting a goal publishes it")
  assert.equal(active.event.data.goal?.status, "active")
  assert.equal(active.event.data.goal.objective, objective)
  const paused = await until(async () => {
    const { goal: value } = await readOwned()
    return value?.status === "paused" && value
  }, "the reviewer settles the goal", 60_000)
  assert.equal(paused.objective, objective)
  assert.equal(paused.reason, "The goal reviewer gave no usable verdict")
  const pausedChange = await until(() => changes().find(({ event }) => event.data.goal?.status === "paused"),
    "the reviewer pause is relayed")
  assert.equal(pausedChange.event.data.goal.reason, paused.reason, "the route and SSE carry the same reason")

  const before = changes().length
  await accepted("resume")
  await until(() => changes().slice(before).find(({ event }) => event.data.goal?.status === "active"),
    "resuming publishes the active goal")
  await accepted("clear")
  await until(() => changes().at(-1)?.event.data.goal === null, "clearing publishes no goal")
  assert.deepEqual(await readOwned(), { status: "goal", goal: null }, "the route reads the cleared goal")
  await refused("clear", /No goal is set/)

  // The destination sees the move on the same per-workspace, per-session FIFO
  // queue as earlier goal changes. Wait for it before checking for leaked events.
  await client.session.move({ sessionID: session.id, directory: other.location.directory }, { signal })
  await until(() => events.some(({ type, instanceId, event }) =>
    type === "instance.event" && instanceId === other.id &&
    event.type === "session.moved" && event.data.sessionID === session.id),
  "the foreign workspace has processed the session's earlier events")

  for (const change of changes()) {
    assert.equal(change.instanceId, workspace.id, "each change reaches only the owning workspace")
    assert.deepEqual(change.event.location, session.location)
    const value = change.event.data.goal
    if (value === null) continue
    assert.ok(typeof value.id === "string" && value.id.length > 0 && value.id.length <= 256)
    assert.equal(value.objective, objective)
    assert.ok(["active", "paused", "complete"].includes(value.status))
    if ("reason" in value) assert.ok(typeof value.reason === "string" && value.reason.length <= 16 * 1024)
    assert.ok(Number.isSafeInteger(value.rounds) && value.rounds >= 0)
    assert.ok(Number.isSafeInteger(value.maxRounds) && value.maxRounds > 0)
    assert.ok(Number.isFinite(value.updatedAt))
  }
  assert.ok(Number.isSafeInteger(paused.rounds) && paused.rounds >= 0)
  assert.ok(Number.isSafeInteger(paused.maxRounds) && paused.maxRounds > 0)
  return { changes: changes().length, reason: paused.reason }
})

console.log(`PASS native session goal: route read, workspace ownership, refused pause and clear, ${result.changes} relayed changes (set, reviewer pause: "${result.reason}", resume, clear)`)
