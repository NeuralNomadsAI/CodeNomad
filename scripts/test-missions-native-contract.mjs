import assert from "node:assert/strict"
import { access } from "node:fs/promises"
import path from "node:path"
import { call, missionRpc, providerDelta, withMissions } from "./fixtures/missions-native.mjs"

const objective = "Qualify the installed Missions contract"
const toolNames = request => (request.tools ?? []).map(tool => tool.function?.name).filter(name => /^mission[._]/.test(name))
const responded = request => request.messages.some(message => message.role === "tool")
let issued = false
await withMissions({
  respond(request) {
    const inspect = toolNames(request).find(name => /^mission[._]inspect$/.test(name))
    if (inspect && !issued && !responded(request)) {
      issued = true
      return providerDelta(call(inspect, { start: { objective, template: "custom" } }, "call_fixture_inspect"))
    }
  },
}, async ({ client, root, requests, location, signal, until, http, missionURL }) => {
  await access(path.join(root, "config", "plugins", "codenomad-missions.ts"))
  const rpc = client.rpc(missionRpc)
  const options = { location, signal }
  const display = await http({ url: missionURL })
  assert.equal(display.statusCode, 200, display.body)
  assert.equal(display.json().available, true, display.body)
  assert.deepEqual((await rpc.snapshot({}, options)).missions, [])

  const coordinator = await client.session.create({ location, title: "Contract coordinator" }, { signal })
  await client.session.prompt({ sessionID: coordinator.id, text: "Start the mission" }, { signal })
  await until(() => requests.find(responded), "the Missions tool result returns through the provider loop")
  await client.session.wait({ sessionID: coordinator.id }, { signal })
  assert.deepEqual(toolNames(requests.find(request => toolNames(request).length)).map(name => name.slice(8)).sort(),
    ["briefing", "configure", "control", "delegate", "delete", "inspect", "interrupt", "prepare", "program", "report", "revise", "settings"])
  const started = (await rpc.snapshot({}, options)).missions
  assert.equal(started.length, 1)
  assert.equal(started[0].coordinatorSessionId, coordinator.id)
  assert.equal(started[0].objective, objective)

  const sessions = async () => (await client.session.list({ location, limit: 64 }, { signal })).data.map(value => value.id).sort()
  const before = await sessions()
  assert.deepEqual((await rpc.legacySchedules({}, options)).schedules, [])
  assert.deepEqual(await sessions(), before, "Empty schedule reads create no native sessions")
  assert.deepEqual((await rpc.snapshot({}, options)).missions, started, "Empty schedule reads leave the journal unchanged")
  console.log(`PASS Missions contract on OpenCode ${(await client.server.info()).version}: shipped bundle, native tool loop and effect-free empty schedule read`)
})
