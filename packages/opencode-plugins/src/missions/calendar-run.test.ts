import assert from "node:assert/strict"
import test from "node:test"
import { missionCalendarEventsSchema, missionCalendarOccurrence, runMissionCalendar, type MissionCalendarControl, type MissionCalendarNews } from "./calendar-run"
import { MissionControlError } from "./control-error"
import type { MissionJsonValue } from "./model"

type Fake = { id: string; status: "active" | "completed" | "failed"; runState: "prepared" | "running"; revision: number; coordinatorSessionId: string
  control?: { requestID: string; expectedRevision: number; action: "start"; pending: string[] } }

function fixture() {
  const missions = new Map<string, Fake>(), values = new Map<string, MissionJsonValue>(), calls: string[] = [], unusable = new Set<string>()
  // How a start is refused: saved but not admitted over the RPC or in process, or refused for good.
  let failStart: false | "rpc" | "local" | "damaged" = false, failDelete = false, failCreate = false, conversations = 0, clock = 1_000
  let failReadAfterCreate: string | undefined, reopenAfterCreate: string | undefined, reopenOnDelete: string | undefined
  const hungRetirements = new Set<string>()
  const releaseHungReads: (() => void)[] = []
  const retirementChecks: { id: string; signal: AbortSignal }[] = []
  const control = {
    create: async (input: { requestID: string; prepared?: boolean; coordinatorSessionID?: string }) => {
      calls.push(`create ${input.requestID} ${input.coordinatorSessionID ?? "new"}`)
      assert.equal(input.prepared, true)
      if (failCreate || input.coordinatorSessionID && unusable.has(input.coordinatorSessionID)) throw new Error("Coordinator unavailable")
      const id = `msn_${input.requestID}`
      if (!missions.has(id)) missions.set(id, { id, status: "active", runState: "prepared", revision: 1,
        coordinatorSessionId: input.coordinatorSessionID ?? `ses_${++conversations}` })
      if (reopenAfterCreate) {
        missions.get(reopenAfterCreate)!.status = "active"
        reopenAfterCreate = undefined
      }
      return { mission: missions.get(id)!, acknowledgement: "fresh" }
    },
    lifecycle: async (input: { missionID: string; requestID: string; expectedRevision: number }) => {
      calls.push(`start ${input.missionID} ${input.requestID} ${input.expectedRevision}`)
      const mission = missions.get(input.missionID)!
      if (failStart) {
        mission.runState = "running"; mission.revision = 2
        mission.control = { requestID: input.requestID, expectedRevision: input.expectedRevision, action: "start", pending: ["ses_coordinator"] }
        if (failStart === "local") throw new MissionControlError("Mission state saved; retry the remaining native controls", "control-pending")
        // A damaged journal also answers control-pending, with its control evidence unavailable.
        if (failStart === "damaged") Object.assign(mission, { controlUnavailable: true })
        // As the RPC rejects it: the start is saved, its admission is not.
        throw Object.assign(new Error("Mission state saved; retry the remaining native controls"), { type: "mission.rejected", data: { code: "control-pending" } })
      }
      mission.runState = "running"; mission.revision = 3; delete mission.control
      return { mission }
    },
    mission: async (id: string, signal?: AbortSignal) => {
      if (signal && hungRetirements.has(id)) {
        retirementChecks.push({ id, signal })
        await new Promise<void>(resolve => { releaseHungReads.push(resolve) })
      }
      if (id === failReadAfterCreate && missions.size > 1) {
        failReadAfterCreate = undefined
        throw new Error("Previous Mission read failed")
      }
      return { mission: missions.get(id) }
    },
    delete: async (input: { missionID: string; expectedRevision: number; deleteManagedSessions?: boolean }) => {
      calls.push(`delete ${input.missionID}`)
      assert.deepEqual([input.expectedRevision, input.deleteManagedSessions], [missions.get(input.missionID)!.revision, false])
      if (input.missionID === reopenOnDelete) {
        const previous = missions.get(input.missionID)!
        previous.status = "active"
        previous.revision++
        reopenOnDelete = undefined
        throw new MissionControlError("Mission revision changed", "revision-conflict")
      }
      if (failDelete) throw new Error("Delete refused")
      missions.delete(input.missionID)
      return { deleted: true }
    },
  } as unknown as MissionCalendarControl
  const storage = { get: async (key: string) => values.get(key), set: async (key: string, value: MissionJsonValue) => { values.set(key, value) } }
  const run = (number: number, news?: MissionCalendarNews, automationID = "aut_a", mission: Record<string, unknown> = {}, prepared?: string) =>
    runMissionCalendar(control, storage, "key", { automationID, run: number }, { objective: "Review", template: "custom", ...mission }, { news, prepared, now: () => clock += 1_000 })
  const prepare = (id: string, coordinatorSessionId = "ses_prepared") => { missions.set(id, { id, status: "active", runState: "prepared", revision: 1, coordinatorSessionId }) }
  return { missions, calls, run, unusable, prepare, failStarts: (value: typeof failStart) => { failStart = value }, failDeletes: (value: boolean) => { failDelete = value }, failCreates: (value: boolean) => { failCreate = value },
    failRetirementRead: (id: string) => { failReadAfterCreate = id },
    hangRetirementRead: (id: string) => { hungRetirements.add(id) },
    releaseRetirementReads: () => { releaseHungReads.forEach(release => release()) },
    retirementChecks,
    reopenAfterCreate: (id: string) => { reopenAfterCreate = id },
    reopenOnDelete: (id: string) => { reopenOnDelete = id },
    end: (id: string, status: Fake["status"] = "completed") => { missions.get(id)!.status = status } }
}
const launched = (missionID: string, history: unknown[] = [], coordinatorSessionID = "ses_1") => ({ outcome: "launched", missionID, status: "active", coordinatorSessionID, history, launches: history.length + 1 })

