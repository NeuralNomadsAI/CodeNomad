import assert from "node:assert/strict"
import { createHash } from "node:crypto"
import { readdir, readFile } from "node:fs/promises"
import path from "node:path"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { git, initRepository, request } from "./fixtures/workspaces-native.mjs"

let repo, worktree, eventStream, reconnect, refreshes = 0
const nested = path.join("packages", "app")
const digest = value => createHash("sha256").update(value).digest("hex")
await withCodenomadRs({
  cli: process.argv[2], git: false,
  async prepare({ root, env }) {
    repo = path.join(root, "receipt-project")
    worktree = path.join(root, "receipt-worktree")
    await initRepository(env, repo, path.join(nested, "fixture.txt"))
    git(env, repo, "worktree", "add", "-b", "receipt-fixture", worktree)
  },
  async onNativeRequest(req, res, url) {
    if (req.method === "POST" && url.pathname === "/api/worktree/refresh") refreshes++
    if (req.method === "GET" && url.pathname === "/api/event") {
      eventStream = res
      if (reconnect) {
        reconnect.entered = true
        await reconnect.release.promise
      }
    }
  },
}, async ({ root, client, openWorkspace, subscribeEvents, fetch, restartServer, signal }) => {
  const native = { signal }
  const locations = await Promise.all([repo, worktree, path.join(repo, nested), path.join(worktree, nested)]
    .map(directory => client.location.get({ location: { directory } }, native)))
  let workspace
  const all = []
  const read = ({ sessionID, source }) => request(fetch,
    `/api/workspaces/${workspace.id}/sessions/${sessionID}/permission-receipts?${new URLSearchParams({ messageId: source.messageID })}`)
  const wait = (fn, label) => until(fn, label, 15_000, signal)
  const store = path.join(root, "identity.data", "permission-receipts")
  async function captured(pending) {
    for (const scope of await readdir(store).catch(error => {
      if (error.code === "ENOENT") return []
      throw error
    })) {
      const file = path.join(store, scope, digest(pending.sessionID), `${digest(pending.id)}.json`)
      try {
        const { request } = JSON.parse(await readFile(file, "utf8"))
        if (request?.source?.messageId === pending.source.messageID) return true
      } catch (error) {
        if (error.code !== "ENOENT") throw error
      }
    }
    return false
  }

  async function createPending(generation) {
    const pending = []
    for (const [index, { directory }] of locations.entries()) {
      const session = await client.session.create({ location: { directory },
        permissions: [{ action: "receipt_fixture", resource: "*", effect: "ask" }] }, native)
      const source = { type: "tool", messageID: `msg_receipt_fixture_${generation}_${index}`, id: `call_${generation}_${index}` }
      const resource = `synthetic-${generation}-${index}`
      const created = await client.permission.create({ sessionID: session.id, action: "receipt_fixture", resources: [resource], source }, native)
      assert.equal(created.effect, "ask")
      pending.push({ id: created.id, sessionID: session.id, source, resource })
    }
    for (const { data } of await Promise.all([client.permission.request.list({}, native),
      ...locations.slice(0, 2).map(({ directory }) => client.permission.request.list({ location: { directory } }, native))])) {
      assert.ok(pending.slice(-2).every(entry => !data.some(value => value.id === entry.id)),
        "Root-scoped lists must not include descendant Location requests")
    }
    const daemonDefault = await client.permission.request.list({}, native)
    assert.ok(pending.every(entry => !daemonDefault.data.some(value => value.id === entry.id)))
    return pending
  }

  const events = []
  const hasStatus = (status, since) => events.slice(since).some(event => event.type === "instance.eventStatus" &&
    event.instanceId === workspace.id && event.status === status)
  async function recover(pending, before, since) {
    await wait(() => hasStatus("connected", since), "receipt relay connection")
    for (const entry of pending) await wait(() => captured(entry), `recovered ${entry.resource}`)
    assert.equal(refreshes, before, "Recovery must not invoke native worktree strategy discovery")
    for (const entry of pending) {
      assert.ok(!events.some(event => event.type === "instance.event" &&
        event.event.type === "permission.asked" && event.event.data.id === entry.id))
      await client.permission.reply({ sessionID: entry.sessionID, requestID: entry.id, decision: "once" }, native)
      await wait(async () => (await read(entry)).receipts.length === 1, `receipt for ${entry.resource}`)
    }
    all.push(...pending)
  }

  const initial = await createPending(1)
  const beforeOpen = refreshes
  workspace = await openWorkspace(repo)
  const unsubscribe = await subscribeEvents(event => events.push(event))
  await recover(initial, beforeOpen, 0)

  const daemon = await client.server.info(native)
  const beforeReconnect = refreshes
  const since = events.length
  const hold = { entered: false, release: Promise.withResolvers() }
  let missed
  reconnect = hold
  try {
    assert.ok(eventStream?.headersSent && !eventStream.destroyed, "the native event stream is live")
    // Drop only the Rust relay's native SSE and hold its next subscription. The
    // CodeNomad subscriber stays connected, and the workspace stays open.
    eventStream.destroy()
    await wait(() => hold.entered && hasStatus("error", since), "native stream disconnected and reattachment is held")
    missed = await createPending(2)
  } finally {
    reconnect = undefined
    hold.release.resolve()
  }
  await recover(missed, beforeReconnect, since)
  assert.equal((await client.server.info(native)).pid, daemon.pid)
  await unsubscribe()

  await restartServer()
  const afterRestart = await createPending(3)
  const beforeReopen = refreshes
  const reopenedSince = events.length
  workspace = await openWorkspace(repo)
  const unsubscribeReopened = await subscribeEvents(event => events.push(event))
  await recover(afterRestart, beforeReopen, reopenedSince)
  for (const entry of all) {
    const { receipts } = await read(entry)
    assert.equal(receipts.length, 1)
    const [receipt] = receipts
    assert.equal(receipt.origin, "native")
    assert.equal(receipt.decision, "once")
    assert.equal(receipt.action, "receipt_fixture")
    assert.deepEqual(receipt.resources, [entry.resource])
    assert.deepEqual(receipt.source, { messageId: entry.source.messageID, callId: entry.source.id })
  }
  await unsubscribeReopened()
})

console.log("PASS receipt recovery at initial attach, in-process SSE reconnect and backend restart across roots and descendants")
