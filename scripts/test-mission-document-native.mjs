import assert from "node:assert/strict"
import { readFile, writeFile } from "node:fs/promises"
import path from "node:path"
import { DatabaseSync } from "node:sqlite"
import { setTimeout as delay } from "node:timers/promises"
import { missionRpc, withMissions } from "./fixtures/missions-native.mjs"

const config = '{\n  "automations": false\n}\n'
await withMissions({
  prepare: async ({ configDirectory }) => {
    await writeFile(path.join(configDirectory, "opencode.json"), config)
    return { update: "disable", snapshots: false }
  },
}, async ({ create, http, missionURL, root, client, location, requests, signal, until }) => {
  const native = client.rpc(missionRpc)
  const nativeOptions = { location, signal }
  const input = { requestId: "document-create-original", objective: "Perform the original mission", template: "custom" }
  const created = await create(input)
  assert.equal(created.runState, "prepared")
  assert.equal(created.document.state, "paused")
  assert.equal(created.document.firstPlayedAt, null)
  assert.equal(created.document.launchedCount, 0)
  assert.deepEqual(created.document.launch, {
    timing: { kind: "immediate" }, condition: null, ends: { afterMs: null, at: null, maxLaunches: null },
  })
  assert.equal(created.document.scheduleActivation, null)
  await delay(250, undefined, { signal })
  assert.equal(requests.length, 0, "Creation causes zero provider requests")
  const db = new DatabaseSync(path.join(root, "fixture.db"), { readOnly: true })
  try {
    const records = db.prepare("SELECT value FROM kv WHERE instr(key,'codenomad-missions/documents-v1/project/')>0").all()
    const saved = records.map(row => JSON.parse(row.value)).find(value => value.id === created.id)
    assert.equal(saved?.oneTime.creationRequestID, input.requestId)
    assert.equal(saved.state, "paused")
    assert.equal(saved.oneTime.firstPlay, null)
    for (const { name } of db.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name LIKE '%schedule%'").all()) {
      assert.equal(db.prepare(`SELECT count(*) AS count FROM "${name.replaceAll('"', '""')}"`).get().count, 0)
    }
  } finally { db.close() }
  assert.deepEqual((await native.legacySchedules({}, nativeOptions)).schedules, [])

  const repeated = await http({ method: "POST", url: missionURL, payload: input })
  assert.equal(repeated.statusCode, 409, repeated.body)
  assert.equal(repeated.json().code, "creation-uncertain")
  const receipt = await http({ url: `${missionURL}/creation/${input.requestId}` })
  assert.equal(receipt.statusCode, 200, receipt.body)
  const recovered = receipt.json()
  assert.equal(recovered.requestId, input.requestId)
  assert.equal(recovered.state, "created")
  assert.deepEqual(
    [recovered.mission.id, recovered.mission.coordinatorSessionId, recovered.mission.revision, recovered.mission.runState],
    [created.id, created.coordinatorSessionId, created.revision, "prepared"],
  )

  const { coordinatorSessionId: sessionID } = created
  const url = `${missionURL}/${created.id}/control`
  const command = { action: "start", requestId: "document-play-original", expectedRevision: created.revision }
  const play = authenticated => http({ method: "POST", url, payload: command, authenticated })
  const denied = await play(false)
  assert.equal(denied.statusCode, 401, denied.body)
  assert.equal(requests.length, 0, "Unauthenticated Play admits no turn")
  const accepted = await play(true)
  assert.equal(accepted.statusCode, 200, accepted.body)
  const played = accepted.json().mission
  assert.equal(played.runState, "running")
  assert.equal(played.document.launchedCount, 1)
  assert.deepEqual(played.control.pending, [])
  assert.equal(played.control.receipts.length, 1)
  const { nativeAcknowledgement: ack } = played.control.receipts[0]
  assert.equal(ack.disposition, "start-admitted")
  assert.equal(ack.operationID, played.control.id)
  assert.equal(ack.sessionID, sessionID)
  assert.equal(ack.admission.id, played.document.firstPlay.messageID)
  await until(() => requests.some(request => JSON.stringify(request.messages).includes(`Start or resume existing mission ${created.id}`)),
    "the coordinator receives the first Play")
  await client.session.wait({ sessionID }, { signal })
  assert.equal(requests.length, 1, "Authenticated Play admits exactly one native turn")
  const replay = await play(true)
  assert.equal(replay.statusCode, 200, replay.body)
  assert.deepEqual(replay.json().mission.control, played.control)
  await delay(250, undefined, { signal })
  assert.equal(requests.length, 1, "Exact Play replay adds no native turn")

  const read = await http({ url: `${missionURL}/${created.id}` })
  assert.equal(read.statusCode, 200, read.body)
  const { document } = read.json().mission
  assert.equal(document.firstPlay.requestID, command.requestId)
  assert.equal(document.launchedCount, 1)
  assert.ok(Number.isSafeInteger(document.firstPlay.admittedAt))
  const { missions } = await native.snapshot({}, nativeOptions)
  assert.equal(missions.length, 1)
  assert.deepEqual(missions[0].document, document)
  assert.equal(await readFile(path.join(root, "config", "opencode.json"), "utf8"), config)
})
console.log("PASS Mission document: native prepared record, HTTP creation receipt and authenticated exactly-once Play")