test("an occurrence is an Automation run's message and nothing else", () => {
  assert.deepEqual(missionCalendarOccurrence("msg_aut_01ABCdef_12"), { automationID: "aut_01ABCdef", run: 12 })
  for (const id of ["msg_aut_01ABCdef_0", "msg_aut_01ABCdef_12_send", "msg_01ABCdef_1", "aut_01ABCdef_1", "msg_aut_x-y_1"]) assert.equal(missionCalendarOccurrence(id), undefined)
})

test("a run creates and starts one Mission, and repeating it changes nothing", async () => {
  const f = fixture()
  assert.deepEqual(await f.run(1), launched("msn_calendar_aut_a_1"))
  assert.deepEqual(f.calls, ["create calendar_aut_a_1 new", "start msn_calendar_aut_a_1 calendar-start 1"])
  assert.deepEqual(await f.run(1), launched("msn_calendar_aut_a_1"))
  assert.equal(f.calls.filter(call => call.startsWith("start")).length, 1)
  assert.equal(f.missions.size, 1)
})

test("later runs wait while the launch is active; the next launch replaces it in the same conversation", async () => {
  const f = fixture()
  await f.run(1)
  assert.deepEqual(await f.run(2), { outcome: "waiting", missionID: "msn_calendar_aut_a_1", status: "active", coordinatorSessionID: "ses_1", history: [], launches: 1 })
  f.end("msn_calendar_aut_a_1")
  assert.deepEqual(await f.run(3), launched("msn_calendar_aut_a_3", [{ at: 2_000, outcome: "completed" }]))
  assert.deepEqual([...f.missions.keys()], ["msn_calendar_aut_a_3"], "one Mission at a time: the previous launch is gone")
  assert.equal(f.missions.get("msn_calendar_aut_a_3")!.coordinatorSessionId, "ses_1")
  f.end("msn_calendar_aut_a_3", "failed")
  assert.deepEqual((await f.run(4)).history, [{ at: 2_000, outcome: "completed" }, { at: 3_000, outcome: "failed" }])
})

test("a launch whose start did not finish is started by the next run with its original request", async () => {
  const f = fixture()
  f.failStarts("rpc")
  // The run still answers with its launch: the programming keeps naming it rather than the one it replaced.
  assert.deepEqual(await f.run(1), launched("msn_calendar_aut_a_1"))
  assert.equal((await f.run(2)).outcome, "waiting", "a start still refused fails no run either")
  f.failStarts(false)
  assert.equal((await f.run(3)).outcome, "waiting")
  assert.deepEqual(f.calls.slice(-1), ["start msn_calendar_aut_a_1 calendar-start 1"])
  assert.equal(f.missions.get("msn_calendar_aut_a_1")!.control, undefined)
  assert.equal(f.missions.size, 1)
})

test("only a start still pending is left to the next run; any other refusal fails the run", async () => {
  const local = fixture()
  local.failStarts("local")
  assert.equal((await local.run(1)).outcome, "launched", "the in-process refusal reads the same")
  const damaged = fixture()
  damaged.failStarts("damaged")
  await assert.rejects(damaged.run(1), /retry the remaining native controls/)
})

