import assert from "node:assert/strict"
import { mkdir, readFile, writeFile } from "node:fs/promises"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { parse } from "jsonc-parser"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { workspaceApi } from "./fixtures/native-product-http.mjs"

const route = "subagent-depth"
const nestingMarker = (family, depth) => `NEST_FAMILY_${family}_DEPTH_${depth}`
const nestingAnswer = marker => `DONE ${marker}`
const primaryPrompts = new Map()
let globalFile, project, settingsProject, foreign, calls = 0

function promptMarker(message) {
  if (message.role !== "user") return undefined
  const content = Array.isArray(message.content)
    ? message.content.filter(part => part.type === "text").map(part => part.text)
    : [message.content]
  return content.flatMap(text => [...(text ?? "").matchAll(/\bNEST_FAMILY_(\d+)_DEPTH_(\d+)\b/gu)]).at(-1)
}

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
  await ctx.session.hook("http.request", event => event.request.headers.set("x-codenomad-fixture-kind", event.kind + ":" + event.sessionID))
} }\n`)
    return { plugins: [providerKind], update: "disable", snapshots: false }
  },
  respond(body, kind) {
    assert(++calls < 100, "provider request budget")
    if (!kind?.startsWith("primary:") || !body.stream) return { role: "assistant", content: "Fixture title" }
    const sessionID = kind.slice("primary:".length)
    const previous = primaryPrompts.get(sessionID)
    const marker = previous ?? body.messages?.map(promptMarker).findLast(Boolean)
    if (!marker) return { role: "assistant", content: "Unrelated fixture response" }
    primaryPrompts.set(sessionID, marker)
    if (previous || !body.tools?.some(tool => tool.function?.name === "subagent")) {
      return { role: "assistant", content: nestingAnswer(marker[0]) }
    }
    return { role: "assistant", tool_calls: [{ index: 0, id: `call_${calls}`, type: "function", function: {
      name: "subagent", arguments: JSON.stringify({
        agent: "general", description: "Nest", prompt: nestingMarker(marker[1], Number(marker[2]) + 1),
      }),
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
  const messages = async sessionID =>
    (await client.message.list({ sessionID, limit: { order: "asc", limit: 100 } }, { signal })).data
  let family = 0

  async function nestedLevels() {
    const currentFamily = ++family
    const session = await client.session.create({ location }, { signal })
    const rootMarker = nestingMarker(currentFamily, 0)
    await client.session.prompt({ sessionID: session.id, text: rootMarker }, { signal })
    await wait(() => primaryPrompts.get(session.id)?.[0] === rootMarker, "the root prompt reaches the primary provider")
    await client.session.wait({ sessionID: session.id }, { signal })
    let quiet = 0
    await wait(async () => {
      quiet = Object.keys(await client.session.active({}, { signal })).length ? 0 : quiet + 1
      return quiet >= 2
    }, "subagent family goes quiet", 60_000)
    const seen = requests.length
    await delay(1_500, undefined, { signal })
    assert.deepEqual(Object.keys(await client.session.active({}, { signal })), [], "no late wake")
    assert.equal(requests.length, seen, "no provider request after the family went quiet")
    async function depth(parentID, level) {
      const marker = nestingMarker(currentFamily, level)
      assert.equal(primaryPrompts.get(parentID)?.[0], marker, `${marker} reaches the primary provider for its own session`)
      const history = await messages(parentID)
      assert(history.some(message => message.type === "assistant" &&
        message.content.some(part => part.type === "text" && part.text === nestingAnswer(marker))), `${marker} gets its completed answer`)
      assert.equal(history.filter(message => message.type === "idle").at(-1)?.outcome, "succeeded", `${marker} finishes successfully`)
      const { data: children } = await client.session.list({ location, parentID, limit: 32 }, { signal })
      if (!children.length) return 0
      assert.equal(children.length, 1, "each parent launches exactly one General child")
      const [child] = children
      const childDepth = await depth(child.id, level + 1)
      const reports = history.filter(message => message.type === "synthetic" && message.metadata?.source === "subagent"
        && message.metadata.childID === child.id)
      const expected = nestingAnswer(nestingMarker(currentFamily, level + 1))
      assert(reports.some(report => report.metadata.state === "completed" &&
        report.text.includes(expected) && !report.text.includes('state="running"')),
      `${child.id} delivered ${expected} to its parent (${JSON.stringify(reports.map(report => ({
        state: report.metadata.state, text: report.text.slice(-240),
      })))})`)
      return 1 + childDepth
    }
    return depth(session.id, 0)
  }

  await depthLoaded(3)
  const nesting = await read(route)
  const file = nesting.project.path
  const baselineDenied = nesting.nesting?.effect === "deny"
  assert.deepEqual(nesting.nesting, baselineDenied ? { effect: "deny", hidden: true } : { effect: "allow" })
  assert.equal(await nestedLevels(), baselineDenied ? 1 : 3)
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
  await wait(async () => (await generalAllows()) === !baselineDenied, "native watcher restores the baseline General permissions")
  assert.deepEqual((await read(route)).nesting, baselineDenied ? { effect: "deny", hidden: true } : { effect: "allow" })
  assert.equal(await nestedLevels(), baselineDenied ? 1 : 3)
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
