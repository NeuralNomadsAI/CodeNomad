import assert from "node:assert/strict"
import { mkdir } from "node:fs/promises"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"

const roots = 44
const sampleCount = 8
const movingRoots = 8
const minUsefulRows = 20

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
  const activeUrl = `${workspace.proxyPath}/api/session/active?paginated=1`
  const inventory = await fetch(`/api/workspaces/${workspace.id}/worktrees`, { signal: AbortSignal.timeout(42_000) })
  const inventoryBody = await inventory.text()
  assert.equal(inventory.status, 200, inventoryBody)
  assert.equal(JSON.parse(inventoryBody).worktrees.length, 3, "Both linked worktrees must be registered")
  let connected = false
  const moved = new Set()
  const childParents = new Set()
  let moves = 0
  await subscribeEvents(event => {
    if (event.instanceId !== workspace.id) return
    if (event.type === "instance.eventStatus" && event.status === "connected") connected = true
    if (event.type !== "instance.event") return
    const { type, data } = event.event
    if (type === "session.moved") {
      moved.add(data.sessionID)
      moves++
    }
  })
  await until(() => connected, "workspace SSE ready", 20_000, signal)

  const foreignSession = await client.session.create({ location: { directory: foreign }, title: "Foreign" }, { signal })
  const initialDirectory = index => index < movingRoots ? linked[index % linked.length] : repo
  const sessions = await Promise.all(Array.from({ length: roots }, (_, i) =>
    client.session.create({ location: { directory: initialDirectory(i) }, title: `Load root ${i}` }, { signal })))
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
  const prompt = async (sessionID, text = "Load child") => {
    await client.session.prompt({ sessionID, text }, { signal })
    prompts++
  }
  const move = async (id, index, turn) => {
    await client.session.move({
      sessionID: id, directory: linked[(index + turn + 1) % linked.length], delivery: "steer",
    }, { signal })
  }
  await Promise.all([...sessions, foreignSession].map(({ id }) => prompt(id, "Load root: first turn")))
  const workers = [
    (async () => {
      for (let turn = 0; running; turn++) {
        for (const [index, { id }] of sessions.slice(0, movingRoots).entries()) {
          if (!running) break
          await workload(() => move(id, index, turn))
          await delay(220, undefined, { signal })
        }
      }
    })(),
    (async () => {
      for (let turn = 0; running; turn++) {
        for (const [index, { id }] of sessions.entries()) {
          if (!running) break
          const child = await workload(() => client.session.create({
            parentID: id, location: { directory: initialDirectory(index) }, title: "Load child",
          }, { signal }))
          if (child) {
            assert.equal(child.parentID, id)
            childParents.add(id)
            await workload(() => prompt(child.id))
          }
          if (turn > 0) await workload(() => prompt(id, `Load root: turn ${turn}`))
          await delay(115, undefined, { signal })
        }
      }
    })(),
  ]
  for (const worker of workers) void worker.catch(error => { if (running) workerError ??= error })

  const samples = []
  let cold
  let loggedTransport = false
  const sample = async () => {
    const start = performance.now()
    let status, body
    try {
      const reply = await fetch(activeUrl, { signal: AbortSignal.any([signal, AbortSignal.timeout(42_000)]) })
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
      assert(!Object.hasOwn(body.data, foreignSession.id), "A separate clone must stay out of the list")
    }
    return { status, ms, rows: body ? Object.keys(body.data).length : 0, incomplete: body?.incomplete === true }
  }
  let peakNative = 0
  let foreignWasActive = false
  const nativeCount = async () => {
    const active = await client.session.active({ signal })
    foreignWasActive ||= Object.hasOwn(active, foreignSession.id)
    peakNative = Math.max(peakNative, Object.keys(active).filter(id => id !== foreignSession.id).length)
  }
  try {
    await until(async () => { await nativeCount(); return peakNative >= 40 || workerError }, "40 running conversations", 25_000, signal)
    assert.ifError(workerError)
    cold = await sample()
    assert.equal(cold.status, 200, "The cold list must return a page under load")
    assert(cold.rows >= minUsefulRows || cold.incomplete, "An unresolved cold list must be marked incomplete")
    await until(async () => {
      assert.ifError(workerError)
      const warmup = await sample()
      return warmup.status === 200 && warmup.rows >= minUsefulRows
    }, "verified active-session rows", 30_000, signal)
    for (let i = 0; i < sampleCount; i++) {
      if (workerError) break
      samples.push(await sample())
      await delay(1800, undefined, { signal })
    }
  } catch (error) {
    console.error({ cold, peakNative, prompts, moves, childParents: childParents.size, providerRequests: requests.length })
    throw error
  } finally {
    running = false
    await Promise.allSettled(workers)
  }

  const sorted = samples.map(sample => sample.ms).sort((a, b) => a - b)
  const percentile = fraction => Math.round(sorted[Math.ceil(sorted.length * fraction) - 1])
  const statuses = Object.groupBy(samples, sample => sample.status)
  const success = statuses[200] ?? []
  const stats = {
    roots, peakNative, prompts, moves, workloadTransportFailures, cold,
    rootsMoved: sessions.filter(({ id }) => moved.has(id)).length,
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
  assert(foreignWasActive && peakNative >= 40 && stats.rootsMoved === movingRoots
    && moves >= movingRoots * 2 && stats.rootsWithChildren >= 40 && prompts >= roots * 2,
    "Fixture did not sustain the required native conversation churn")
  assert.equal(success.length, sampleCount, "Every measured request should return a page under churn")
  assert.equal(stats.usablePolls, sampleCount, "Every warmed page should retain a useful verified subset")
})
