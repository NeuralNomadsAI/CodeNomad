import assert from "node:assert/strict"
import { mkdir } from "node:fs/promises"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { locationKey } from "./native-scale-events.mjs"

const roots = 44
const sampleCount = 8
const movingRoots = 8
const minUsefulRows = 20
// Rune workspace/state/idle_markers: retry incomplete activity after 2 s, doubling to 30 s.
const initialRetryMs = 2_000
const maxRetryMs = 30_000

async function* respond({ messages }) {
  yield { role: "assistant", content: "Running." }
  const prompt = JSON.stringify(messages.findLast(message => message.role === "user")?.content ?? "")
  await delay(prompt.includes("Load root") ? 180_000 : 15_000, undefined, { ref: false })
  yield { content: " Done." }
}

await withCodenomadRs({
  cli: process.argv[2],
  respond,
}, async ({ root, client, git, fetch, openWorkspace, subscribeEvents, signal, serverOutput, requests }) => {
  const repo = path.join(root, "repo")
  const linked = [path.join(root, "one"), path.join(root, "two")]
  const foreign = path.join(root, "foreign")
  await mkdir(repo)
  await git(repo, "init", "-b", "main")
  await git(repo, "-c", "user.name=CodeNomad", "-c", "user.email=fixture@example.invalid", "commit", "--allow-empty", "-m", "base")
  for (const directory of linked) await git(repo, "worktree", "add", "--detach", directory)
  await git(root, "clone", "--no-hardlinks", repo, foreign)

  const workspace = await openWorkspace(repo)
  const otherWorkspace = await openWorkspace(foreign)
  const inventory = await fetch(`/api/workspaces/${workspace.id}/worktrees`, { signal: AbortSignal.timeout(42_000) })
  const inventoryBody = await inventory.text()
  assert.equal(inventory.status, 200, inventoryBody)
  assert.equal(JSON.parse(inventoryBody).worktrees.length, 3, "Both linked worktrees must be registered")
  const connected = new Set()
  const childParents = new Set()
  let moves = 0
  await subscribeEvents(event => {
    if (event.type !== "instance.eventStatus") return
    if (event.status === "connected") connected.add(event.instanceId)
    else connected.delete(event.instanceId)
  })
  await until(() => connected.has(workspace.id) && connected.has(otherWorkspace.id), "workspace SSE ready", 20_000, signal)

  const foreignSession = await client.session.create({ location: { directory: foreign }, title: "Foreign" }, { signal })
  const directories = Array.from({ length: roots }, (_, index) => index < movingRoots ? linked[index % linked.length] : repo)
  const sessions = await Promise.all(Array.from({ length: roots }, (_, i) =>
    client.session.create({ location: { directory: directories[i] }, title: `Load root ${i}` }, { signal })))
  const movers = sessions.slice(0, movingRoots)
  let running = true
  let workerError
  let prompts = 0
  let workloadTransportFailures = 0
  const workload = async request => {
    try {
      return await request()
    } catch (error) {
      if (error.reason !== "Transport") throw error
      // Skip an unconfirmed mutation; the next turn is independent.
      workloadTransportFailures++
    }
  }
  const prompt = async (sessionID, text = "Load child", resume) => {
    await client.session.prompt({ sessionID, text, resume }, { signal })
    prompts++
  }
  await Promise.all([...sessions, foreignSession].map(({ id }) => prompt(id, "Load root: first turn")))
  const worker = (async () => {
    for (let turn = 0; running; turn++) {
      for (const [index, { id }] of sessions.entries()) {
        if (!running) break
        const child = await workload(() => client.session.create({
          parentID: id, location: { directory: directories[index] }, title: "Load child",
        }, { signal }))
        if (child) {
          assert.equal(child.parentID, id)
          childParents.add(id)
          await workload(() => prompt(child.id))
        }
        if (turn > 0 && index >= movingRoots) await workload(() => prompt(id, `Load root: turn ${turn}`))
        await delay(115, undefined, { signal })
      }
    }
  })()
  void worker.catch(error => { if (running) workerError ??= error })

  const samples = []
  const verifiedMoves = []
  let cold
  let loggedTransport = false
  const sample = async (target = workspace) => {
    const start = performance.now()
    let status, body
    try {
      const reply = await fetch(`${target.proxyPath}/api/session/active?paginated=1`, {
        signal: AbortSignal.any([signal, AbortSignal.timeout(42_000)]),
      })
      const text = await reply.text()
      status = reply.status
      if (reply.ok) body = JSON.parse(text)
    } catch (error) {
      if (!loggedTransport) console.error("List transport:", error)
      loggedTransport = true
      status = "transport"
    }
    const ms = performance.now() - start
    if (body) {
      assert.equal(body.paginated, true)
      if (target.id === workspace.id) {
        assert(!Object.hasOwn(body.data, foreignSession.id), "A separate clone must stay out of the list")
      }
    }
    return {
      status, ms, rows: body ? Object.keys(body.data).length : 0,
      incomplete: body?.incomplete === true,
      movingIds: body ? movers.filter(({ id }) => Object.hasOwn(body.data, id)).map(({ id }) => id) : [],
    }
  }
  let peakNative = 0
  let foreignWasActive = false
  const nativeCount = async () => {
    const active = await client.session.active({ signal })
    foreignWasActive ||= Object.hasOwn(active, foreignSession.id)
    peakNative = Math.max(peakNative, Object.keys(active).filter(id => id !== foreignSession.id).length)
    return active
  }
  let backoff = 0
  const waitNextPoll = async incomplete => {
    backoff = incomplete ? Math.min(backoff * 2 || initialRetryMs, maxRetryMs) : 0
    await delay(backoff || initialRetryMs, undefined, { signal })
  }
  try {
    await until(async () => { await nativeCount(); return peakNative >= 40 || workerError }, "40 running conversations", 25_000, signal)
    assert.ifError(workerError)
    cold = await sample()
    assert.equal(cold.status, 200, "The cold list must return a page under load")
    assert(cold.rows >= minUsefulRows || cold.incomplete, "An unresolved cold list must be marked incomplete")
    await until(async () => {
      assert.ifError(workerError)
      await waitNextPoll(true)
      const warmup = await sample()
      return warmup.status === 200 && warmup.rows >= minUsefulRows
    }, "verified active-session rows", 30_000, signal)
    for (const destination of [otherWorkspace, workspace]) {
      const source = destination.id === workspace.id ? otherWorkspace : workspace
      // A busy turn can hold a queued move. Settle the movers while the other roots keep running.
      await Promise.all(movers.map(({ id }) => client.session.interrupt({ sessionID: id, resume: false }, { signal })))
      await until(async () => {
        const active = await nativeCount()
        return movers.every(({ id }) => !Object.hasOwn(active, id))
      }, "moving roots idle", 20_000, signal)
      for (const [index, { id }] of movers.entries()) {
        const directory = destination.id === workspace.id ? linked[(index + 1) % linked.length] : foreign
        await client.session.move({ sessionID: id, directory }, { signal })
        await until(async () => {
          const row = await client.session.get({ sessionID: id }, { signal })
          return locationKey(row.location) === locationKey({ directory })
        }, `${id} reaches its native destination`, 20_000, signal)
        directories[index] = directory
        moves++
      }
      await Promise.all(movers.map(({ id }) => prompt(id, "Load root: after move", true)))
      await until(async () => {
        const active = await nativeCount()
        return movers.every(({ id }) => Object.hasOwn(active, id))
      }, "moved roots running", 20_000, signal)

      const seen = new Set()
      backoff = 0
      let incomplete = false
      for (let i = 0; i < sampleCount / 2; i++) {
        assert.ifError(workerError)
        await waitNextPoll(incomplete)
        const [arrivals, departures] = await Promise.all([sample(destination), sample(source)])
        assert.equal(arrivals.status, 200, "The destination workspace must return a page")
        assert.equal(departures.status, 200, "The source workspace must return a page")
        assert.deepEqual(departures.movingIds, [], "Moved roots must leave their source workspace")
        if (!arrivals.incomplete) assert.equal(arrivals.movingIds.length, movingRoots, "A complete page must show every moved active root")
        for (const id of arrivals.movingIds) seen.add(id)
        incomplete = arrivals.incomplete || departures.incomplete
        samples.push(destination.id === workspace.id ? arrivals : departures)
      }
      assert.deepEqual(seen, new Set(movers.map(({ id }) => id)), "Every moved active root must appear in its destination workspace")
      verifiedMoves.push(seen.size)
    }
  } catch (error) {
    console.error({ cold, peakNative, prompts, moves, childParents: childParents.size, providerRequests: requests.length })
    throw error
  } finally {
    running = false
    await Promise.allSettled([worker])
  }

  const sorted = samples.map(sample => sample.ms).sort((a, b) => a - b)
  const percentile = fraction => Math.round(sorted[Math.ceil(sorted.length * fraction) - 1])
  const statuses = Object.groupBy(samples, sample => sample.status)
  const success = statuses[200] ?? []
  const stats = {
    roots, peakNative, prompts, moves, workloadTransportFailures, cold,
    rootsMovedByWave: verifiedMoves,
    rootsWithChildren: sessions.filter(({ id }) => childParents.has(id)).length,
    polls: samples.length, statuses: Object.fromEntries(Object.entries(statuses).map(([code, rows]) => [code, rows.length])),
    incomplete: success.filter(sample => sample.incomplete).length,
    minRows: success.length ? Math.min(...success.map(sample => sample.rows)) : null,
    usablePolls: success.filter(sample => sample.rows >= minUsefulRows).length,
    p50Ms: percentile(0.5), p95Ms: percentile(0.95),
  }
  console.log(JSON.stringify(stats))
  assert.ifError(workerError)
  if (success.length !== samples.length) {
    console.error(serverOutput().split(/\r?\n/).filter(line => line.includes("Rust server error")).slice(-8).join("\n"))
  }
  assert(foreignWasActive && peakNative >= 40 && verifiedMoves.length === 2
    && moves >= movingRoots * 2 && stats.rootsWithChildren >= 40 && prompts >= roots * 2,
    "Fixture did not sustain the required native conversation churn")
  assert.equal(success.length, sampleCount, "Every measured request should return a page under churn")
  assert.equal(stats.usablePolls, sampleCount, "Every warmed page should retain a useful verified subset")
})
