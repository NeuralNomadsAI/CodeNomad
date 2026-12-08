import assert from "node:assert/strict"
import { setTimeout as delay } from "node:timers/promises"
import { call, missionRpc, providerDelta, withMissions, writeProviderHook } from "./fixtures/missions-native.mjs"

const markers = ["FAMILY_A", "FAMILY_B", "FAMILY_LEAF", "FAMILY_DEEP"]
const turns = []
const held = new Map()
let parkedCancellationPath
let cancelledParkedInput = false
const stopInterrupts = []
const launch = marker => call("subagent", { agent: "family_child", description: `Family ${marker}`,
  prompt: `${marker}: hold until mission control.` }, `launch_${marker}`)
const respond = async (request, response) => {
  const { req, destroyed } = response
  if (req.headers["x-fixture-kind"] !== "primary") return
  const sessionID = req.headers["x-fixture-session"]
  assert(sessionID)
  const messages = request.messages.map(({ content }) =>
    typeof content === "string" ? content : (content ?? []).map(part => part.text ?? "").join(""))
  const first = JSON.stringify(request.messages.find(message => message.role === "user")?.content ?? "")
  const marker = markers.find(value => first.includes(value)) ?? "coordinator"
  turns.push({ sessionID, messages })
  const turn = turns.filter(value => value.sessionID === sessionID).length
  assert(turns.length < 200, "Provider request budget")
  if (turn === 1) {
    if (marker === "coordinator") return providerDelta([launch("FAMILY_A"), launch("FAMILY_B")])
    if (marker === "FAMILY_A") return providerDelta(launch("FAMILY_LEAF"))
    if (marker === "FAMILY_LEAF") return providerDelta(launch("FAMILY_DEEP"))
  }
  const holdTurn = ["coordinator", "FAMILY_A", "FAMILY_LEAF"].includes(marker) ? 2 : 1
  if (turn === holdTurn && !destroyed) {
    held.set(marker, sessionID)
    await new Promise(resolve => response.once("close", resolve))
  }
  return providerDelta(`${marker} done`)
}

