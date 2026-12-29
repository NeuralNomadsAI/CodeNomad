import assert from "node:assert/strict"
import { mkdir, realpath, rm, writeFile } from "node:fs/promises"
import path from "node:path"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"

const post = body => ({
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify(body),
})

async function json(response, status = 200) {
  const res = await response
  const text = await res.text()
  assert.equal(res.status, status, text)
  return JSON.parse(text)
}

let holdRefresh, beforeNativeCreate, beforeRemove, holdPlacement
let refreshes = 0
await withCodenomadRs({
  cli: process.argv[2],
  async onNativeRequest({ method }, _res, url) {
    if (method === "GET" && holdPlacement && url.pathname === `/api/session/${holdPlacement.id}`) {
      const { arrived, release } = holdPlacement
      holdPlacement = undefined
      return async (_status, body) => {
        arrived.resolve(JSON.parse(body).data.location.directory)
        await release.promise
      }
    }
    if (method === "POST" && url.pathname === "/api/worktree/refresh") {
      refreshes++
      await holdRefresh?.()
    }
    if (method === "POST" && url.pathname === "/api/worktree") await beforeNativeCreate?.()
    if (method === "DELETE" && url.pathname === "/api/worktree") await beforeRemove?.()
  },
}, async ({ root, client, git, fetch, openWorkspace, subscribeEvents, signal }) => {
  const repo = path.join(root, "repo")
  const linked = path.join(root, "linked")
  const clone = path.join(root, "clone")
  const subfolder = path.join("packages", "app")
  await mkdir(path.join(repo, subfolder), { recursive: true })
  await git(repo, "init", "-b", "main")
  await git(repo, "config", "user.name", "CodeNomad fixture")
  await git(repo, "config", "user.email", "fixture@example.invalid")
  await writeFile(path.join(repo, subfolder, "base.txt"), "base")
  await git(repo, "add", ".")
  await git(repo, "commit", "-m", "base")
  await git(repo, "worktree", "add", "-b", "agent", linked)
  await writeFile(path.join(linked, "source.txt"), "selected checkout")
  await git(linked, "add", "source.txt")
  await git(linked, "commit", "-m", "selected checkout")
  const sourceHead = await git(linked, "rev-parse", "HEAD")
  await writeFile(path.join(linked, "uncommitted.txt"), "stay here")
  await git(root, "clone", "--no-hardlinks", repo, clone)

  // Create before opening the project, so the move is the first event this tab sees.
  const quiet = await client.session.create({ location: { directory: repo }, title: "Already idle" })
  const workspace = await openWorkspace(repo)
  const api = `${workspace.proxyPath}/api`
  const worktrees = `/api/workspaces/${workspace.id}/worktrees`
  const list = (suffix = "", timeout = 40_000) =>
    json(fetch(worktrees + suffix, { signal: AbortSignal.timeout(timeout) })).catch(cause => {
      throw new Error(`Worktree inventory ${suffix || "display"} failed`, { cause })
    })
  const rootLocation = await client.location.get({ location: { directory: repo } })
  const linkedLocation = await client.location.get({ location: { directory: linked } })
  const cloneLocation = await client.location.get({ location: { directory: clone } })
  assert.equal(linkedLocation.project.id, rootLocation.project.id)
  assert.equal(cloneLocation.project.id, rootLocation.project.id)
  assert.ok((await client.server.info()).version, "the private native connection reports its runtime")
  const proxiedLocation = await json(fetch(`${api}/location`))
  assert.equal(proxiedLocation.project.id, rootLocation.project.id)
  const invalidLocation = await fetch(`${api}/location`, {
    headers: { "x-codenomad-location": encodeURIComponent(JSON.stringify({ directory: repo, workspaceID: "wrk_fixture" })) },
  })
  assert.equal(invalidLocation.status, 400, await invalidLocation.text())

  // Cold linked-directory proxy admission must fit on the default debug runtime stack.
  const linkedPage = await json(fetch(`${api}/session?${new URLSearchParams({ directory: linkedLocation.directory })}`))
  assert.deepEqual(linkedPage.data, [])

  const initial = await list()
  assert.deepEqual(initial.worktrees.map(tree => tree.branch).sort(), ["agent", "main"])
  const source = initial.worktrees.find(tree => tree.branch === "agent")
  const warm = refreshes
  assert.deepEqual(await list(), initial)
  assert.equal(refreshes, warm, "warm display reads reuse the native inventory")
  const events = []
  await subscribeEvents(event => events.push(event))
  await until(() => events.some(event => event.instanceId === workspace.id &&
    event.type === "instance.eventStatus" && event.status === "connected"), "Rust relay connected", 20_000, signal)

  const placement = () => fetch(`${api}/session/${quiet.id}`, { headers: { "x-codenomad-session-placement": "1" } })
  assert.equal((await json(placement())).data.listWorktreeSlug, "root")
  const move = async directory => {
    const start = events.length
    await client.session.move({ sessionID: quiet.id, directory }, { signal })
    await until(() => events.slice(start).some(e => e.instanceId === workspace.id &&
      e.event?.type === "session.moved" && e.event.data.sessionID === quiet.id),
    "the original tab learns of the move", 10_000, signal)
  }
  await move(clone)
  assert.equal((await json(placement(), 403)).reason, "session_located_elsewhere")

  // The clone is still closed. A late reply must not retire a conversation that came back.
  const returning = holdPlacement = {
    id: quiet.id, arrived: Promise.withResolvers(), release: Promise.withResolvers(),
  }
  const reading = placement()
  try {
    assert.equal(await Promise.race([returning.arrived.promise, reading]), cloneLocation.directory)
    await move(repo)
  } finally {
    returning.release.resolve()
  }
  assert.equal((await json(reading)).data.location.directory, rootLocation.directory)

  let entered = false
  const release = Promise.withResolvers()
  holdRefresh = () => { entered = true; return release.promise }
  const held = list("?fresh=true")
  void held.catch(() => {})
  let cloneSession
  const renames = id => events.filter(event => event.instanceId === workspace.id &&
    event.type === "instance.event" && event.event.type === "session.renamed" &&
    event.event.data.sessionID === id).map(event => event.event.data.title)
  try {
    await until(() => entered, "fresh native refresh held", 10_000, signal)
    const linkedSession = await client.session.create({ location: { directory: linked } })
    cloneSession = await client.session.create({ location: { directory: clone } })
    const titles = ["linked rename 1", "linked rename 2"]
    await client.session.update({ sessionID: linkedSession.id, title: titles[0] })
    await client.session.update({ sessionID: cloneSession.id, title: "foreign clone rename" })
    await client.session.update({ sessionID: linkedSession.id, title: titles[1] })
    await until(() => renames(linkedSession.id).length >= 2, "ordered renames during held discovery", 15_000, signal)
    assert.deepEqual(renames(linkedSession.id), titles)
    assert.equal(events.some(event => event.instanceId === workspace.id &&
      event.type === "instance.eventStatus" && event.status === "error"), false)
  } finally {
    holdRefresh = undefined
    release.resolve()
    await held
  }
  const foreign = await fetch(`${api}/session/${cloneSession.id}`)
  assert.equal(foreign.status, 403, await foreign.text())
  // A move into the owned checkout follows the foreign rename in this session's delivery lane.
  await client.session.move({ sessionID: cloneSession.id, directory: linked })
  await until(() => events.some(event => event.instanceId === workspace.id &&
    event.type === "instance.event" && event.event.type === "session.moved" &&
    event.event.data.sessionID === cloneSession.id), "foreign session's routing barrier", 20_000, signal)
  assert.deepEqual(renames(cloneSession.id), [])

  const changeCount = () => events.filter(event => event.type === "workspace.worktreesChanged" &&
    event.workspaceId === workspace.id).length
  // The HTTP response can arrive before its inventory event. Fence the count on the same SSE stream.
  const openAndWaitForStart = async (directory, after) => {
    const opened = await openWorkspace(directory)
    await until(() => events.some(event => event.type === "workspace.started" && event.workspace.id === opened.id),
      `SSE delivers a workspace event after ${after}`, 10_000, signal)
    return opened
  }
  const beforeCreate = changeCount()
  const created = await json(fetch(worktrees, post({ slug: "feature/ui", fromSlug: source.slug })), 201)
  await until(() => changeCount() > beforeCreate, "created worktree publication reaches SSE", 10_000, signal)
  const checkout = created.registeredDirectory
  assert.equal(path.dirname(checkout), path.join(await realpath(repo), ".codenomad", "worktrees"))
  assert.equal(await git(checkout, "symbolic-ref", "--short", "HEAD"), "feature/ui")
  assert.equal(await git(checkout, "rev-parse", "HEAD"), sourceHead)
  assert.equal(await git(checkout, "status", "--porcelain"), "")
  assert.match(await git(linked, "status", "--porcelain"), /uncommitted/)
  assert.ok(await git(repo, "check-ignore", checkout))
  assert.ok((await list()).worktrees.some(tree => tree.slug === created.slug), "create is visible immediately")

  const other = await openAndWaitForStart(linked, "the post-create inventory read")
  const changes = changeCount()
  await git(checkout, "branch", "-m", "feature/renamed")
  const renameScan = refreshes
  let renameEntered = false
  const releaseRename = Promise.withResolvers()
  holdRefresh = () => { renameEntered = true; return releaseRename.promise }
  const pendingRename = list("?fresh=true")
  void pendingRename.catch(() => {})
  let renamed
  try {
    await until(() => renameEntered, "fresh rename scan held", 10_000, signal)
    assert.equal((await list("", 5_000)).worktrees.find(tree => tree.slug === created.slug)?.branch, "feature/ui",
      "display serves its last snapshot while the rename scan is pending")
  } finally {
    holdRefresh = undefined
    releaseRename.resolve()
    renamed = await pendingRename
  }
  assert.equal(renamed.worktrees.find(tree => tree.branch === "feature/renamed")?.slug, created.slug)
  await until(() => changeCount() > changes, "new branch name published", 10_000, signal)
  await list("?fresh=true")
  const nested = await openAndWaitForStart(path.join(repo, subfolder), "the unchanged refresh")
  assert.equal(changeCount(), changes + 1, "an unchanged refresh publishes no second inventory event")
  assert.ok(refreshes - renameScan <= 4, "native worktree events don't start a refresh loop")

  await json(fetch(worktrees, post({ slug: "agent" })), 400)
  assert.equal((await list("?fresh=true")).worktrees.length, 3)
  const gitInventory = () => git(repo, "worktree", "list", "--porcelain")
  const beforeConflict = await gitInventory()
  const collision = "attach-conflict"
  let inserted = false, rollbackReached = false
  beforeNativeCreate = async () => {
    // Rust already decided this was a new branch. Create the ref before the
    // detached checkout returns, so git switch -c must fail on attachment.
    await git(repo, "branch", collision, "HEAD")
    inserted = true
  }
  beforeRemove = async () => {
    assert.match(await gitInventory(), /worktree .*[/\\]attach-conflict\r?\nHEAD [a-f0-9]+\r?\ndetached\b/)
    rollbackReached = true
  }
  try {
    const error = await json(fetch(worktrees, post({ slug: collision })), 409)
    assert.equal(error.error, "Unable to attach the branch")
    assert.ok(rollbackReached, "Rust requests deletion after the attachment failure")
    assert.equal(await gitInventory(), beforeConflict, "the failed attachment leaves no checkout")
    assert.equal(await git(repo, "rev-parse", `refs/heads/${collision}`), await git(repo, "rev-parse", "HEAD"))
  } finally {
    beforeNativeCreate = beforeRemove = undefined
    if (inserted) await git(repo, "branch", "-d", collision)
  }
  const nestedList = await json(fetch(`/api/workspaces/${nested.id}/worktrees`))
  assert.equal(nestedList.worktrees.find(tree => tree.slug === created.slug)?.directory, path.join(checkout, subfolder))
  const linkedList = await json(fetch(`/api/workspaces/${other.id}/worktrees`))
  assert.equal(linkedList.defaultDirectory, initial.defaultDirectory)
  assert.equal(linkedList.worktrees.find(tree => tree.branch === "main")?.removable, false)

  const first = await client.session.create({ location: { directory: repo }, title: "Family root" })
  const seed = await client.session.create({ location: { directory: repo }, title: "Family child" })
  const exported = await client.session.export({ sessionID: seed.id })
  await client.session.remove({ sessionID: seed.id })
  const child = await client.session.import({
    ...exported, location: { directory: repo }, info: { ...exported.info, parentID: first.id },
  })
  assert.equal(child.parentID, first.id)
  const ids = [first.id, child.id]
  const placements = async directory => {
    for (const sessionID of ids) {
      const session = await client.session.get({ sessionID })
      assert.equal(await realpath(session.location.directory), await realpath(directory))
    }
  }
  const moved = await json(fetch(`/api/workspaces/${workspace.id}/sessions/${child.id}/worktree`,
    post({ worktreeSlug: created.slug })))
  assert.equal(moved.rootSessionId, first.id)
  assert.deepEqual(moved.sessionIds, ids)
  assert.equal(moved.worktreeSlug, created.slug)
  await placements(checkout)

  const remove = () => fetch(`${worktrees}/${created.slug}`, { method: "DELETE", signal: AbortSignal.timeout(60_000) })
  const dirtyFile = path.join(checkout, "dirty.txt")
  await writeFile(dirtyFile, "preserve this")
  const dirty = await remove()
  assert.equal(dirty.status, 409, await dirty.text())
  await placements(checkout)
  await rm(dirtyFile)

  let observedEvacuation
  beforeRemove = async () => {
    try {
      await placements(repo)
      // Make Git refuse removal after the clean preflight and evacuation.
      // The physical checkout identity remains valid for rollback.
      await writeFile(dirtyFile, "preserve this late edit")
      observedEvacuation = true
    } catch (error) {
      observedEvacuation = error
      throw error
    }
  }
  let rollbackFailure
  try {
    const refused = await remove()
    assert.equal(observedEvacuation, true, "CodeNomad evacuates the family before native delete")
    assert.equal(refused.ok, false, "Git refuses removal of its dirty checkout")
    assert.equal(await realpath(checkout), checkout)
    try { await placements(checkout) } catch (cause) {
      rollbackFailure = new Error(`Family was not restored after refusal (HTTP ${refused.status}: ${await refused.text()})`, { cause })
    }
  } finally {
    beforeRemove = undefined
    await rm(dirtyFile, { force: true })
  }

  const removed = await remove()
  assert.equal(removed.status, 204, await removed.text())
  await assert.rejects(realpath(checkout), { code: "ENOENT" })
  assert.equal(await git(repo, "rev-parse", "refs/heads/feature/renamed"), sourceHead)
  assert.ok(!(await list()).worktrees.some(tree => tree.slug === created.slug), "removed worktree stays absent")
  await placements(repo)

  for (const name of ["detached-one", "detached-two"]) {
    await git(repo, "worktree", "add", "--detach", path.join(root, name), "HEAD")
  }
  const detached = (await list("?fresh=true")).worktrees.filter(tree => !tree.branch)
  assert.equal(detached.length, 2)
  assert.notEqual(detached[0].slug, detached[1].slug)
  if (rollbackFailure) throw rollbackFailure
})

console.log("PASS native location, family placement and rollback, Git worktree policy, inventory and relay")
