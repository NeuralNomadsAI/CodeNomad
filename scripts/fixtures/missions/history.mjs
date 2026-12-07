import assert from "node:assert/strict"
import { missionRpc as CODENOMAD_MISSIONS_RPC } from "../missions-native.mjs"
import { compactMissionMap, task, withMissionTools } from "../missions-native-tools.mjs"
import path from "node:path"
import { DatabaseSync } from "node:sqlite"
import { assertDocumentDeletion } from "./receipts.mjs"

const gate = label => console.log(`PASS ${label}`)

export async function history() {
  let nativeSessionReads
  await withMissionTools(async fixture => {
    const { client, root, location, http, missionURL, play, requests, reload, createPrepared, invoke, setIndexClock } = fixture
    let stage = "setup"
    try {
      stage = "finished mission history and journal index"
      // Many finished missions through the real bundle, then a new activation whose
      // index builds once over them. Last stage: its damage probe must not leak.
      for (let index = 0; index < 20; index++) {
        const { mission } = await createPrepared({ requestID: `native-history-discard-${index}`, objective: `Discard ${index}`, template: "custom" })
        await client.rpc(CODENOMAD_MISSIONS_RPC).delete({
          missionID: mission.id, requestID: `discard-${index}`, expectedRevision: mission.revision,
        }, { location })
      }
      const history = []
      for (let index = 0; index < 100; index++) {
        const created = await createPrepared({ requestID: `native-history-${index}`, objective: `Finished ${index}`, template: "custom" })
        await play(created.mission)
        const finished = await invoke("report", { missionID: created.mission.id, outcome: "completed", summary: `Finished ${index}`, final: true },
          created.mission.coordinatorSessionId, `history-${index}`)
        assert.equal(finished.mission.status, "completed")
        history.push(finished.mission)
      }
      stage = "reload beside finished history and a long journal range"
      // Include one long range alongside short ranges in this fixture's private database.
      const namespace = `plugin:${Array.from("codenomad.missions").map(c => c.charCodeAt(0).toString(16).padStart(4, "0")).join("")}:`
      const journalEntries = (database, range) => database.prepare("SELECT COUNT(*) AS count FROM kv WHERE substr(key, 1, ?) = ?").get(range.length, range).count
      let journalRange
      const seeding = new DatabaseSync(path.join(root, "fixture.db"))
      try {
        seeding.exec("PRAGMA busy_timeout = 10000")
        const historyKey = seeding.prepare("SELECT key FROM kv WHERE key LIKE ? LIMIT 1").get(`${namespace}codenomad-missions/v2/%/${history[0].id}/%`)?.key
        assert.ok(historyKey, "The finished missions' journal ranges are in the isolated native KV table")
        journalRange = `${historyKey.slice(0, historyKey.indexOf(`/${history[0].id}/`))}/`
        const insert = seeding.prepare("INSERT INTO kv(key,value,time_created,time_updated) VALUES(?,?,?,?)")
        // One transaction: thousands of autocommits would idle the client's keep-alive connection past the daemon's timeout.
        seeding.exec("BEGIN IMMEDIATE")
        for (const mission of history) {
          const extra = mission.id === history[0].id ? 10_020 : 22
          for (let index = 0; index < extra; index++) {
            const id = `evt_seeded_${String(index).padStart(5, "0")}`
            insert.run(`${journalRange}${mission.id}/${id}`, JSON.stringify({ version: 1, id, type: "mission.updated", missionID: mission.id, projectID: mission.projectID,
              createdAt: mission.createdAt + 1 + index, requestID: `seeded-${index}`, expectedRevision: 1, notesSpecified: false, objective: `Seeded ${index}` }), Date.now(), Date.now())
          }
        }
        seeding.exec("COMMIT")
        assert.ok(journalEntries(seeding, `${journalRange}${history[0].id}/`) > 10_000, "One native mission exceeds 10,000 events")
      } finally {
        seeding.close()
      }
      await reload()
      const live = (await createPrepared({ requestID: "native-history-live", objective: "Live beside history", template: "custom" })).mission
      const liveCoordinator = live.coordinatorSessionId
      await play(live)
      const liveTask = { missionID: live.id, taskKey: "history-work", title: "History work", brief: "Return evidence.", role: "reviewer", execution: task.execution, blockedBy: [] }
      assert.equal((await invoke("delegate", liveTask, liveCoordinator, "history-declare")).disposition, "declared")
      assert.equal((await invoke("report", { missionID: live.id, taskKey: liveTask.taskKey, outcome: "completed", summary: "History unaffected" },
        liveCoordinator, "history-readout")).disposition, "reported")
      const beforeDelete = await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })
      assert.equal(beforeDelete.missions.find(mission => mission.id === history[0].id).revision, history[0].revision + 10_020,
        "The real plugin reloads one long range and admits work on its neighbour")
      // The deletion's retention purge pushes the oldest settled deletion past the history, through native storage.remove.
      const settled = beforeDelete.cleanups.filter(item => item.pending === 0)
      assert.equal(settled.length, 20)
      const historyDeletion = { missionID: history[0].id, requestID: "native-history-delete",
        expectedRevision: beforeDelete.missions.find(mission => mission.id === history[0].id).revision }
      assertDocumentDeletion(await client.rpc(CODENOMAD_MISSIONS_RPC).delete(historyDeletion, { location }), historyDeletion,
        beforeDelete.missions.find(mission => mission.id === history[0].id).objective)
      const withHistory = await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })
      assert.equal(withHistory.missions.filter(mission => history.some(item => item.id === mission.id)).length, history.length - 1)
      assert.equal(withHistory.discardedEvents, 0)
      assert.equal(withHistory.cleanups.length, 20)
      assert(!withHistory.cleanups.some(item => item.missionID === settled.at(-1).missionID), "The oldest settled deletion was purged")
      // Inventory projects summaries and selected maps without starting live observation.
      const panel = (suffix = "") => http({ method: "GET", url: missionURL + suffix }).then(response => response.json())
      const finished = id => history.some(item => item.id === id)
      nativeSessionReads = []
      const listed = await panel()
      assert.equal(listed.available, true)
      assert.ok(listed.summariesVersion, "The bundle answers the list RPC")
      assert.deepEqual(listed.summaries.filter(row => finished(row.id)).map(row => [row.id, row.status, row.revision, row.updatedAt]),
        withHistory.missions.filter(mission => finished(mission.id)).map(mission => [mission.id, mission.status, mission.revision, mission.updatedAt]),
        "Finished missions list as rows in snapshot order")
      assert.ok(listed.missions.some(mission => mission.id === live.id), "The open mission's compact map is listed")
      assert(!listed.missions.some(mission => finished(mission.id)), "No finished map is loaded unasked")
      // Panel reads carry each body's descriptor in its place, as the bundle computes them from the same map.
      const included = await panel(`?include=${history[1].id}&summaries=${listed.summariesVersion}`)
      assert.deepEqual(nativeSessionReads, [], "Inventory reads do not observe native sessions, including omitted finished Missions")
      const liveActivity = await http({ method: "POST", url: `${missionURL}/panel-page`,
        payload: { source: "activity", missionID: live.id } })
      const actorReads = nativeSessionReads.flatMap(({ pathname, search }) => {
        if (pathname === "/api/session") {
          const parents = new URLSearchParams(search).getAll("parentID")
          assert.equal(parents.length, 1, "A native family read selects exactly one parent")
          return parents
        }
        return pathname.match(/^\/api\/session\/(ses_[^/]+)(?:\/inbox)?$/)?.[1] ?? []
      })
      nativeSessionReads = undefined
      assert.equal(liveActivity.statusCode, 200, liveActivity.body)
      const observation = liveActivity.json()
      assert.deepEqual([observation.available, observation.phase, observation.page.next], [true, "observed", undefined])
      const activity = JSON.parse(observation.page.pieces.map(piece => piece.text).join(""))
      assert.equal(activity.context.id, live.id)
      assert.deepEqual(activity.activity.actors.map(actor => actor.sessionId), [liveCoordinator])
      assert.deepEqual([...new Set(actorReads)], [liveCoordinator],
        "Live activity reads only the selected Mission's actor, even with finished history present")
      const finishedMap = compactMissionMap(withHistory.missions.find(mission => mission.id === history[1].id))
      assert.deepEqual(included.missions.find(mission => mission.id === history[1].id), finishedMap,
        "An included finished mission's range reads as its snapshot map, compact")
      assert.deepEqual((await panel(`/${history[1].id}`)).mission, finishedMap, "The single-mission read")
      assert.ok(finishedMap.bodies.objective?.digest && finishedMap.objective === undefined && finishedMap.excerpt, "with body descriptors in place of its bodies")
      assert.ok(withHistory.missions.find(mission => mission.id === history[1].id).objective, "The snapshot keeps its bodies")
      stage = "damaged native journal reads and write fence"
      // Out-of-band damage is visible to full journal reads immediately. Warm
      // clean hints with the fixture's fixed index clock before testing that split.
      const database = new DatabaseSync(path.join(root, "fixture.db"))
      try {
        database.exec("PRAGMA busy_timeout = 10000")
        assert.equal(journalEntries(database, `${journalRange}${settled.at(-1).missionID}/`), 0, "Native storage.remove cleared the purged range")
        assert.ok(journalEntries(database, journalRange) > 2_000, "The project still holds more than one mission's bound")
        const liveKey = database.prepare("SELECT key FROM kv WHERE key LIKE ? LIMIT 1").get(`${namespace}codenomad-missions/v2/%/${live.id}/%`)?.key
        assert.ok(liveKey, "The live mission's journal range is in the isolated native KV table")
        const strayKey = `${liveKey.slice(0, liveKey.indexOf(`/${live.id}/`))}/stray-history-probe`
        const insertStray = () => database.prepare("INSERT INTO kv(key,value,time_created,time_updated) VALUES(?,?,?,?)")
          .run(strayKey, JSON.stringify({ damaged: true }), Date.now(), Date.now())
        const removeStray = () => database.prepare("DELETE FROM kv WHERE key=?").run(strayKey)
        try {
          // Both steps advance beyond the staleness budget. The dirty/clean
          // transitions prove that real index rebuilds observed the fixture clock.
          const frozen = Number.MAX_SAFE_INTEGER - 120_000
          insertStray()
          await setIndexClock(frozen)
          assert.equal((await panel()).discardedEvents, 1, "The clock advance rebuilds the index over the stray entry")
          removeStray()
          await setIndexClock(Number.MAX_SAFE_INTEGER)
          assert.equal((await panel()).discardedEvents, 0, "A clean index is rebuilt and held at the fixed clock")
          insertStray()
          assert.equal((await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })).discardedEvents, 1, "Full reads see the entry at once")
          const inspectedLive = await invoke("inspect", { missionID: live.id }, liveCoordinator, "history-inspect")
          assert.equal(inspectedLive.mission.id, live.id)
          assert.equal(inspectedLive.mission.controlUnavailable, undefined, "inspect reads the mission's own range, not the whole journal")
          assert.equal((await panel()).discardedEvents, 0, "The panel list reads the hints, not the whole journal")
          const turns = requests.length
          await client.session.prompt({ sessionID: liveCoordinator, text: "History probe turn" })
          await client.session.wait({ sessionID: liveCoordinator }, { signal: AbortSignal.timeout(20_000) })
          const turn = requests.slice(turns).find(request => request.session === liveCoordinator)
          assert.ok(turn?.messages.includes("Only this coordinator session"), "The context hook found the coordinator without a full read")
          assert(!turn.messages.includes("Do not continue mission work"), "A full read would have stamped the damage and paused the context")
          // The fixture RPC reports tool errors as opaque defects; the retry below names the cause.
          await assert.rejects(invoke("delegate", { ...liveTask, taskKey: "history-refused" }, liveCoordinator, "history-refused"))
        } finally {
          removeStray()
          await setIndexClock()
        }
        // A private range's damage travels with every bounded view, even when the map can
        // no longer be reconstructed. This uses only this fixture's own newly created KV.
        const panelID = "msn_native_panel_damage", creationKey = `${journalRange}${panelID}/evt_created`, badKey = `${journalRange}${panelID}/evt_bad`
        const insert = database.prepare("INSERT INTO kv(key,value,time_created,time_updated) VALUES(?,?,?,?)")
        const created = { version: 1, projectID: live.projectID, missionID: panelID, id: "evt_created", type: "mission.created", projectCanonical: location.directory,
          objective: "Native panel damage", template: "custom", coordinator: { sessionID: "ses_panel_damage", title: "Panel", location }, createdAt: Date.now() }
        insert.run(creationKey, JSON.stringify(created), Date.now(), Date.now())
        insert.run(badKey, "{}", Date.now(), Date.now())
        const panelRequests = [{ source: "mission", missionID: panelID }, { source: "mission", missionID: panelID, field: "actors" },
          { source: "tasks", task: { missionID: panelID, offset: 0 } }]
        try {
          for (const input of panelRequests) {
            const rpc = await client.rpc(CODENOMAD_MISSIONS_RPC).panelPage(input, { location })
            const response = await http({ method: "POST", url: `${missionURL}/panel-page`, payload: input })
            assert.equal(response.statusCode, 200, response.body)
            assert.deepEqual(response.json(), rpc)
            assert.equal(rpc.available, true, response.body)
            assert.deepEqual([rpc.discardedEvents, rpc.controlUnavailable, rpc.notificationUnavailable, rpc.cleanupUnavailable], [1, true, true, true])
            assert.ok(response.bytes <= 65_536)
          }
          const damagedLive = await http({ method: "POST", url: `${missionURL}/panel-page`, payload: { source: "activity", missionID: panelID } })
          const damagedObservation = damagedLive.json()
          assert.deepEqual([damagedObservation.available, damagedObservation.phase, damagedObservation.discardedEvents,
            damagedObservation.controlUnavailable, damagedObservation.notificationUnavailable, damagedObservation.cleanupUnavailable], [true, "observed", 1, true, true, true])
          assert.ok(damagedLive.bytes <= 65_536)
          database.prepare("UPDATE kv SET value=? WHERE key=?").run("{}", creationKey)
          for (const input of [...panelRequests, { source: "activity", missionID: panelID }]) {
            const rpc = await client.rpc(CODENOMAD_MISSIONS_RPC).panelPage(input, { location })
            const response = await http({ method: "POST", url: `${missionURL}/panel-page`, payload: input })
            assert.deepEqual(rpc, { available: false, reason: "damaged" })
            assert.deepEqual(response.json(), rpc)
          }
        } finally {
          database.prepare("DELETE FROM kv WHERE key=?").run(creationKey)
          database.prepare("DELETE FROM kv WHERE key=?").run(badKey)
        }
      } finally { database.close() }
      assert.equal((await client.rpc(CODENOMAD_MISSIONS_RPC).snapshot({}, { location })).discardedEvents, 0)
      assert.equal((await invoke("delegate", { ...liveTask, taskKey: "history-refused" }, liveCoordinator, "history-accepted")).disposition, "declared",
        "Only the damage refused the declaration: its authoritative gate read the entry the hints had not seen")
      gate("finished history beyond one mission's bound: creation, declaration, readout, deletion and purge beside it; hinted reads and the panel list skip it, write gates read it")
      gate("bounded panel range damage, damaged absence and strict native success/refusal validation")
    } catch (error) {
      throw new Error(`${stage}: ${error.message}`, { cause: error })
    }
  }, {
    observeNativeRequest(method, pathname, search) {
      if (method === "GET" && /^\/api\/session(?:\/|$)/.test(pathname)) nativeSessionReads?.push({ pathname, search })
    },
  })
}