await withMissions({
  respond,
  observeNativeRequest(method, pathname) {
    if (method === "DELETE" && pathname === parkedCancellationPath) cancelledParkedInput = true
    if (parkedCancellationPath && method === "POST") {
      const sessionID = /^\/api\/session\/([^/]+)\/interrupt$/.exec(pathname)?.[1]
      if (sessionID) stopInterrupts.push(sessionID)
    }
  },
  prepare: async ({ root }) => {
    await writeProviderHook(root, { id: "missions.family.fixture" })
    return {
      update: "disable", snapshots: false, experimental: { subagent_depth: 4 },
      permissions: [{ action: "*", resource: "*", effect: "allow" }, { action: "execute", resource: "*", effect: "deny" }],
      agents: { family_child: { mode: "all", description: "Private recursive background fixture", steps: 12,
        permissions: [{ action: "subagent", resource: "*", effect: "allow" }] } },
    }
  },
}, async ({ client, location, until, create, control, stop, signal }) => {
  const info = await client.server.info()
  const rpc = client.rpc(missionRpc)
  const active = () => client.session.active({}, { signal })
  const children = async parentID => (await client.session.list({ location, parentID, limit: 32 }, { signal })).data
  const inbox = sessionID => client.session.inbox.list({ sessionID }, { signal })
  const runningFamily = async label => {
    held.clear()
    let mission = await create({ requestId: `family-${label}-create`, objective: `Family ${label}`, template: "custom" })
    const coordinator = mission.coordinatorSessionId
    mission = await control(mission, "start", `family-${label}-start`)
    await until(() => held.get("coordinator") === coordinator && markers.every(marker => held.has(marker)),
      `${label}: whole family held`)
    const [a, b, leaf, deep] = markers.map(marker => held.get(marker))
    const family = { coordinator, a, b, leaf, deep }
    assert.deepEqual((await children(coordinator)).map(value => value.id).sort(), [a, b].sort())
    assert.deepEqual((await children(a)).map(value => value.id), [leaf])
    assert.deepEqual((await children(leaf)).map(value => value.id), [deep])
    const running = await active()
    for (const id of Object.values(family)) assert(running[id], `${label}: ${id} active before control`)
    const latest = (await rpc.snapshot({}, { location, signal })).missions.find(value => value.id === mission.id)
    return { mission: latest, family }
  }
  const assertQuiet = async (label, family, mark = turns.length) => {
    const ids = Object.values(family)
    const running = await active()
    assert.deepEqual(ids.filter(id => running[id]), [], `${label}: no family session remains active`)
    for (const sessionID of ids) {
      assert.equal((await client.session.get({ sessionID }, { signal })).outcome, "interrupted",
        `${label}: ${sessionID} interrupted`)
    }
    await delay(2_500, undefined, { signal })
    assert.deepEqual(turns.slice(mark).filter(value => ids.includes(value.sessionID)), [], `${label}: no family wake`)
    const after = await active()
    assert.deepEqual(ids.filter(id => after[id]), [], `${label}: family stays inactive`)
  }
  const assertReceipt = (mission, family, action) => {
    const acks = mission.control.receipts.map(receipt => receipt.nativeAcknowledgement)
      .filter(ack => ack?.sessionID === family.coordinator && ack.action === action)
    assert.equal(acks.length, 1, `${action}: one coordinator receipt`)
    const [ack] = acks
    assert.equal(ack.disposition, "interrupt-observed")
    const { observed, unconfirmed, complete } = ack.descendants
    assert.deepEqual({ observed, unconfirmed, complete }, { observed: 4, unconfirmed: 0, complete: true })
    return ack
  }
  const assertDeepestFirst = (sessions, { a, leaf, deep }, action) => {
    assert(sessions.indexOf(deep) < sessions.indexOf(leaf) && sessions.indexOf(leaf) < sessions.indexOf(a),
      `${action}: deepest first`)
  }

  const paused = await runningFamily("pause")
  let mission = await control(paused.mission, "pause", "family-pause")
  assert.equal(mission.runState, "paused")
  const pauseReceipt = assertReceipt(mission, paused.family, "pause")
  assert.deepEqual(pauseReceipt.cancellations, [])
  const { coordinator: sessionID, ...descendants } = paused.family
  assert.equal(pauseReceipt.descendants.interrupted, 4)
  assert.deepEqual([...pauseReceipt.descendants.sessions].sort(), Object.values(descendants).sort())
  assertDeepestFirst(pauseReceipt.descendants.sessions, paused.family, "pause")
  await assertQuiet("pause", paused.family)
  const parked = (await inbox(sessionID)).filter(item => item.type === "synthetic" && item.payload.metadata?.source === "subagent")
  assert(parked.length >= 1, "Interrupted child results stay parked at the coordinator")
  const coordinatorMessages = (from = 0) => turns.slice(from).filter(turn => turn.sessionID === sessionID)
    .flatMap(turn => turn.messages)
  for (const item of parked) {
    assert(!coordinatorMessages().some(message => message.includes(item.payload.text)),
      `The coordinator has not received parked result ${item.id}`)
  }

  const playMark = turns.length
  mission = await control(mission, "start", "family-play")
  assert.equal(mission.runState, "running")
  const { nativeAcknowledgement: play } = mission.control.receipts.find(receipt =>
    receipt.nativeAcknowledgement?.sessionID === sessionID)
  assert.equal(play.disposition, "start-admitted")
  assert.equal(play.operationID, mission.control.id)
  assert.notEqual(play.admission.id, paused.mission.document.firstPlay.messageID)
  const providerSaw = text => coordinatorMessages(playMark).some(message => message.includes(text))
  await until(() => providerSaw(play.admission.payload.text), "the coordinator receives the new Play input")
  const readMessage = messageID => client.session.message.get({ sessionID, messageID }, { signal })
  const resume = await readMessage(play.admission.id)
  assert.equal(resume.type, "synthetic")
  assert.equal(resume.text, play.admission.payload.text)
  assert.match(resume.text, /sub-agent conversations were interrupted when the mission was paused:/)
  for (const id of Object.values(descendants)) {
    assert(resume.text.includes(id), `The new Play input names interrupted descendant ${id}`)
  }
  for (const item of parked) {
    await until(() => providerSaw(item.payload.text), `the coordinator receives parked result ${item.id}`)
    const delivered = await readMessage(item.id)
    assert.equal(delivered.type, "synthetic")
    assert.equal(delivered.text, item.payload.text)
  }
  await client.session.wait({ sessionID }, { signal })
  assert.deepEqual((await inbox(sessionID)).filter(item => parked.some(old => old.id === item.id)), [],
    "Play consumes the parked results")
  await assertQuiet("Play leaves interrupted descendants stopped", descendants, playMark)

  const stopping = await runningFamily("stop")
  const deep = stopping.family.deep
  const parkedDeep = await client.session.synthetic({
    sessionID: deep, text: "Parked work on the deepest child", delivery: "queue", resume: false,
  }, { signal })
  assert((await inbox(deep)).some(item => item.id === parkedDeep.id), "The descendant input is queued before Stop")
  parkedCancellationPath = `/api/session/${deep}/inbox/${parkedDeep.id}`
  mission = await stop(stopping.mission, "family-stop")
  assert.equal(mission.status, "stopped")
  assertReceipt(mission, stopping.family, "stop")
  // The final receipt's counts cover its own attempt; the trace spans all attempts.
  assert.deepEqual([...new Set(stopInterrupts)].sort(), Object.values(stopping.family).sort())
  assertDeepestFirst(stopInterrupts, stopping.family, "stop")
  assert(cancelledParkedInput, "Recursive Stop issues cancellation for the exact parked descendant input")
  await assertQuiet("stop", stopping.family)
  for (const id of Object.values(stopping.family)) {
    assert.deepEqual((await inbox(id)).filter(item => item.type === "user" || item.type === "synthetic"), [],
      `Stop drains queued deliveries for ${id}`)
  }
  assert.equal((await client.server.info()).pid, info.pid)
})
console.log("PASS native Mission family: depth-three Pause, parked results consumed on Play, and recursive Stop")
