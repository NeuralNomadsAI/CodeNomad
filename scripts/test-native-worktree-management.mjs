import assert from "node:assert/strict"
import { readFile, realpath, rm, stat, writeFile } from "node:fs/promises"
import path from "node:path"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { git, initRepository, request } from "./fixtures/workspaces-native.mjs"

let repo, external, clone, sourceHead, hold, refreshes = 0
const app = path.join("packages", "app")
await withCodenomadRs({
  cli: process.argv[2], git: false,
  async prepare({ root, env }) {
    repo = path.join(root, "worktree-policy")
    external = path.join(root, "agent-created")
    clone = path.join(root, "independent-clone")
    await initRepository(env, repo, path.join(app, "base.txt"))
    git(env, repo, "worktree", "add", "-b", "agent", external)
    await writeFile(path.join(external, "source.txt"), "selected checkout")
    git(env, external, "add", "source.txt")
    git(env, external, "commit", "-m", "selected checkout")
    sourceHead = git(env, external, "rev-parse", "HEAD")
    await writeFile(path.join(external, "uncommitted.txt"), "stay here")
    git(env, root, "clone", "--no-hardlinks", repo, clone)
  },
  async onNativeRequest(req, _res, url) {
    if (req.method === "POST" && url.pathname === "/api/worktree/refresh") {
      refreshes++
      if (hold) {
        hold.arrived.resolve()
        await hold.release.promise
      }
    }
  },
}, async ({ root, env, client, openWorkspace, subscribeEvents, fetch, signal }) => {
  const native = { signal }
  const repoLocation = await client.location.get({ location: { directory: repo } }, native)
  await client.location.get({ location: { directory: external } }, native)
  const cloneLocation = await client.location.get({ location: { directory: clone } }, native)
  assert.equal(cloneLocation.project.id, repoLocation.project.id)
  const registered = await client.worktree.list({ projectID: repoLocation.project.id }, native)
  const registeredPaths = await Promise.all(registered.map(entry => realpath(entry.directory)))
  assert.ok(registeredPaths.includes(await realpath(external)), "opening the Location registers the linked checkout")
  const workspace = await openWorkspace(repo)
  const base = `/api/workspaces/${workspace.id}/worktrees`
  const list = (suffix = "") => request(fetch, `${base}${suffix}`)
  const create = (slug, fromSlug, status = 201) => request(fetch, base, {
    method: "POST", body: { slug, fromSlug }, status,
  })
  const remove = async (slug, status) => {
    const response = await fetch(`${base}/${slug}?force=false`, { method: "DELETE", signal: AbortSignal.timeout(60_000) })
    assert.equal(response.status, status, await response.text())
  }
  const members = async catalogue => (await Promise.all(catalogue.worktrees.map(tree => realpath(tree.registeredDirectory)))).sort()
  const expected = (await Promise.all([repo, external].map(directory => realpath(directory)))).sort()
  const events = []
  await subscribeEvents(event => events.push(event))
  const wait = (fn, label) => until(fn, label, 15_000, signal)
  await wait(() => events.some(event => event.type === "instance.eventStatus" &&
    event.instanceId === workspace.id && event.status === "connected"), "Rust relay connection")
  const renames = () => events.filter(event => event.type === "instance.event" &&
    event.instanceId === workspace.id && event.event.type === "session.renamed")
    .map(event => event.event.data.title)
  const bringCloneToRoot = async session => {
    // The arrival fences preceding renames on this session's relay queue.
    const after = events.length
    await client.session.move({ sessionID: session.id, directory: workspace.location.directory }, native)
    await wait(() => events.slice(after).some(event => event.type === "instance.event" && event.instanceId === workspace.id &&
      event.event.type === "session.moved" && event.event.data.sessionID === session.id), "clone session arrives")
  }

  // Neither CodeNomad inventory read has run. The relay uses the native registrations
  // from opening the Locations and checks that they share this local Git root.
  const linkedSession = await client.session.create({ location: { directory: external } }, native)
  const earlyClone = await client.session.create({ location: { directory: clone } }, native)
  await client.session.update({ sessionID: earlyClone.id, title: "foreign-before-discovery" }, native)
  await client.session.update({ sessionID: linkedSession.id, title: "linked-before-discovery" }, native)
  await wait(() => renames().includes("linked-before-discovery"), "linked checkout is registered without discovery")
  await bringCloneToRoot(earlyClone)
  assert.deepEqual(renames(), ["linked-before-discovery"])
  assert.equal(refreshes, 0, "registered event ownership does not invoke worktree discovery")
  await client.session.remove({ sessionID: earlyClone.id }, native)

  assert.deepEqual(await members(await list()), expected)
  const initial = await list("?fresh=true")
  assert.deepEqual(await members(initial), expected)
  const source = initial.worktrees.find(entry => entry.branch === "agent")
  assert.ok(source)

  hold = { arrived: Promise.withResolvers(), release: Promise.withResolvers() }
  const pending = list("?fresh=true")
  let cloneSession
  try {
    await Promise.race([hold.arrived.promise, pending.then(() => assert.fail("Discovery was not held"))])
    cloneSession = await client.session.create({ location: { directory: clone } }, native)
    await client.session.update({ sessionID: cloneSession.id, title: "foreign-clone" }, native)
    await client.session.update({ sessionID: linkedSession.id, title: "ordered-first" }, native)
    await client.session.update({ sessionID: linkedSession.id, title: "ordered-second" }, native)
    await wait(() => renames().includes("ordered-second"), "linked events while discovery is held")
    assert.ok(!events.some(event => event.type === "instance.eventStatus" &&
      event.instanceId === workspace.id && event.status === "error"))
  } finally {
    hold.release.resolve()
    hold = undefined
    await pending
  }
  await bringCloneToRoot(cloneSession)
  assert.deepEqual(renames(), ["linked-before-discovery", "ordered-first", "ordered-second"])

  const created = await create("feature/ui", source.slug)
  const directory = created.registeredDirectory
  assert.equal(path.resolve(path.dirname(directory)), path.resolve(path.join(repo, ".codenomad", "worktrees")))
  assert.equal(created.branch, "feature/ui")
  assert.equal(git(env, directory, "symbolic-ref", "--short", "HEAD"), "feature/ui")
  assert.equal(git(env, directory, "rev-parse", "HEAD"), sourceHead)
  assert.equal(git(env, directory, "status", "--porcelain"), "")
  assert.equal(await readFile(path.join(external, "uncommitted.txt"), "utf8"), "stay here")
  await assert.rejects(stat(path.join(directory, "uncommitted.txt")), { code: "ENOENT" })
  assert.ok(git(env, repo, "check-ignore", directory))
  assert.ok((await list()).worktrees.some(entry => entry.slug === created.slug), "warm read sees the created checkout")

  git(env, directory, "branch", "-m", "feature/renamed")
  const renamed = (await list("?fresh=true")).worktrees.find(entry => entry.branch === "feature/renamed")
  assert.equal(renamed.slug, created.slug)
  const before = git(env, repo, "worktree", "list", "--porcelain")
  assert.match((await create("agent", undefined, 400)).error, /already checked out/i)
  assert.equal(git(env, repo, "worktree", "list", "--porcelain"), before)

  const nested = await openWorkspace(path.join(repo, app))
  const nestedList = await request(fetch, `/api/workspaces/${nested.id}/worktrees?fresh=true`)
  assert.equal(path.resolve(nestedList.worktrees.find(entry => entry.slug === created.slug).directory),
    path.resolve(path.join(directory, app)))
  const linked = await openWorkspace(external)
  const fromLinked = await request(fetch, `/api/workspaces/${linked.id}/worktrees?fresh=true`)
  assert.equal(fromLinked.defaultDirectory, initial.defaultDirectory)
  assert.equal(fromLinked.worktrees.find(entry => entry.branch === "main").removable, false)

  await writeFile(path.join(directory, "dirty.txt"), "keep")
  await remove(created.slug, 409)
  assert.equal(await readFile(path.join(directory, "dirty.txt"), "utf8"), "keep")
  await rm(path.join(directory, "dirty.txt"))
  await remove(created.slug, 204)
  await assert.rejects(stat(directory), { code: "ENOENT" })
  assert.equal(git(env, repo, "rev-parse", "refs/heads/feature/renamed"), sourceHead)
  for (let index = 0; index < 2; index++) {
    const survivors = await list()
    assert.ok(!survivors.worktrees.some(entry => entry.slug === created.slug))
    assert.deepEqual(await members(survivors), expected, "warm inventory returns to the pre-create directories")
  }

  for (const name of ["detached-one", "detached-two"]) {
    git(env, repo, "worktree", "add", "--detach", path.join(root, name), "HEAD")
  }
  const detached = (await list("?fresh=true")).worktrees.filter(entry => !entry.branch)
  assert.equal(detached.length, 2)
  assert.notEqual(detached[0].slug, detached[1].slug)
})

console.log("PASS real worktree inventory, selected HEAD, checkout lifecycle, warm mutation visibility and independent ordered event relay")
