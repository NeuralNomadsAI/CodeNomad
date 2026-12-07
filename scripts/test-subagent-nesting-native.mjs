import assert from "node:assert/strict"
import { mkdir, readFile, writeFile } from "node:fs/promises"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { parse } from "jsonc-parser"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { workspaceApi } from "./fixtures/native-product-http.mjs"
import { promptFixture } from "./fixtures/native-plugin-presence.mjs"

const route = "subagent-depth"
let globalFile, project, settingsProject, foreign, calls = 0
await withCodenomadRs({ cli: process.argv[2], projectConfig: true,
  async prepare({ root, configDirectory }) {
    globalFile = path.join(configDirectory, "opencode.jsonc")
    project = path.join(root, "nesting")
    settingsProject = path.join(root, "settings")
    foreign = path.join(root, "foreign")
    for (const directory of [project, settingsProject, foreign]) await mkdir(directory)
    await writeFile(globalFile, '{"experimental":{"subagent_depth":2}}\n')
    const providerKind = path.join(root, "fixture-nesting-provider")
    await mkdir(providerKind)
    await writeFile(path.join(providerKind, "index.js"), `export default { id: "fixture.nesting-provider", async setup(ctx) {
  await ctx.session.hook("http.request", event => event.request.headers.set("x-codenomad-fixture-kind", event.kind))
} }\n`)
    return { plugins: [providerKind], update: "disable", snapshots: false }
  },
  respond(body, kind) {
    assert(++calls < 100, "provider request budget")
    const last = body.messages?.at(-1)
    if (kind !== "primary" || !body.stream || last?.role === "tool" || /<subagent|<background-result/.test(JSON.stringify(last?.content ?? ""))
        || !body.tools?.some(tool => tool.function?.name === "subagent")) {
      return { role: "assistant", content: "DONE" }
    }
    return { role: "assistant", tool_calls: [{ index: 0, id: `call_${calls}`, type: "function", function: {
      name: "subagent", arguments: JSON.stringify({ agent: "general", description: "Nest", prompt: "Nest once more" }),
    } }] }
  },
}, async fixture => {
  const { client, requests, signal } = fixture
  const wait = (predicate, label, timeout = 30_000) => until(predicate, label, timeout, signal)
  const settings = workspaceApi(fixture, await fixture.openWorkspace(settingsProject))
  const initial = await settings.read(route)
  assert.equal(initial.capability.minimum, 0)
  assert.equal(initial.effectiveDepth, 2)

  const settingsFile = initial.project.path
  await mkdir(path.dirname(settingsFile), { recursive: true })
  await writeFile(settingsFile, '{\n// retain private comment\n"experimental":{"foreign":true},"shell":"keep"\n}\n')
  for (const depth of [0, 1, 3]) {
    const { project: { expectation } } = await settings.read(route)
    await settings.send(route, "PUT", { depth, expectation }, 204)
    const saved = await readFile(settingsFile, "utf8")
    assert.match(saved, /retain private comment/)
    assert.deepEqual(parse(saved).experimental, { foreign: true, subagent_depth: depth })
    assert.equal(parse(saved).shell, "keep")
    assert.match((await settings.send(route, "PUT", { depth: 2, expectation }, 409)).error, /changed/i)
    assert.equal(await readFile(settingsFile, "utf8"), saved)
  }
  let { project: { expectation } } = await settings.read(route)
  await settings.send(route, "PUT", { depth: null, expectation }, 204)
  assert.deepEqual(parse(await readFile(settingsFile, "utf8")).experimental, { foreign: true })
  await settings.send(route, "PUT", { location: { directory: foreign }, depth: 1, expectation }, 403)

  await writeFile(globalFile, '{"experimental":{"subagent_depth":3,"media_blob":true}}\n')
  await wait(async () => (await client.config.get({ location: settings.location }, { signal }))
    .some(entry => entry.info?.experimental?.media_blob === true), "native watcher applies Global media storage")
  await writeFile(settingsFile, '{\n"experimental":{"subagent_depth":1,\n// retain private comment\n"media_blob":true},"shell":"keep"\n}\n')
  const mediaExpectation = (await settings.read(route)).project.expectation
  await settings.send(route, "PUT", { depth: null, expectation: mediaExpectation }, 204)
  const reset = await readFile(settingsFile, "utf8")
  assert.match(reset, /retain private comment/)
  assert.deepEqual(parse(reset), { shell: "keep" })
  console.log("PASS native depth capability, JSONC save/reset, stale expectation, foreign refusal and inherited media cleanup")

  const { read, send, location } = workspaceApi(fixture, await fixture.openWorkspace(project))
  const depthLoaded = depth => wait(async () => (await read(route)).effectiveDepth === depth, `native depth ${depth}`)
  const general = async () => (await client.agent.list({ location }, { signal })).data.find(agent => agent.id === "general")
  const generalAllows = async () => (await general())?.permissions.filter(rule => rule.action === "subagent").at(-1)?.effect === "allow"
  const save = async depth => send(route, "PUT", { depth, expectation: (await read(route)).project.expectation }, 204)
  const prompt = promptFixture(fixture, location)
  const messages = async sessionID =>
    (await client.message.list({ sessionID, limit: { order: "asc", limit: 100 } }, { signal })).data
  let family = 0

  async function nestedLevels() {
    const { session } = await prompt(`Start nesting family ${++family}.`)
    let quiet = 0
    await wait(async () => {
      quiet = Object.keys(await client.session.active({}, { signal })).length ? 0 : quiet + 1
      return quiet >= 2
    }, "subagent family goes quiet", 60_000)
    const seen = requests.length
    await delay(1_500, undefined, { signal })
    assert.deepEqual(Object.keys(await client.session.active({}, { signal })), [], "no late wake")
    assert.equal(requests.length, seen, "no provider request after the family went quiet")
    const rootMessages = await messages(session.id)
    assert(rootMessages.some(message => message.type === "assistant" &&
      message.content.some(part => part.type === "text" && part.text === "DONE")), "the primary prompt gets its completed answer")
    assert.equal(rootMessages.filter(message => message.type === "idle").at(-1)?.outcome, "succeeded", "the primary prompt finishes successfully")

    async function depth(parentID) {
      const { data: children } = await client.session.list({ location, parentID, limit: 32 }, { signal })
      if (!children.length) return 0
      assert.equal(children.length, 1, "each parent launches exactly one General child")
      const history = parentID === session.id ? rootMessages : await messages(parentID)
      const [child] = children
      assert(history.some(message => message.type === "synthetic" && message.metadata?.source === "subagent"
        && message.metadata.childID === child.id && message.metadata.state === "completed" && message.text.includes("DONE")
        && !message.text.includes('state="running"')), `${child.id} delivered its final result to its parent`)
      return 1 + await depth(child.id)
    }
    return depth(session.id)
  }

  await depthLoaded(3)
  const nesting = await read(route)
  const file = nesting.project.path
  assert.deepEqual(nesting.nesting, { effect: "deny", hidden: true })
  assert.equal(await nestedLevels(), 1)
  for (const [depth, levels] of [[1, 1], [2, 2], [0, 0]]) {
    await save(depth)
    const text = await readFile(file, "utf8")
    assert.match(text, /Added by CodeNomad with the project subagent depth/)
    assert.equal(parse(text).agents.general.permissions.length, 1)
    await depthLoaded(depth)
    await wait(generalAllows, "native watcher applies the General permission")
    assert.deepEqual((await read(route)).nesting, { effect: "allow" })
    assert.equal(await nestedLevels(), levels, `family depth at project depth ${depth}`)
  }
  await save(null)
  assert.deepEqual(parse(await readFile(file, "utf8")), {})
  await depthLoaded(3)
  await wait(async () => !await generalAllows(), "native watcher restores the General denial")
  assert.deepEqual((await read(route)).nesting, { effect: "deny", hidden: true })
  assert.equal(await nestedLevels(), 1)
  console.log("PASS native depth matrix, parent reports and quiet family")

  const legacy = '{\n  "agent": {\n    "general": {\n      "description": "USER_GENERAL",\n      "prompt": "USER_PROMPT",\n      "maxSteps": 7,\n'
    + '      "permission": {\n        "edit": "deny",\n        "bash": "deny",\n        "task": "deny"\n      }\n    }\n  }\n}\n'
  await writeFile(file, legacy)
  await wait(async () => (await general())?.description === "USER_GENERAL", "native watcher applies legacy General")
  assert.equal(await generalAllows(), false)
  await save(2)
  const written = parse(await readFile(file, "utf8"))
  assert.equal(written.agents, undefined)
  assert.deepEqual(written.agent.general.permission.subagent, { "*": "allow" })
  await wait(generalAllows, "native watcher applies the legacy rule")
  const kept = await general()
  assert.deepEqual([kept.description, kept.system, kept.steps], ["USER_GENERAL", "USER_PROMPT", 7])
  for (const action of ["edit", "shell"])
    assert.ok(kept.permissions.some(rule => rule.action === action && rule.resource === "*" && rule.effect === "deny"))
  await depthLoaded(2)
  assert.equal(await nestedLevels(), 2)
  await save(null)
  assert.equal(await readFile(file, "utf8"), legacy)
  await wait(async () => !await generalAllows(), "native watcher restores the legacy denial")
  assert.equal((await general()).description, "USER_GENERAL")
  console.log("PASS legacy General definition, nested execution and byte-for-byte Inherit restore")
})
