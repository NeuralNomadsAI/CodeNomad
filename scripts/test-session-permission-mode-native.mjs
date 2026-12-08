import assert from "node:assert/strict"
import { mkdir, readFile, writeFile } from "node:fs/promises"
import path from "node:path"
import { isDeepStrictEqual } from "node:util"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { git, request } from "./fixtures/workspaces-native.mjs"

const rule = (action, resource, effect) => ({ action, resource, effect })
const config = [rule("read", "*", "allow"), rule("shell", "*", "allow"), rule("shell", "rm *", "deny")]
const expected = [rule("edit", "*", "ask"), rule("shell", "*", "ask"), rule("shell", "*", "ask"), config[2]]
const initial = rule("external_directory", "*", "deny")
const appended = rule("read", "other.txt", "deny")
let configPath, linkedDirectory, gate, childObservation, createConfigReads
let holdEvents, checkPrompt

await withCodenomadRs({
  cli: process.argv[2],
  routeTrace: true,
  beforeNativeEventChunk: () => holdEvents?.promise,
  async prepare({ root, configDirectory, env }) {
    configPath = path.join(configDirectory, "opencode.json")
    await writeFile(configPath, JSON.stringify({ permissions: config }))
    linkedDirectory = path.join(root, "permission-checkout")
    git(env, root, "init", "--quiet", "--template=", "-b", "main")
    git(env, root, "commit", "--allow-empty", "-m", "Permission fixture")
    git(env, root, "worktree", "add", "-b", "permission-target", linkedDirectory)
  },
  async onNativeRequest(req, _res, url) {
    if (checkPrompt && req.method === "POST" && url.pathname === checkPrompt.path) {
      await checkPrompt.check()
    }
    if (createConfigReads && req.method === "GET" && url.pathname === "/api/config") {
      createConfigReads.push(url.searchParams.get("location[directory]"))
    }
    if (childObservation && req.method === "GET" && url.pathname.startsWith("/api/session/")) {
      const observation = childObservation
      if (url.pathname === `/api/session/${await observation.childID}` &&
          (++observation.reads === (observation.holdAt ?? 1) || observation.holdAll)) {
        await observation.release.promise
      }
    }
    if (!gate || url.pathname !== `/api/session/${gate.sessionID}`) return
    if (req.method === "PATCH") {
      gate.dispatched++
      if (gate.dispatched === 1) {
        gate.arrived.resolve()
        await gate.release.promise
      }
    }
  },
}, async ({ client, root, openWorkspace, fetch, subscribeEvents, serverStdout, signal }) => {
  const native = { signal }
  const a = await openWorkspace()
  const b = await openWorkspace()
  const location = a.location
  const otherDirectory = path.join(root, "other")
  await mkdir(otherDirectory)
  const other = await client.location.get({ location: { directory: otherDirectory } }, native)
  const events = []
  await subscribeEvents(event => events.push(event))
  const wait = (fn, label) => until(fn, label, 15_000, signal)
  await wait(() => events.some(event => event.type === "instance.eventStatus" &&
    event.instanceId === a.id && event.status === "connected"), "native event bridge")
  const observed = (type, sessionID, after, data = () => true) => wait(() => events.slice(after).find(event =>
    event.type === "instance.event" && event.instanceId === a.id && event.event.type === type &&
    (!sessionID || event.event.data.sessionID === sessionID) && data(event.event.data)), `${type} for ${sessionID ?? "configuration"}`)

  const modeRoute = (workspace, session) => `/api/workspaces/${workspace.id}/sessions/${session.id}/permission-mode`
  const getMode = (workspace, session) => request(fetch, modeRoute(workspace, session))
  const setMode = async (workspace, session, mode) =>
    (await request(fetch, modeRoute(workspace, session), { method: "PUT", body: { mode } })).mode
  const setDefault = value => request(fetch, "/api/storage/config/ui", {
    method: "PATCH", body: { settings: { newConversationPermissions: value } },
  })
  const create = async (body = {}, query = "") =>
    (await request(fetch, `${a.proxyPath}/api/session${query}`, { method: "POST", body })).data
  const load = session => client.session.get({ sessionID: session.id }, native)
  const perms = async session => (await load(session)).permissions
  const permission = (session, action, resource, extra = {}) => client.permission.create({
    sessionID: session.id, action, resources: [resource], agent: "build", ...extra,
  }, native)
  const reply = (session, requestID, decision) => client.permission.reply({ sessionID: session.id, requestID, decision }, native)
  const assertEffect = async (session, action, resource, effect) =>
    assert.equal((await permission(session, action, resource)).effect, effect, `${action}: ${resource}`)
  const childOf = (parent, permissions) =>
    client.session.create({ location, parentID: parent.id, ...(permissions ? { permissions } : {}) }, native)
  const configEdit = async rules => {
    await writeFile(configPath, JSON.stringify({ permissions: rules }))
    await wait(async () => (await client.config.get({ location }, native)).some(entry =>
      entry.type === "document" && isDeepStrictEqual(entry.info.permissions, rules)), "root Location loads the edited permission rules")
  }
  const proxyFork = async session => (await request(fetch, `${a.proxyPath}/api/session/${session.id}/fork`, {
    method: "POST", body: {},
  })).data
  const refuseRemoval = async session => {
    const body = await request(fetch, modeRoute(b, session), {
      method: "PUT", body: { mode: "autonomous" }, status: 409,
    })
    assert.equal(body.code, "PERMISSION_BLOCK_UNVERIFIED")
  }
  const addHistory = async (session, id) => {
    const exported = await client.session.export({ sessionID: session.id }, native)
    await client.session.remove({ sessionID: session.id }, native)
    await client.session.import({ ...exported, location, messages: [{
      id, type: "user", text: "Fork fixture", time: { created: session.time.created },
    }] }, native)
  }
  const send = async session => {
    await request(fetch, `${a.proxyPath}/api/session/${session.id}/prompt`, {
      method: "POST", body: { text: "Permission mode fixture", model: { providerID: "fixture", id: "fixture" } },
    })
    await client.session.wait({ sessionID: session.id }, native)
  }
  const state = path.join(root, "identity.data", "state.yaml")
  const recorded = async session => (await readFile(state, "utf8")).includes(session.id)

  const defaultRoot = await create()
  assert.deepEqual(defaultRoot.permissions ?? [], [])
  assert.equal((await getMode(a, defaultRoot)).mode, "autonomous")
  const localDeny = rule("shell", "echo blocked", "deny")
  const refuseCallerRules = () => request(fetch, `${a.proxyPath}/api/session`, {
    method: "POST", body: { location, permissions: [localDeny] }, status: 501,
  })
  await refuseCallerRules()
  const original = await client.session.create({ location, permissions: [initial] }, native)
  await addHistory(original, "msg_permission_fixture")
  await setDefault("supervised")
  const created = await create()
  assert.deepEqual(created.permissions, expected)
  assert.equal((await getMode(b, created)).mode, "supervised")
  assert.equal((await getMode(b, defaultRoot)).mode, "autonomous")
  await assertEffect(created, "shell", "rm fixture", "deny")
  await assertEffect(created, "read", "fixture.txt", "allow")

  await refuseCallerRules()
  const seeded = await client.session.create({ location, permissions: [localDeny] }, native)
  assert.equal(await setMode(a, seeded, "supervised"), "supervised")
  await assertEffect(seeded, "shell", localDeny.resource, "deny")
  assert.equal(await setMode(a, seeded, "autonomous"), "autonomous")
  assert.deepEqual(await perms(seeded), [localDeny])
  await setMode(a, seeded, "supervised")
  await assertEffect(seeded, "shell", localDeny.resource, "deny")

  const after = events.length
  assert.deepEqual(await Promise.all([a, b].map(workspace => setMode(workspace, original, "supervised"))), ["supervised", "supervised"])
  const managed = [initial, ...expected]
  assert.deepEqual((await observed("session.permissions", original.id, after)).event.data.permissions, managed)
  assert.deepEqual(await perms(original), managed)
  const child = await childOf(original)
  const fork = await client.session.fork({ sessionID: original.id }, native)
  const copied = await proxyFork(original)
  assert.ok(await recorded(copied), "the proxy records the fork's copied block before responding")
  assert.equal(fork.fork?.sessionID, original.id)
  for (const session of [child, fork, copied]) {
    assert.deepEqual(session.permissions, managed)
    assert.equal((await getMode(b, session)).mode, "supervised")
  }
  const secondChild = await childOf(original)
  assert.equal(await setMode(b, secondChild, "autonomous"), "autonomous")
  assert.deepEqual(await perms(secondChild), managed)
  assert.deepEqual(await perms(original), [initial])
  assert.deepEqual((await childOf(original)).permissions, [initial])

  await setMode(a, original, "supervised")
  const saved = await permission(original, "shell", "echo saved", { save: ["echo saved"] })
  assert.equal(saved.effect, "ask")
  await reply(original, saved.id, "always")
  await assertEffect(original, "shell", "echo saved", "allow")
  const pending = await permission(original, "edit", path.join(root, "fixture.txt"))
  assert.equal(pending.effect, "ask")
  await client.session.update({ sessionID: original.id, permissions: [...managed, appended] }, native)
  assert.equal(await setMode(b, original, "autonomous"), "autonomous")
  assert.deepEqual(await perms(original), [initial, appended])
  assert.deepEqual(await perms(child), managed)
  assert.equal((await getMode(a, child)).mode, "autonomous")
  assert.ok((await client.permission.list({ sessionID: original.id }, native)).some(entry => entry.id === pending.id))
  await reply(original, pending.id, "reject")
  const forkOnly = rule("read", "fork-only.txt", "deny")
  await client.session.update({ sessionID: copied.id, permissions: [...managed, forkOnly] }, native)
  assert.equal(await setMode(b, copied, "autonomous"), "autonomous")
  assert.deepEqual(await perms(copied), [initial, forkOnly])
  assert.deepEqual(await perms(original), [initial, appended], "changing the fork leaves its source untouched")

  const raceSession = await client.session.create({ location, permissions: [initial, appended] }, native)
  gate = { sessionID: raceSession.id, arrived: Promise.withResolvers(), release: Promise.withResolvers(), dispatched: 0 }
  const changing = setMode(a, raceSession, "supervised")
  const proxyDeny = rule("shell", "echo proxy-race", "deny")
  let patch
  try {
    await Promise.race([gate.arrived.promise, changing.then(() => assert.fail("Mode write did not reach native dispatch"))])
    // The held native write owns the lock. Rust observes the second PATCH
    // polling that lock before we release it, regardless of placement latency.
    const traceStart = serverStdout().length
    patch = request(fetch, `${b.proxyPath}/api/session/${raceSession.id}`, {
      method: "PATCH", body: { permissions: [initial, appended, proxyDeny] }, status: 204,
    })
    await Promise.race([
      wait(() => serverStdout().slice(traceStart).includes("route-trace permission PATCH lock pending"),
        "the second PATCH waits for the permission lock"),
      patch.then(() => assert.fail("the second PATCH finished while the mode write held the lock")),
    ])
    assert.equal(gate.dispatched, 1)
  } finally {
    gate.release.resolve()
    await Promise.allSettled([changing, patch])
    gate = undefined
  }
  assert.equal(await changing, "supervised")
  await patch
  assert.deepEqual(await perms(raceSession), [initial, appended, proxyDeny])
  await assertEffect(raceSession, "shell", proxyDeny.resource, "deny")

  let start = events.length
  const inherited = await childOf(created)
  await observed("session.created", inherited.id, start)
  await wait(() => recorded(inherited), "the child permission block is recorded before the config edit")
  const deny = rule("shell", "echo refresh-fixture", "deny")
  const refreshed = [...expected, deny]
  start = events.length
  await configEdit([...config, deny])
  for (const session of [created, inherited]) {
    await observed("session.permissions", session.id, start, data => isDeepStrictEqual(data.permissions, refreshed))
    assert.deepEqual(await perms(session), refreshed)
    await assertEffect(session, "shell", deny.resource, "deny")
  }
  start = events.length
  const explicit = await childOf(created, await perms(created))
  await wait(() => recorded(explicit), "native child copy recorded")
  await client.session.update({ sessionID: created.id, title: "Renamed after child creation" }, native)
  await observed("session.created", explicit.id, start)
  assert.equal(await setMode(b, explicit, "autonomous"), "autonomous")
  assert.deepEqual(await perms(created) ?? [], [], "switching the child removes the root's refreshed managed block")
  assert.deepEqual(await perms(explicit), explicit.permissions)
  await assertEffect(explicit, "shell", deny.resource, "deny")
  const ask = await permission(explicit, "shell", "echo explicitly configured")
  assert.equal(ask.effect, "ask")
  await reply(explicit, ask.id, "reject")

  await send(explicit)
  await configEdit(config)
  const directFork = await proxyFork(explicit)
  assert.deepEqual(directFork.permissions, explicit.permissions)
  assert.ok(await recorded(directFork), "proxy fork is recorded before its response")
  await refuseRemoval(directFork)
  await assertEffect(directFork, "shell", deny.resource, "deny")
  const history = async session =>
    (await client.session.export({ sessionID: session.id }, native)).messages.map(({ id, ...message }) => message)
  const sourceHistory = await history(directFork)
  assert.ok(sourceHistory.some(message => message.type === "user" && message.text === "Permission mode fixture"))
  start = events.length
  // Hold relay and observer reads until the fork's later write is visible.
  const forkID = Promise.withResolvers()
  const forkObservation = { childID: forkID.promise, reads: 0, holdAll: true, release: Promise.withResolvers() }
  childObservation = forkObservation
  let nativeFork
  try {
    nativeFork = await client.session.fork({ sessionID: directFork.id }, native)
    forkID.resolve(nativeFork.id)
    await wait(() => Date.now() > nativeFork.time.created, "the fork rename will have a later timestamp")
    await client.session.update({ sessionID: nativeFork.id, title: "Renamed after forking" }, native)
    const updatedFork = await load(nativeFork)
    assert.equal(updatedFork.time.created, nativeFork.time.created)
    assert.ok(updatedFork.time.updated > updatedFork.time.created, "the fork has a persisted later write")
  } finally {
    forkID.resolve()
    forkObservation.release.resolve()
    childObservation = undefined
  }
  await observed("session.forked", nativeFork.id, start)
  await wait(() => serverStdout().includes(`route-trace permission fork refresh complete ${nativeFork.id}\n`),
    "native fork observer finishes refreshing the copied permissions")
  assert.ok(await recorded(nativeFork), "native fork of an unowned copy recorded")
  assert.deepEqual(await history(nativeFork), sourceHistory, "the native fork copies the source messages")
  assert.deepEqual(await perms(nativeFork), directFork.permissions)
  const additive = rule("shell", "echo additive fork refresh", "deny")
  const copiedRules = [...directFork.permissions, additive]
  start = events.length
  holdEvents = Promise.withResolvers()
  let promptChecked = false
  checkPrompt = {
    path: `/api/session/${nativeFork.id}/prompt`,
    async check() {
      assert.deepEqual(await perms(nativeFork), copiedRules, "the prompt reaches OpenCode with the new deny persisted")
      await assertEffect(nativeFork, additive.action, additive.resource, "deny")
      promptChecked = true
    },
  }
  try {
    await configEdit([...config, additive])
    assert.deepEqual(await perms(nativeFork), directFork.permissions, "the held config event has not refreshed the fork")
    await send(nativeFork)
    assert.ok(promptChecked, "the native prompt dispatch was observed")
  } finally {
    checkPrompt = undefined
    holdEvents.resolve()
    holdEvents = undefined
  }
  await observed("config.updated", undefined, start)
  assert.deepEqual(await perms(nativeFork), copiedRules, "refresh appends exactly one deny and preserves the full copy")
  for (const entry of [deny, additive]) await assertEffect(nativeFork, "shell", entry.resource, "deny")
  await refuseRemoval(nativeFork)
  assert.equal(await setMode(a, nativeFork, "supervised"), "supervised")
  // The new managed block projects configuration first, then the copied edit and shell rules.
  const managedBlock = [...expected, additive, ...copiedRules]
  assert.deepEqual(await perms(nativeFork), [...copiedRules, ...managedBlock])
  assert.equal(await setMode(a, nativeFork, "autonomous"), "supervised")
  assert.deepEqual(await perms(nativeFork), copiedRules)
  await refuseRemoval(nativeFork)

  const untrackedSource = await client.session.create({ location, permissions: managed }, native)
  await addHistory(untrackedSource, "msg_untracked_fork_fixture")
  assert.ok(!await recorded(untrackedSource))
  start = events.length
  // The observer rereads the source under the provenance locks. A mode read
  // takes the same source lock, so it cannot finish before the check settles.
  const sourceObservation = { childID: untrackedSource.id, reads: 0, holdAt: 2, release: Promise.withResolvers() }
  childObservation = sourceObservation
  let untracked
  try {
    untracked = await client.session.fork({ sessionID: untrackedSource.id }, native)
    await observed("session.forked", untracked.id, start)
    await wait(() => sourceObservation.reads >= 2, "the observer rereads the untracked source under lock")
    sourceObservation.release.resolve()
    assert.equal((await getMode(a, untrackedSource)).mode, "autonomous")
  } finally {
    sourceObservation.release.resolve()
    childObservation = undefined
  }
  assert.deepEqual(untracked.permissions, managed)
  assert.ok(!await recorded(untracked))
  await send(untracked)
  const { data: messages } = await client.message.list({ sessionID: untracked.id, limit: 10 }, native)
  assert.ok(messages.some(message => message.type === "assistant" &&
    message.content.some(part => part.type === "text" && part.text.includes("FIXTURE_ANSWER"))))
  await refuseRemoval(untracked)
  assert.deepEqual(await perms(untracked), managed)
  assert.ok(!await recorded(untracked), "sending must not claim the fork's copied rules")

  const renameBeforeObservation = async (source, childID, permissions) => {
    assert.ok(await recorded(source))
    const observation = { childID, reads: 0, release: Promise.withResolvers() }
    childObservation = observation
    try {
      const child = await client.session.create({ id: childID, location, parentID: source.id, permissions }, native)
      assert.equal(child.id, childID)
      await wait(() => observation.reads === 1, "the permission observer is held at its initial child read")
      assert.ok((await load(source)).time.updated <= child.time.created)
      await wait(() => Date.now() > child.time.created, "the rename will have a later timestamp")
      await client.session.update({ sessionID: source.id, title: "Renamed after child creation" }, native)
      const renamed = await load(source)
      assert.ok(renamed.time.updated > child.time.created)
      assert.deepEqual(renamed.permissions, source.permissions)
      assert.deepEqual(await perms(child), permissions)
      observation.release.resolve()
      // The second child read is under both locks; reading the source mode
      // takes the same lock and waits for the provenance check to settle.
      await wait(() => observation.reads >= 2, "the observer rereads the child under lock")
      assert.equal((await getMode(a, source)).mode, "supervised")
      return child
    } finally {
      observation.release.resolve()
      childObservation = undefined
    }
  }

  const staleSource = await create()
  const staleChild = await renameBeforeObservation(staleSource, "ses_stale_source_child", staleSource.permissions)
  assert.ok(!await recorded(staleChild), "the later source timestamp invalidates the otherwise matching copy")

  const distinctSource = await create()
  const explicitDeny = rule("shell", "echo independent deny", "deny")
  const distinctRules = [...distinctSource.permissions, explicitDeny]
  const distinct = await renameBeforeObservation(distinctSource, "ses_distinct_rules_child", distinctRules)
  assert.equal(await setMode(b, distinct, "autonomous"), "autonomous")
  assert.equal((await getMode(a, distinctSource)).mode, "autonomous")
  assert.deepEqual(await perms(distinct), distinctRules)
  await assertEffect(distinct, "shell", explicitDeny.resource, "deny")

  await configEdit(config)
  await client.location.reload({ location }, native)
  assert.equal((await getMode(a, inherited)).mode, "autonomous")
  assert.equal(await setMode(a, inherited, "supervised"), "supervised")
  assert.equal((await getMode(a, created)).mode, "supervised")

  // Both inserted denies stay in the base and are projected into the managed block.
  const inserted = [rule("shell", "echo inserted", "deny"), rule("edit", path.join(root, "private.txt"), "deny")]
  const beforeProjection = [...inserted, ...expected, appended]
  const afterProjection = [...inserted, ...expected, ...inserted, appended]
  start = events.length
  holdEvents = Promise.withResolvers()
  try {
    await client.session.update({ sessionID: created.id, permissions: beforeProjection }, native)
    const unprojected = await permission(created, inserted[0].action, inserted[0].resource)
    assert.equal(unprojected.effect, "ask")
    await reply(created, unprojected.id, "reject")
  } finally {
    holdEvents.resolve()
    holdEvents = undefined
  }
  const originalEvent = await observed("session.permissions", created.id, start,
    data => isDeepStrictEqual(data.permissions, beforeProjection))
  await observed("session.permissions", created.id, events.indexOf(originalEvent) + 1,
    data => isDeepStrictEqual(data.permissions, afterProjection))
  assert.deepEqual(await perms(created), afterProjection)
  for (const entry of inserted) await assertEffect(created, entry.action, entry.resource, "deny")
  assert.equal(await setMode(a, created, "autonomous"), "autonomous")
  assert.deepEqual(await perms(created), [...inserted, appended])

  start = events.length
  await client.session.remove({ sessionID: explicit.id }, native)
  await observed("session.deleted", explicit.id, start)
  await wait(async () => !await recorded(explicit), "permission copy removed on deletion")

  const query = `?${new URLSearchParams(location)}`
  const refused = await request(fetch, `${a.proxyPath}/api/session${query}`, {
    method: "POST", body: { location: { directory: other.directory } }, status: 403,
  })
  assert.equal(refused.error, "Location does not belong to workspace")
  for (const [body, selector] of [[{ location }, query], [{ location }, ""], [{}, query]]) {
    const session = await create(body, selector)
    assert.deepEqual(session.location, location)
    assert.equal((await getMode(a, session)).mode, "supervised")
  }

  const checkout = await client.location.get({ location: { directory: linkedDirectory } }, native)
  const target = { directory: checkout.directory }
  assert.notDeepEqual(target, location)
  // A body-only linked Location conflicts with the effective query Location (the opened root).
  await request(fetch, `${a.proxyPath}/api/session`, { method: "POST", body: { location: target }, status: 403 })
  createConfigReads = []
  const placed = await create({ location: target }, `?${new URLSearchParams(target)}`)
  assert.ok(createConfigReads.includes(target.directory), "creation reads the permission configuration at the selected checkout")
  createConfigReads = undefined
  const nativePlacement = await load(placed)
  assert.deepEqual(nativePlacement.location, target)
  assert.deepEqual(nativePlacement.permissions, expected)
  assert.equal((await getMode(a, placed)).mode, "supervised")
})

console.log("PASS supervised defaults, native permissions and replies, serialized writes, inheritance and fork provenance")
