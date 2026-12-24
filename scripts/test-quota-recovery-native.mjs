// A real OpenCode refusing real turns on quota, followed by a server with no plugin installed. Two
// false opencode-go accounts, a scripted model and scripted usage readings, all on loopback.
// Usage: bun scripts/test-quota-recovery-native.mjs <isolated opencode> [case…]
import assert from "node:assert/strict"
import { setTimeout as delay } from "node:timers/promises"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { request } from "./fixtures/workspaces-native.mjs"

const RESTART = "The previous turn stopped on the account's quota. Continue where you stopped."
const model = { providerID: "opencode-go", id: "quota-model" }
const [cli, ...wanted] = process.argv.slice(2)

// What the scripted model and the usage endpoint do, set by each case.
let script
const turns = []
const reset = () => script = { used: { one: 50, two: 20 }, refuses: () => false, reply: () => undefined, turn: undefined, usage: undefined }
reset()
const account = request => String(request.headers.authorization ?? "").replace("Bearer fixture-", "")

await withCodenomadRs({
  cli,
  loopbackProviders: [model.providerID],
  prepare: () => ({ providers: {
    [model.providerID]: { package: "@opencode/ai/providers/openai-compatible", models: { [model.id]: {} } },
  } }),
  async quota(req, res) {
    assert.equal(req.url, "/opencode.ai/zen/go/v1/usage")
    await script.usage?.()
    const used = script.used[account(req)]
    res.setHeader("content-type", "application/json")
    res.end(JSON.stringify({ usage: { rolling: { status: used >= 100 ? "rate-limited" : "ok", percent: used, resetInSec: 40 } } }))
  },
  async respond(body, _kind, response) {
    // A turn offers tools; a title request does not.
    if (!body.tools?.length) return
    const last = JSON.stringify(body.messages.at(-1))
    const turn = { account: account(response.req), body: JSON.stringify(body.messages), last, at: Date.now(),
      restart: last.includes(RESTART), tools: body.tools.map(tool => tool.function) }
    turns.push(turn)
    await script.turn?.(turn)
    if (!script.refuses(turn)) return script.reply(turn)
    if (response.destroyed) return
    response.writeHead(429, { "content-type": "application/json" })
    response.end(JSON.stringify({ error: { code: "insufficient_quota", type: "insufficient_quota", message: "You exceeded your current quota" } }))
  },
}, async fixture => {
  const { client, signal } = fixture
  let workspace = await fixture.openWorkspace()
  const location = workspace.location
  await client.location.get({ location })
  const add = (name, activate) => client.credential.create({ integrationID: model.providerID, label: name, activate,
    value: { type: "key", key: `fixture-${name}` } })
  const one = await add("one", true)
  await add("two", false)
  const policy = `/api/workspaces/${workspace.id}/provider-accounts/${model.providerID}`
  await request(fixture.fetch, policy, { method: "PUT", body: { ...location, enabled: true } })
  const active = async () => (await client.integration.get({ integrationID: model.providerID, location })).data.connections[0].label

  let waits = {}
  const listen = () => fixture.subscribeEvents(frame => {
    if (frame.owner === "quotaWaits") waits = frame.value
  })
  await listen()

  const wait = (check, label, timeout = 30_000) => until(check, label, timeout, signal)
  const start = async marker => {
    const session = await client.session.create({ location, model })
    await client.session.prompt({ sessionID: session.id, text: marker })
    return session.id
  }
  const of = marker => turns.filter(turn => turn.body.includes(marker))
  const accounts = list => list.map(turn => `${turn.account}${turn.restart ? "+restart" : ""}`)
  // Nothing more reaches the model during `ms`.
  const settled = async (marker, expected, ms = 10_000) => {
    await delay(ms)
    assert.deepEqual(accounts(of(marker)), expected)
  }
  const waiting = async id => {
    await wait(() => waits[id], "a wait")
    return waits[id]
  }
  const full = () => Object.assign(script, { used: { one: 100, two: 100 }, refuses: () => true })
  const past = (entry, extra = 12_000) => Math.max(0, entry.at + extra - Date.now())

  const cases = {
    async switches() {
      script.refuses = turn => turn.account === "one"
      await start("CASE_SWITCH")
      await wait(() => of("CASE_SWITCH").length >= 2, "the restart")
      await settled("CASE_SWITCH", ["one", "two+restart"])
      assert.equal(of("CASE_SWITCH")[1].body.split(RESTART).length, 2, "the restart text reaches the model once")
      assert.equal(await active(), "two")
      assert.deepEqual(waits, {})
    },
    async resetAfterServerRestart() {
      full()
      const id = await start("CASE_RESET")
      const entry = await waiting(id)
      await settled("CASE_RESET", ["one"], 3_000)
      waits = {}
      await fixture.restartServer()
      await listen()
      await wait(() => waits[id]?.at === entry.at, "the wait announced again")
      // No project is opened on the new server.
      Object.assign(script, { used: { one: 100, two: 20 }, refuses: turn => turn.account === "one" })
      await wait(() => of("CASE_RESET").length >= 2, "the restart at the reset", past(entry, 60_000))
      assert(of("CASE_RESET")[1].at >= entry.at, "not before the reset")
      await settled("CASE_RESET", ["one", "two+restart"])
      assert.deepEqual(waits, {})
    },
    async cancel() {
      full()
      const id = await start("CASE_CANCEL")
      const entry = await waiting(id)
      await request(fixture.fetch, `/api/quota-waits/${id}`, { method: "DELETE", status: 204 })
      await wait(() => !waits[id], "the wait gone")
      Object.assign(script, { used: { one: 20, two: 20 }, refuses: () => false })
      await settled("CASE_CANCEL", ["one"], past(entry))
    },
    async messageDuringWait() {
      full()
      const id = await start("CASE_SPOKE")
      const entry = await waiting(id)
      Object.assign(script, { used: { one: 20, two: 20 }, refuses: () => false })
      await client.session.prompt({ sessionID: id, text: "SPOKE_AGAIN" })
      await wait(() => of("SPOKE_AGAIN").length >= 1, "the new turn")
      await wait(() => !waits[id], "the wait gone")
      await settled("CASE_SPOKE", ["one", "one"], past(entry))
    },
    async stopBeforeTheRefusal() {
      const held = Promise.withResolvers()
      Object.assign(script, { refuses: () => true, turn: () => held.promise })
      const id = await start("CASE_STOP_EARLY")
      await wait(() => of("CASE_STOP_EARLY").length === 1, "the request")
      await client.session.interrupt({ sessionID: id })
      held.resolve()
      await settled("CASE_STOP_EARLY", ["one"])
      assert.deepEqual(waits, {})
    },
    async subagent() {
      // Account one fills up once the subagent is launched: the parent, the child and the parent woken
      // by the child's failure are all refused, while the usage readings are still on their way.
      let full = false
      script.usage = () => delay(1_000)
      script.refuses = turn => turn.account === "one" && full
      script.reply = turn => {
        if (full || !turn.body.includes("CASE_SUB")) return
        const tool = turn.tools.find(tool => tool.name === "subagent")
        assert(tool, `no subagent tool among ${turn.tools.map(tool => tool.name)}`)
        full = true
        script.used.one = 100
        return { role: "assistant", tool_calls: [{ index: 0, id: "call_child", type: "function", function: { name: tool.name,
          arguments: JSON.stringify({ agent: "general", description: "child", prompt: "CHILD_WORK" }) } }] }
      }
      await start("CASE_SUB")
      await wait(() => of("CASE_SUB").some(turn => turn.account === "two"), "the parent on the other account")
      await delay(10_000)
      assert.equal(await active(), "two")
      assert.equal(of("CASE_SUB").at(-1).account, "two")
      assert(of("CASE_SUB").some(turn => turn.last.includes("You exceeded your current quota")), "the parent reads the child's failure")
      assert.deepEqual(accounts(turns.filter(turn => !turn.body.includes("CASE_SUB"))), ["one"], "the child is not restarted")
      assert.deepEqual(waits, {})
    },
    async restartRefused() {
      script.refuses = () => true
      script.used = { one: 50, two: 50 }
      await start("CASE_AGAIN")
      await wait(() => of("CASE_AGAIN").length >= 2, "the restart")
      await settled("CASE_AGAIN", ["one", "two+restart"], 20_000)
      assert.deepEqual(waits, {})
    },
    async restartAtResetRefused() {
      full()
      const id = await start("CASE_AGAIN_RESET")
      const entry = await waiting(id)
      script.used = { one: 20, two: 20 }
      await wait(() => of("CASE_AGAIN_RESET").length >= 2, "the restart at the reset", past(entry, 60_000))
      await delay(20_000)
      assert.equal(of("CASE_AGAIN_RESET").length, 2)
      assert.deepEqual(waits, {})
    },
  }

  const failed = []
  for (const [name, body] of Object.entries(cases)) {
    if (wanted.length && !wanted.includes(name)) continue
    // A new server forgets the accounts marked full by the case before.
    reset()
    turns.length = 0
    waits = {}
    await client.credential.activate({ credentialID: one.id })
    await fixture.restartServer()
    workspace = await fixture.openWorkspace()
    await listen()
    const at = Date.now()
    try {
      await body()
      console.log(`PASS ${name} (${Math.round((Date.now() - at) / 1000)}s) requests=${turns.length}`)
    } catch (error) {
      failed.push(name)
      console.log(`FAIL ${name}: ${error.message.slice(0, 700)}\n  requests=${JSON.stringify(accounts(turns))} waits=${JSON.stringify(waits)}`)
    }
  }
  assert.deepEqual(failed, [])
})
