// Isolated OpenCode service with a loopback scripted model, never a user's credentials.
import assert from "node:assert/strict"
import { mkdir, writeFile } from "node:fs/promises"
import path from "node:path"
import { pathToFileURL } from "node:url"
import { setTimeout as delay } from "node:timers/promises"
import { withProductRuntime } from "./native-product-fixture.mjs"

let count = 0
let scenario = "stalled"
let reviews = 0
let useful = 0
await withProductRuntime(process.argv[2], async ({ configDirectory }) => {
  const dir = path.join(configDirectory, "plugins", "mission-probe")
  await mkdir(dir, { recursive: true })
  const entry = pathToFileURL(path.resolve("packages/opencode-plugins/src/missions-v3/plugin.ts")).href
  await writeFile(path.join(dir, "package.json"), JSON.stringify({
    name: "mission-probe", type: "module", exports: { ".": "./index.ts" }, opencode: { server: "./index.ts" },
  }))
  await writeFile(path.join(dir, "index.ts"), `import {missionsV3Plugin} from ${JSON.stringify(entry)}; export default missionsV3Plugin()`)
  return { plugins: [dir], automations: true }
}, async ({ client, root }) => {
  const location = { directory: root }
  const until = async check => {
    const deadline = Date.now() + 120_000
    do {
      if (await check()) return
      await delay(200)
    } while (Date.now() < deadline)
    throw new Error(`Timeout in ${scenario}: ${count} model requests, ${reviews} reviews`)
  }
  const rpc = async (method, input, rpcID = "codenomad.missions") =>
    (await client.rpc.call({ rpcID, method, input, location })).output
  await until(async () => (await client.plugin.list({ location })).data.some(p => p.id === "codenomad.missions" && p.state.status === "active"))
  const mission = await rpc("create", { title: "Test", objective: "Verify the result", start: true })
  const missionID = mission.id
  const read = async () => (await rpc("document", { missionID })).mission
  await until(async () => (await read()).status === "paused")
  assert.equal((await read()).autonomy.phase, "stalled")
  assert.equal(await rpc("get", { sessionID: mission.sessionID }, "opencode.goal"), null)
  assert.equal(count, 6)
  assert.equal(reviews, 0)
  assert.ok((await read()).autonomy.tokens > 0)
  console.log("PASS: no native Goal, no judge, idle loop stopped after five stagnant turns")
  scenario = "interrupt"
  await rpc("control", { missionID, action: "resume" })
  await until(() => count === 7)
  await client.session.interrupt({ sessionID: mission.sessionID })
  await until(async () => (await read()).autonomy.phase === "interrupted")
  assert.equal((await read()).status, "paused")
  console.log("PASS: user interruption suspends Mission")
  scenario = "finish"
  await rpc("control", { missionID, action: "resume" })
  await until(async () => (await read()).status === "completed")
  assert.equal((await read()).runs.at(-1).status, "completed")
  console.log("PASS: explicit resume and final Mission report")
  scenario = "parent"
  const parent = await rpc("create", { title: "Parent", objective: "Wait for the independent child", start: true })
  const child = await rpc("create", { parentID: parent.id, title: "Child", objective: "Child result", start: true })
  const get = async m => (await rpc("document", { missionID: m.id })).mission
  await until(async () => (await get(parent)).autonomy.phase === "children")
  assert.equal((await get(parent)).autonomy.turns, 0)
  scenario = "child"
  await rpc("control", { missionID: child.id, action: "stop" })
  await until(async () => (await get(parent)).autonomy.turns === 1)
  await rpc("control", { missionID: parent.id, action: "stop" })
  console.log("PASS: independent child waits without model requests and wakes parent once on stop")
  scenario = "budget"
  const budget = await rpc("create", { title: "Budget", objective: "Check", tokenBudget: 1 })
  await until(async () => (await get(budget)).status === "paused")
  const settle = () => client.session.wait({ sessionID: budget.sessionID }, { signal: AbortSignal.timeout(10_000) })
  await settle()
  const before = count
  await client.session.synthetic({ sessionID: budget.sessionID, text: "Background job finished" })
  await settle()
  assert.equal((await get(budget)).autonomy.phase, "budget")
  assert.equal(count, before)
  console.log("PASS: a late synthetic wake after budget exhaustion never reaches the provider")
  scenario = "long"
  const long = await rpc("create", { title: "Long audit", objective: "Verify sixty units", start: true })
  await until(async () => (await get(long)).status !== "running")
  const done = await get(long)
  assert.equal(done.status, "completed")
  assert.equal(done.nodes.length, 60)
  assert.equal(done.autonomy.turns, 60)
  assert.equal(reviews, 0)
  console.log("PASS: 60 productive continuations, 60 recorded tasks, final report, zero judge requests")
}, {
  service: true, git: false,
  respond: async (request, _, res) => {
    if (JSON.stringify(request.messages.at(-1)).includes("Stop acting as the assistant")) reviews++
    if (!request.tools?.length) return { role: "assistant", content: "Title" }
    count++
    if (scenario === "long") {
      if (request.messages.at(-1)?.role === "tool") return { role: "assistant", content: "Unit checked" }
      const code = useful < 60
        ? `await tools.mission.task({action:"create",key:"check-${useful}",status:"completed",summary:"Verified ${useful}"});return true`
        : 'await tools.mission.report({outcome:"completed",summary:"Verified sixty units",evidence:["60 checks"]});return true'
      useful++
      if (useful > 61) throw new Error("Unbounded fixture")
      return { role: "assistant", tool_calls: [{ index: 0, id: `call_${useful}`, type: "function", function: { name: "execute", arguments: JSON.stringify({ code }) } }] }
    }
    if (scenario === "parent") await delay(800)
    if (scenario === "interrupt" || scenario === "child" || count > 16) await new Promise(resolve => res.once("close", resolve))
    if (scenario === "finish") {
      scenario = "final"
      const code = `return tools.mission.report({outcome:"completed",summary:"Verified",evidence:["fixture"]})`
      return { role: "assistant", tool_calls: [{ index: 0, id: "call_final", type: "function", function: { name: "execute", arguments: JSON.stringify({ code }) } }] }
    }
    return { role: "assistant", content: "Same partial result" }
  },
})
