import assert from "node:assert/strict"
import { mkdir, writeFile } from "node:fs/promises"
import path from "node:path"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"

const release = Promise.withResolvers()
let holding = false
let entered = false
await withCodenomadRs({
  cli: process.argv[2],
  async onNativeRequest(method, url) {
    if (holding && method === "GET" && url.pathname === "/api/worktree") {
      entered = true
      await release.promise
    }
  },
}, async ({ root, client, git, openWorkspace, subscribeEvents, stopServer, signal }) => {
  const repo = path.join(root, "main")
  const linked = path.join(root, "linked")
  await mkdir(repo)
  await git(repo, "init", "-b", "main")
  await git(repo, "config", "user.name", "CodeNomad fixture")
  await git(repo, "config", "user.email", "fixture@example.invalid")
  await writeFile(path.join(repo, "base.txt"), "base")
  await git(repo, "add", ".")
  await git(repo, "commit", "-m", "base")
  await git(repo, "worktree", "add", "-b", "linked", linked)
  const slow = await openWorkspace(repo)
  const fast = await openWorkspace(linked)
  const { project } = await client.location.get({ location: fast.location })
  await client.worktree.refresh({ projectID: project.id })

  const received = []
  const unsubscribe = await subscribeEvents(event => received.push(event))
  const native = []
  const subscription = new AbortController()
  const nativeSignal = AbortSignal.any([signal, subscription.signal])
  let nativeFailure
  const stream = (async () => {
    for await (const event of client.event.subscribe({ signal: nativeSignal })) native.push(event)
  })().catch(error => { if (!nativeSignal.aborted) nativeFailure = error })
  const wait = (check, label) => until(() => {
    if (nativeFailure) throw nativeFailure
    return check()
  }, label, 15_000, nativeSignal)

  try {
    await wait(() => received.some(event => event.instanceId === slow.id &&
      event.type === "instance.eventStatus" && event.status === "connected") &&
      native.some(event => event.type === "server.connected"), "Rust and native streams ready")
    const info = await client.server.info()
    // The fast workspace owns this exact directory. The slow workspace needs a
    // registered-only worktree read after the native topology invalidation.
    await git(repo, "worktree", "add", "--detach", path.join(root, "invalidate"), "HEAD")
    const observed = received.length
    holding = true
    await client.worktree.refresh({ projectID: project.id })
    await wait(() => received.slice(observed).some(event => event.event?.type === "worktree.updated"),
      "native worktree invalidation reaches Rust")
    const session = await client.session.create({ location: fast.location })
    const titles = Array.from({ length: 8 }, (_, index) => `relay-fixture-${index}`)
    await client.session.update({ sessionID: session.id, title: titles[0] })
    await wait(() => entered, "slow recipient reached native inventory")
    for (const title of titles.slice(1)) await client.session.update({ sessionID: session.id, title })
    const renames = events => events.filter(event =>
      event.type === "session.renamed" && event.data.sessionID === session.id).map(event => event.data.title)
    const routed = id => renames(received.filter(event =>
      event.type === "instance.event" && event.instanceId === id).map(event => event.event))
    await wait(() => renames(native).length >= titles.length && routed(fast.id).length >= titles.length,
      "independent subscriber and fast recipient receive all renames")
    assert.deepEqual(renames(native), titles)
    assert.deepEqual(routed(fast.id), titles)
    assert.deepEqual(routed(slow.id), [])
    release.resolve()
    holding = false
    await wait(() => routed(slow.id).length >= titles.length, "slow recipient drains after release")
    assert.deepEqual(routed(slow.id), titles)

    await unsubscribe()
    await stopServer()
    await client.session.update({ sessionID: session.id, title: "after Rust relay shutdown" })
    await wait(() => renames(native).includes("after Rust relay shutdown"), "native stream outlives Rust relay")
    const current = await client.server.info()
    assert.equal(current.pid, info.pid)
    assert.equal(current.version, info.version)
  } finally {
    release.resolve()
    subscription.abort()
    await stream
  }
})

console.log("PASS native event relay: per-recipient FIFO, independent subscriber and daemon continuity")