test("events gate the launch, and their news waits for the active launch", async () => {
  const f = fixture()
  let head = "a", reads = 0
  // Like the source readers: the first read only records where the source stands.
  const news: MissionCalendarNews = async previous => {
    reads++
    const old = previous[0]?.value as { oid?: string } | undefined
    return { checkpoints: [{ key: "a".repeat(64), kind: "remote-branch-commits", placementDigest: "b".repeat(64), value: { oid: head } }], changed: !!old && old.oid !== head }
  }
  assert.deepEqual(await f.run(1, news), { outcome: "idle", history: [], launches: 0 })
  assert.equal((await f.run(2, news)).outcome, "idle")
  assert.equal(f.calls.length, 0, "a run without news asks nothing of Missions")
  head = "b"
  assert.equal((await f.run(3, news)).missionID, "msn_calendar_aut_a_3")
  head = "c"
  assert.equal((await f.run(4, news)).outcome, "waiting")
  assert.equal(reads, 3, "an active launch leaves the events unread")
  f.end("msn_calendar_aut_a_3")
  assert.equal((await f.run(5, news)).missionID, "msn_calendar_aut_a_5", "the commit that landed meanwhile launches again")
  f.end("msn_calendar_aut_a_5")
  const asked = f.calls.length
  assert.deepEqual(await f.run(6, news), { outcome: "idle", missionID: "msn_calendar_aut_a_5", status: "completed", coordinatorSessionID: "ses_1", history: [{ at: 2_000, outcome: "completed" }], launches: 2 })
  assert.equal((await f.run(7, news)).outcome, "idle")
  assert.equal(f.calls.length, asked, "an ended launch without news is kept and not asked about again")
  assert.deepEqual([...f.missions.keys()], ["msn_calendar_aut_a_5"])
  // Events that cannot be read are no failed run: nothing changes, and the commit that landed meanwhile launches once they are read.
  head = "d"
  const unreadable: MissionCalendarNews = async () => { throw new Error("Network unreachable") }
  assert.deepEqual([(await f.run(8, unreadable)).outcome, (await f.run(9, unreadable)).outcome, f.calls.length], ["unread", "unread", asked])
  assert.equal((await f.run(10, news)).missionID, "msn_calendar_aut_a_10")
})

test("a launch coordinates in the conversation the programming names, else the one its launches use, else a new one", async () => {
  const f = fixture()
  await f.run(1)
  f.end("msn_calendar_aut_a_1")
  f.unusable.add("ses_1")
  assert.deepEqual(await f.run(2), launched("msn_calendar_aut_a_2", [{ at: 2_000, outcome: "completed" }], "ses_2"))
  f.end("msn_calendar_aut_a_2")
  // The named conversation cannot coordinate: the launch stays in the conversation the previous ones used.
  f.unusable.add("ses_named")
  f.calls.length = 0
  assert.equal((await f.run(3, undefined, "aut_a", { coordinatorSessionID: "ses_named" })).coordinatorSessionID, "ses_2")
  assert.deepEqual(f.calls.filter(call => call.startsWith("create")), ["create calendar_aut_a_3 ses_named", "create calendar_aut_a_3 ses_2"])
  f.end("msn_calendar_aut_a_3")
  f.unusable.add("ses_2")
  assert.equal((await f.run(4, undefined, "aut_a", { coordinatorSessionID: "ses_named" })).coordinatorSessionID, "ses_3")
  f.end("msn_calendar_aut_a_4")
  f.unusable.delete("ses_named")
  assert.equal((await f.run(5, undefined, "aut_a", { coordinatorSessionID: "ses_named" })).coordinatorSessionID, "ses_named")
})

test("a launch nothing can create leaves the programmed Mission as it was", async () => {
  const f = fixture()
  await f.run(1)
  f.end("msn_calendar_aut_a_1")
  f.failCreates(true)
  await assert.rejects(f.run(2), /Coordinator unavailable/)
  await assert.rejects(f.run(3), /Coordinator unavailable/)
  assert.deepEqual([...f.missions.keys()], ["msn_calendar_aut_a_1"], "the previous launch is still there")
  assert.equal(f.calls.some(call => call.startsWith("delete")), false)
  f.failCreates(false)
  assert.deepEqual(await f.run(4), launched("msn_calendar_aut_a_4", [{ at: 2_000, outcome: "completed" }]))
  assert.deepEqual([...f.missions.keys()], ["msn_calendar_aut_a_4"])
})

test("a removal that fails never holds the launch and is tried again by the next one", async () => {
  const f = fixture()
  await f.run(1)
  f.end("msn_calendar_aut_a_1")
  f.failDeletes(true)
  assert.equal((await f.run(2)).missionID, "msn_calendar_aut_a_2")
  assert.equal(f.missions.size, 2)
  f.failDeletes(false)
  f.end("msn_calendar_aut_a_2")
  assert.equal((await f.run(3)).missionID, "msn_calendar_aut_a_3")
  assert.deepEqual([...f.missions.keys()], ["msn_calendar_aut_a_3"])
})

test("a launch seen ended that a person resumed is waited for again", async () => {
  const f = fixture()
  let changed = false
  const news: MissionCalendarNews = async () => ({ checkpoints: [], changed })
  changed = true
  await f.run(1, news)
  f.end("msn_calendar_aut_a_1", "failed")
  changed = false
  assert.equal((await f.run(2, news)).status, "failed")
  f.missions.get("msn_calendar_aut_a_1")!.status = "active"
  changed = true
  assert.deepEqual([(await f.run(3, news)).outcome, f.missions.size], ["waiting", 1])
})

test("the Automations of one programmed Mission share its launch, even when due at the same instant", async () => {
  const f = fixture()
  const results = await Promise.all([f.run(1, undefined, "aut_morning"), f.run(1, undefined, "aut_weekly")])
  assert.deepEqual(results.map(result => [result.outcome, result.missionID]), [["launched", "msn_calendar_aut_morning_1"], ["waiting", "msn_calendar_aut_morning_1"]])
  f.end("msn_calendar_aut_morning_1")
  assert.equal((await f.run(2, undefined, "aut_weekly")).missionID, "msn_calendar_aut_weekly_2")
  assert.equal(f.missions.size, 1)
})

test("a programmed Mission waits only for events read from Git and the forges", () => {
  assert.equal(missionCalendarEventsSchema.safeParse([{ kind: "files-changed", paths: ["package.json"] }]).success, true)
  for (const event of [{ kind: "mission-completed", missionID: "msn_other" }, { kind: "conversation-message", conversationID: "ses_other" }])
    assert.equal(missionCalendarEventsSchema.safeParse([event]).success, false)
})

test("the Mission prepared with the programming is what the first launch starts", async () => {
  const f = fixture()
  f.prepare("msn_prepared")
  let changed = false
  const news: MissionCalendarNews = async () => ({ checkpoints: [], changed })
  const run = (number: number) => f.run(number, news, "aut_a", {}, "msn_prepared")
  assert.deepEqual(await run(1), { outcome: "idle", missionID: "msn_prepared", history: [], launches: 0 })
  assert.equal(f.calls.length, 0, "waiting for news asks nothing of Missions")
  changed = true
  assert.deepEqual(await run(2), launched("msn_prepared", [], "ses_prepared"))
  assert.deepEqual(f.calls, ["start msn_prepared calendar-start 1"], "started, not created")
  assert.equal((await run(3)).outcome, "waiting")
  f.end("msn_prepared")
  assert.deepEqual(await run(4), launched("msn_calendar_aut_a_4", [{ at: 3_000, outcome: "completed" }], "ses_prepared"))
  assert.deepEqual([...f.missions.keys()], ["msn_calendar_aut_a_4"])
})

test("a prepared Mission a person started, removed or replaced by an edit is followed", async () => {
  const started = fixture()
  started.prepare("msn_prepared")
  started.missions.get("msn_prepared")!.runState = "running"
  const byHand = await started.run(1, undefined, "aut_a", {}, "msn_prepared")
  assert.deepEqual([byHand.outcome, byHand.launches, started.missions.size], ["waiting", 1, 1], "a launch started by hand counts")
  const removed = fixture()
  assert.equal((await removed.run(1, undefined, "aut_a", {}, "msn_gone")).missionID, "msn_calendar_aut_a_1")
  const edited = fixture()
  edited.prepare("msn_first"); edited.prepare("msn_second")
  const quiet: MissionCalendarNews = async () => ({ checkpoints: [], changed: false })
  assert.equal((await edited.run(1, quiet, "aut_a", {}, "msn_first")).missionID, "msn_first")
  assert.equal((await edited.run(2, quiet, "aut_b", {}, "msn_second")).missionID, "msn_second")
  assert.equal((await edited.run(3, undefined, "aut_b", {}, "msn_second")).missionID, "msn_second")
  assert.deepEqual(edited.calls, ["start msn_second calendar-start 1"])
})

test("a failed retirement read leaves cleanup for the next launch without delaying Play", async () => {
  const f = fixture()
  await f.run(1)
  f.end("msn_calendar_aut_a_1")
  f.failRetirementRead("msn_calendar_aut_a_1")
  assert.equal((await f.run(2)).outcome, "launched")
  assert.equal(f.missions.get("msn_calendar_aut_a_2")!.runState, "running")
  assert.equal(f.missions.has("msn_calendar_aut_a_1"), true)
  f.end("msn_calendar_aut_a_2")
  await f.run(3)
  assert.deepEqual([...f.missions.keys()], ["msn_calendar_aut_a_3"])
})

test("hung retirement reads get five seconds each within a ten-second Play budget", { timeout: 5_000 }, async t => {
  const f = fixture()
  t.after(f.releaseRetirementReads)
  f.failDeletes(true)
  const predecessors = [1, 2, 3].map(run => `msn_calendar_aut_a_${run}`)
  for (const [index, id] of predecessors.entries()) {
    await f.run(index + 1)
    f.end(id)
  }
  predecessors.forEach(f.hangRetirementRead)

  let elapsed = 0
  t.mock.method(performance, "now", () => elapsed)
  t.mock.timers.enable({ apis: ["setTimeout"] })
  const tick = async (ms: number) => {
    elapsed += ms
    t.mock.timers.tick(ms)
    await new Promise<void>(resolve => setImmediate(resolve))
  }
  const launch = f.run(4)
  await tick(0)
  await tick(4_999)
  assert.deepEqual(f.retirementChecks.map(({ id, signal }) => [id, signal.aborted]), [[predecessors[2], false]])
  await tick(1)
  assert.deepEqual(f.retirementChecks.map(({ id, signal }) => [id, signal.aborted]), [
    [predecessors[2], true], [predecessors[1], false],
  ])
  await tick(5_000)
  assert.equal((await launch).outcome, "launched")
  assert.deepEqual(f.retirementChecks.map(({ id, signal }) => [id, signal.aborted]), [
    [predecessors[2], true], [predecessors[1], true],
  ])
  assert.equal(f.missions.get("msn_calendar_aut_a_4")!.runState, "running")
  assert.ok(predecessors.every(id => f.missions.has(id)))
})

test("a previous launch reopened during creation holds Play across repeated and later occurrences", async () => {
  const f = fixture()
  const first = "msn_calendar_aut_a_1", next = "msn_calendar_aut_a_2"
  await f.run(1)
  f.end(first, "failed")
  f.reopenAfterCreate(first)
  assert.equal((await f.run(2)).outcome, "waiting")
  assert.equal((await f.run(2)).outcome, "waiting")
  assert.equal((await f.run(3)).outcome, "waiting")
  assert.equal(f.missions.get(next)!.runState, "prepared")
  f.end(first)
  const released = await f.run(4)
  assert.equal(released.missionID, next)
  assert.deepEqual(released.history, [{ at: 2_000, outcome: "completed" }])
  assert.equal(f.missions.get(next)!.runState, "running")
  assert.equal(f.missions.has(first), false)
})

test("a previous launch reopened at deletion holds the already prepared replacement", async () => {
  const f = fixture()
  const first = "msn_calendar_aut_a_1", next = "msn_calendar_aut_a_2"
  await f.run(1)
  f.end(first, "failed")
  f.reopenOnDelete(first)
  assert.equal((await f.run(2)).outcome, "waiting")
  assert.equal(f.missions.get(next)!.runState, "prepared")
  f.end(first)
  const released = await f.run(3)
  assert.equal(released.missionID, next)
  assert.deepEqual(released.history, [{ at: 2_000, outcome: "completed" }])
  assert.equal(f.missions.get(next)!.runState, "running")
})

test("a repeated occurrence after the user deleted its launch returns removed instead of recreating", async () => {
  const f = fixture()
  await f.run(1)
  f.missions.delete("msn_calendar_aut_a_1")
  const callsBefore = f.calls.length
  const repeated = await f.run(1)
  assert.equal(repeated.outcome, "launched")
  assert.equal(repeated.status, "removed")
  assert.equal(f.missions.size, 0, "repeated run must not recreate a deleted launch")
  assert.ok(!f.calls.slice(callsBefore).some(call => call.startsWith("create ")))
})
