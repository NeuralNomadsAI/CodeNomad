import assert from "node:assert/strict"
import { setImmediate } from "node:timers/promises"
import { describe, it } from "node:test"
import { DateTime, Effect, type Schema } from "effect"
import {
  USAGE_KEY_LIMIT, chargedState, decideUsageAttribution, hasUsageKey, isValidUsageDelta,
  matchesUsage, mergeUsageKeys, preserveAccounting, usageEventKey, usageSettled,
} from "./budget-attribution"
import { projectMissionLinks, projectMissionSummary, projectParentLinks, renderMissionContext } from "./runtime-format"
import {
  MISSION_V3_VERSION, decodeMissionDoc, missionDocKey, projectTokenFor, publicMission,
  validateMissionDocInvariants, type Autonomy, type MissionDocV3,
} from "./schema"
import { commitMissionWrites, repairTerminalDocs } from "./store-commit"
import type { MissionStorageAdapter } from "./store"
import { createMockPluginHarness, harnessStore, type MockHarness } from "./test-harness"

const CALENDAR_RULE = {
  id: "sch_d06",
  enabled: true,
  name: "D06 job",
  kind: "mission" as const,
  trigger: { type: "every" as const, every: "1 hour" },
}

const TOKENS = (input: number, output = 0) => ({
  input, output, reasoning: 0, cache: { read: 0, write: 0 },
})

/** Deterministic microtask/check-phase drain (zero setTimeout/sleep). */
async function flushUntil(predicate: () => boolean, maxTicks = 120): Promise<void> {
  for (let i = 0; i < maxTicks; i++) {
    if (predicate()) return
    await setImmediate()
  }
  assert.ok(predicate(), "Deterministic condition did not settle within immediate ticks")
}

function makeAutonomy(overrides: Partial<Autonomy> = {}): Autonomy {
  return {
    phase: "working",
    turns: 0,
    stalls: 0,
    attempts: 0,
    since: 1_000,
    tokens: 0,
    cost: 0,
    tokenBudget: 100,
    ...overrides,
  }
}

function makeDoc(overrides: Partial<MissionDocV3> = {}): MissionDocV3 {
  return {
    version: MISSION_V3_VERSION,
    id: "msn_d06",
    projectID: "prj_demo",
    projectCanonical: "/repo/demo",
    parentID: null,
    rootID: "msn_d06",
    title: "Budget Audit",
    objective: "Verify budget attribution",
    template: "custom",
    status: "running",
    sessionID: "ses_coord",
    autoReport: false,
    nodes: [],
    schedules: [],
    launches: 1,
    runs: [{ id: "run_1", trigger: "manual", status: "running", startedAt: 1_000 }],
    reports: [],
    autonomy: makeAutonomy(),
    revision: 1,
    createdAt: 1_000,
    updatedAt: 1_000,
    ...overrides,
  }
}

async function readReloaded(h: MockHarness, missionID: string): Promise<{
  readonly beforeDoc: MissionDocV3
  readonly afterDoc: MissionDocV3
  readonly beforePublic: ReturnType<typeof publicMission>
  readonly afterPublic: ReturnType<typeof publicMission>
  readonly beforeContext: string
  readonly afterContext: string
}> {
  const beforeRpc = await h.callRpc("document", { missionID })
  const store = harnessStore(h, beforeRpc.mission)
  const stored = await store.get(missionID)
  assert.ok(stored, `Mission ${missionID} missing from storage`)
  const key = missionDocKey(store.projectToken, missionID)
  const raw = h.storageData.get(key)
  assert.ok(raw !== undefined, `Raw KV entry missing for ${key}`)
  const reloaded = decodeMissionDoc(JSON.parse(JSON.stringify(raw)))
  return {
    beforeDoc: projectMissionSummary(stored),
    afterDoc: projectMissionSummary(reloaded),
    beforePublic: publicMission(projectMissionSummary(stored)),
    afterPublic: publicMission(projectMissionSummary(reloaded)),
    beforeContext: renderMissionContext(projectMissionSummary(stored)),
    afterContext: renderMissionContext(projectMissionSummary(reloaded)),
  }
}

describe("D06 pure budget attribution contract (state + fact -> decision -> effect -> receipt)", () => {
  it("extracts stable event keys and rejects invalid/negative/zero usage deltas", () => {
    assert.equal(usageEventKey({ id: "evt_1" }), "evt:evt_1")
    assert.equal(usageEventKey({ durable: { aggregateID: "ses_1", seq: 7 } }), "dur:ses_1:7")
    assert.equal(usageEventKey({}), undefined)

    assert.equal(isValidUsageDelta(10, 0.1), true)
    assert.equal(isValidUsageDelta(0, 0.05), true)
    assert.equal(isValidUsageDelta(10, 0), true)
    assert.equal(isValidUsageDelta(0, 0), false)
    assert.equal(isValidUsageDelta(-1, 0.1), false)
    assert.equal(isValidUsageDelta(10, -0.01), false)
    assert.equal(isValidUsageDelta(Number.NaN, 0.1), false)
    assert.equal(isValidUsageDelta(Number.POSITIVE_INFINITY, 0.1), false)
  })

  it("deduplicates event keys, bounds history, and preserves monotonic accounting across transitions", () => {
    const base = makeAutonomy({ tokens: 40, cost: 0.4, tokenBudget: 50, usageKeys: ["evt:1"] })
    const charged = chargedState(base, {
      runID: "run_1", sessionID: "ses_coord", revision: 1, tokens: 50, cost: 0.5, eventKeys: ["evt:1", "evt:2"],
    })
    assert.equal(charged.tokens, 50)
    assert.equal(charged.cost, 0.5)
    assert.equal(charged.phase, "budget")
    assert.deepEqual(charged.usageKeys, ["evt:1", "evt:2"])
    assert.equal(hasUsageKey(charged, "evt:2"), true)
    assert.equal(usageSettled(charged, {
      runID: "run_1", sessionID: "ses_coord", revision: 1, tokens: 50, cost: 0.5, eventKeys: ["evt:2"],
    }), true)

    // Stale async transition cannot roll back tokens, cost, keys, tokenBudget, or budget exhaustion.
    const staleProposed = makeAutonomy({ tokens: 10, cost: 0.1, phase: "working", turns: 2, tokenBudget: undefined })
    const preserved = preserveAccounting(charged, staleProposed)
    assert.equal(preserved.tokens, 50)
    assert.equal(preserved.cost, 0.5)
    assert.equal(preserved.tokenBudget, 50)
    assert.equal(preserved.phase, "budget")
    assert.equal(preserved.turns, 2)
    assert.deepEqual(preserved.usageKeys, ["evt:1", "evt:2"])

    // FIFO eviction beyond USAGE_KEY_LIMIT (64) settles once strictly newer usage fills the window.
    const fullWindow = Array.from({ length: USAGE_KEY_LIMIT }, (_, i) => `evt:${i + 2}`)
    assert.equal(
      usageSettled(
        makeAutonomy({ tokens: 650, cost: 6.5, usageKeys: fullWindow }),
        { runID: "run_1", sessionID: "ses_coord", revision: 1, tokens: 640, cost: 6.4, eventKeys: ["evt:1", ...fullWindow.slice(0, -1)] },
      ),
      true,
    )
    assert.equal(
      usageSettled(
        makeAutonomy({ tokens: 650, cost: 6.5, usageKeys: fullWindow }),
        { runID: "run_1", sessionID: "ses_coord", revision: 1, tokens: 10, cost: 0.1, eventKeys: ["evt:1"] },
      ),
      true,
    )
    // Equal totals with a missing key are not settled yet.
    assert.equal(
      usageSettled(
        makeAutonomy({ tokens: 640, cost: 6.4, usageKeys: fullWindow }),
        { runID: "run_1", sessionID: "ses_coord", revision: 1, tokens: 640, cost: 6.4, eventKeys: ["evt:1"] },
      ),
      false,
    )

    // History cap bounds stored keys deterministically.
    const many = Array.from({ length: USAGE_KEY_LIMIT + 10 }, (_, i) => `evt:${i}`)
    const merged = mergeUsageKeys(["evt:0", "evt:1"], many)!
    assert.equal(merged.length, USAGE_KEY_LIMIT)
    assert.equal(merged[0], "evt:10")
    assert.equal(merged.at(-1), `evt:${USAGE_KEY_LIMIT + 9}`)
  })

  it("decides reject, dedup, and charge deterministically across pass, turn, and shell boundaries", () => {
    const doc = makeDoc({
      autonomy: makeAutonomy({ since: 2_000, turns: 1, tokens: 20, cost: 0.2, usageKeys: ["evt:seen"] }),
    })

    // Valid bound charge
    const ok = decideUsageAttribution({
      doc, sid: "ses_coord", runID: "run_1", bound: true, created: 2_100, tokens: 15, cost: 0.15, eventKey: "evt:new",
    })
    assert.equal(ok.action, "charge")
    if (ok.action === "charge") {
      assert.equal(ok.runID, "run_1")
      assert.equal(ok.usage.tokens, 35)
      assert.equal(ok.usage.cost, 0.35)
      assert.deepEqual(ok.usage.eventKeys, ["evt:new"])
    }

    // Duplicate event key -> dedup (no write)
    const dup = decideUsageAttribution({
      doc, sid: "ses_coord", runID: "run_1", bound: true, created: 2_100, tokens: 15, cost: 0.15, eventKey: "evt:seen",
    })
    assert.equal(dup.action, "dedup")

    // Unbound step predating turn/resume boundary (since = 2000, startedAt = 1000) -> reject
    const beforeTurn = decideUsageAttribution({
      doc, sid: "ses_coord", runID: "run_1", bound: false, created: 1_500, tokens: 15, cost: 0.15,
    })
    assert.deepEqual(beforeTurn, { action: "reject", reason: "before-turn" })

    // Pass mismatch -> reject
    const wrongPass = decideUsageAttribution({
      doc, sid: "ses_coord", runID: "run_old", bound: true, created: 2_100, tokens: 15, cost: 0.15,
    })
    assert.deepEqual(wrongPass, { action: "reject", reason: "pass-mismatch" })

    // Opening rejected -> stop ancestor charging
    const beforeOpening = decideUsageAttribution({
      doc, sid: "ses_coord", runID: "run_1", bound: true, created: 2_100, tokens: 15, cost: 0.15, openingRejected: true,
    })
    assert.deepEqual(beforeOpening, { action: "reject", stopAncestors: true, reason: "before-opening" })

    // Matches usage fences stopped and wrong pass
    assert.equal(matchesUsage(doc, { runID: "run_1", sessionID: "ses_coord", revision: 1, tokens: 20, cost: 0.2 }), true)
    assert.equal(matchesUsage({ ...doc, status: "stopped" }, { runID: "run_1", sessionID: "ses_coord", revision: 1, tokens: 20, cost: 0.2 }), false)
  })

  it("rejects corrupted negative or NaN autonomy accounting in schema invariants", () => {
    assert.doesNotThrow(() => validateMissionDocInvariants(makeDoc()))
    assert.throws(() => validateMissionDocInvariants(makeDoc({ autonomy: makeAutonomy({ tokens: -1 }) })), /tokens/)
    assert.throws(() => validateMissionDocInvariants(makeDoc({ autonomy: makeAutonomy({ cost: Number.NaN }) })), /cost/)
    assert.throws(() => validateMissionDocInvariants(makeDoc({ autonomy: makeAutonomy({ tokenBudget: 0 }) })), /tokenBudget/)
    assert.throws(() => validateMissionDocInvariants(makeDoc({ autonomy: makeAutonomy({ budgetBase: -5 }) })), /budgetBase/)
  })
})

describe("D06 Scenario 1 — Repeated report, duplicate step event, and commit retry idempotence", () => {
  it("deduplicates repeated session.step.ended events before and after storage reload", async () => {
    let clock = 10_000
    const now = () => (clock += 10)
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const created = await h.callRpc("create", { title: "Dedup", objective: "Check", start: true, tokenBudget: 50 })
      const sid = created.sessionID as string
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))

      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.25, tokens: TOKENS(20, 5) }, undefined, {
        id: "evt_step_1",
      })
      await flushUntil(() => [...h.storageData.values()].some(d => (d as any)?.id === created.id && (d as any)?.autonomy?.tokens === 25))
      const afterFirst = await readReloaded(h, created.id)
      const revAfterFirst = afterFirst.beforeDoc.revision

      // Replay the exact same durable event ID on the same live harness
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.25, tokens: TOKENS(20, 5) }, undefined, {
        id: "evt_step_1",
      })
      await setImmediate()
      await setImmediate()

      const afterDup = await readReloaded(h, created.id)
      assert.equal(afterDup.beforeDoc.autonomy?.tokens, 25)
      assert.equal(afterDup.beforeDoc.autonomy?.cost, 0.25)
      assert.equal(afterDup.beforeDoc.revision, revAfterFirst)
      assert.deepEqual(afterDup.afterPublic, afterDup.beforePublic)
      assert.equal(afterDup.afterContext, afterDup.beforeContext)
      // Internal usageKeys never leak into publicMission
      assert.equal("usageKeys" in (afterDup.beforePublic.autonomy ?? {}), false)

      // Reload into a fresh plugin instance and replay the same event ID again
      await h.dispose()
      const reloaded = await createMockPluginHarness({
        autonomous: true, skipStartupReconcile: true, now, storageData: h.storageData, sessions: h.sessions,
      })
      try {
        await Effect.runPromise(reloaded.contextHooks[0]!({ sessionID: sid, system: [] }))
        await reloaded.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.25, tokens: TOKENS(20, 5) }, undefined, {
          id: "evt_step_1",
        })
        await setImmediate()
        await setImmediate()
        const check = await readReloaded(reloaded, created.id)
        assert.equal(check.afterDoc.autonomy?.tokens, 25)
        assert.equal(check.afterDoc.autonomy?.cost, 0.25)
        assert.equal(check.afterDoc.revision, revAfterFirst)
        assert.deepEqual(check.afterPublic, afterDup.afterPublic)
      } finally {
        await reloaded.dispose()
      }
    } finally {
      await h.dispose()
    }
  })

  it("rejects duplicate sequential and concurrent mission_report calls on an autonomous Mission without double settlement", async () => {
    let clock = 20_000
    const now = () => (clock += 10)
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const m = await h.callRpc("create", { title: "Once", objective: "Report once", start: true, tokenBudget: 50 })
      const sid = m.sessionID as string

      // Concurrent duplicate reports racing for the lifecycle lock
      const [first, second] = await Promise.allSettled([
        h.callTool("mission_report", { outcome: "completed", summary: "First completion" }, sid),
        h.callTool("mission_report", { outcome: "completed", summary: "Duplicate completion" }, sid),
      ])
      const fulfilled = [first, second].filter(r => r.status === "fulfilled")
      const rejected = [first, second].filter(r => r.status === "rejected")
      assert.equal(fulfilled.length, 1)
      assert.equal(rejected.length, 1)
      assert.match(String((rejected[0] as PromiseRejectedResult).reason), /Mission is not running/)

      // Sequential duplicate also rejected
      await assert.rejects(
        h.callTool("mission_report", { outcome: "completed", summary: "Third duplicate" }, sid),
        /Mission is not running/,
      )

      const view = await readReloaded(h, m.id)
      assert.equal(view.beforeDoc.status, "completed")
      assert.equal(view.beforeDoc.reports.length, 1)
      assert.deepEqual(view.afterPublic, view.beforePublic)
      assert.equal(view.afterContext, view.beforeContext)
    } finally {
      await h.dispose()
    }
  })

  it("confirms lost write acks and lost rollback acks cleanly in commitMissionWrites without double-applying", async () => {
    const projectToken = projectTokenFor("prj_demo", "/repo/demo")
    const backing = new Map<string, Schema.Json>()
    let failFirstSet = true
    let failRollbackAck = true
    let failSecondDoc = true

    const storage: MissionStorageAdapter = {
      async get(key) { return backing.get(key) },
      async set(key, value) {
        if (key.endsWith("/msn_a") && failFirstSet) {
          failFirstSet = false
          backing.set(key, JSON.parse(JSON.stringify(value)))
          throw new Error("network timeout after write landed")
        }
        if (key.endsWith("/msn_b") && failSecondDoc) {
          failSecondDoc = false
          throw new Error("second doc refused")
        }
        if (key.endsWith("/msn_c") && failRollbackAck) {
          failRollbackAck = false
          backing.set(key, JSON.parse(JSON.stringify(value)))
          throw new Error("rollback ack lost after landing")
        }
        backing.set(key, JSON.parse(JSON.stringify(value)))
      },
      async remove(key) { backing.delete(key) },
      async scan() { return { entries: [] } },
    }

    // 1. Lost write ack on single doc with "confirm": confirms stored doc, succeeds once.
    const beforeA = makeDoc({ id: "msn_a", rootID: "msn_a", revision: 1 })
    const afterA = makeDoc({ id: "msn_a", rootID: "msn_a", revision: 2, autonomy: makeAutonomy({ tokens: 30, cost: 0.3 }) })
    backing.set(missionDocKey(projectToken, "msn_a"), beforeA as unknown as Schema.Json)
    await commitMissionWrites(storage, projectToken, [{ before: beforeA, after: afterA }], "confirm")
    assert.deepEqual(backing.get(missionDocKey(projectToken, "msn_a")), afterA)

    // 2. Multi-write failure with lost rollback ack on middle doc still rolls back earlier doc.
    const beforeC0 = makeDoc({ id: "msn_c0", rootID: "msn_c0", revision: 1 })
    const afterC0 = makeDoc({ id: "msn_c0", rootID: "msn_c0", revision: 2 })
    const beforeC = makeDoc({ id: "msn_c", rootID: "msn_c", revision: 1 })
    const afterC = makeDoc({ id: "msn_c", rootID: "msn_c", revision: 2 })
    const beforeB = makeDoc({ id: "msn_b", rootID: "msn_b", revision: 1 })
    const afterB = makeDoc({ id: "msn_b", rootID: "msn_b", revision: 2 })
    backing.set(missionDocKey(projectToken, "msn_c0"), beforeC0 as unknown as Schema.Json)
    backing.set(missionDocKey(projectToken, "msn_c"), beforeC as unknown as Schema.Json)
    backing.set(missionDocKey(projectToken, "msn_b"), beforeB as unknown as Schema.Json)

    // First set on msn_c succeeds (disable failRollbackAck until rollback phase)
    failRollbackAck = false
    let msnCWrites = 0
    const origSet = storage.set
    storage.set = async (key, value) => {
      if (key.endsWith("/msn_c") && ++msnCWrites === 2) {
        backing.set(key, JSON.parse(JSON.stringify(value)))
        throw new Error("lost rollback ack")
      }
      return origSet(key, value)
    }
    await assert.rejects(
      commitMissionWrites(storage, projectToken, [
        { before: beforeC0, after: afterC0 },
        { before: beforeC, after: afterC },
        { before: beforeB, after: afterB },
      ]),
      /second doc refused/,
    )
    // All three documents are restored to their pre-commit states.
    assert.deepEqual(backing.get(missionDocKey(projectToken, "msn_c0")), beforeC0)
    assert.deepEqual(backing.get(missionDocKey(projectToken, "msn_c")), beforeC)
    assert.deepEqual(backing.get(missionDocKey(projectToken, "msn_b")), beforeB)
  })

  it("refuses mission_report inside store.update when budget exhausts between fresh read and commit, preserving phase='budget'", async () => {
    let clock = 30_000
    const now = () => (clock += 10)
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const m = await h.callRpc("create", { title: "Race", objective: "Budget wins", start: true, tokenBudget: 10 })
      const sid = m.sessionID as string
      const docKey = [...h.storageData.keys()].find(k => k.endsWith(`/${m.id}`))!
      const origGet = h.ctx.storage.get
      let reportGets = 0
      // During mission_report: read #1 (fresh pre-check) sees running/working;
      // right before read #2 (inside store.update), another writer commits phase='budget' while still status='running'.
      Object.assign(h.ctx.storage, {
        get: (key: string) => {
          if (key === docKey) {
            reportGets++
            if (reportGets === 2) {
              const cur = h.storageData.get(docKey) as MissionDocV3
              assert.ok(cur.autonomy)
              h.storageData.set(docKey, {
                ...cur,
                revision: cur.revision + 1,
                autonomy: { ...cur.autonomy, tokens: 10, cost: 0.1, phase: "budget" },
              } as unknown as Schema.Json)
            }
          }
          return origGet(key)
        },
      })
      try {
        await assert.rejects(
          h.callTool("mission_report", { outcome: "completed", summary: "Too late" }, sid),
          /Mission token budget exhausted/,
        )
      } finally {
        Object.assign(h.ctx.storage, { get: origGet })
      }
      await flushUntil(() => {
        const stored = h.storageData.get(docKey) as MissionDocV3 | undefined
        return stored?.status === "paused" && stored?.autonomy?.phase === "budget"
      })
      const view = await readReloaded(h, m.id)
      assert.equal(view.beforeDoc.status, "paused")
      assert.equal(view.beforeDoc.autonomy?.phase, "budget")
      assert.equal(view.beforeDoc.autonomy?.tokens, 10)
      assert.equal(view.beforeDoc.reports.length, 0)
      assert.deepEqual(view.afterPublic, view.beforePublic)
    } finally {
      await h.dispose()
    }
  })
})

describe("D06 Scenario 2 — Pass transition (Pass 1 -> Pass 2): zero cross-pass leakage", () => {
  it("clears reportedRunID on Pass 2 so delayed Pass 1 usage never leaks into Pass 2 even after Pass 2 closes without report", async () => {
    let clock = 40_000
    const now = () => (clock += 100)
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const m = await h.callRpc("create", {
        title: "Scheduled", objective: "Pass isolation", start: true, tokenBudget: 50, schedules: [CALENDAR_RULE],
      })
      const sid = m.sessionID as string
      const storedDoc = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as MissionDocV3

      // Pass 1: bind step, report completed (sets reportedRunID = run_1)
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
      const pass1RunID = storedDoc().runs[0]!.id
      await h.callTool("mission_report", { outcome: "completed", summary: "Pass 1 done" }, sid)
      assert.equal(storedDoc().reportedRunID, pass1RunID)
      assert.equal(storedDoc().status, "idle")

      // Pass 2: fire schedule tick -> resets autonomy accounting AND clears reportedRunID
      const tick = await h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: CALENDAR_RULE.id }, sid)
      assert.equal(tick.outcome, "fired")
      assert.equal(storedDoc().reportedRunID, undefined)
      assert.equal(storedDoc().autonomy?.tokens, 0)
      assert.equal(storedDoc().autonomy?.cost, 0)

      // Simulate Pass 2 closing with phase='finished' without a coordinator report (e.g. idle pass settlement)
      const key = [...h.storageData.keys()].find(k => k.endsWith(`/${m.id}`))!
      const curP2 = storedDoc()
      assert.ok(curP2.autonomy)
      const p2: MissionDocV3 = {
        ...curP2,
        status: "idle",
        runs: [curP2.runs[0]!, { ...curP2.runs[1]!, status: "completed", endedAt: now(), summary: "Pass 2 settled" }],
        autonomy: { ...curP2.autonomy, phase: "finished", tokens: 5, cost: 0.05 },
        revision: curP2.revision + 1,
      }
      h.storageData.set(key, p2 as unknown as Schema.Json)

      // Now delayed Pass 1 step arrives (bound to pass1RunID!)
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.5, tokens: TOKENS(40, 10) }, undefined, {
        id: "evt_pass1_delayed", created: storedDoc().runs[0]!.startedAt + 10,
      })
      await setImmediate()
      await setImmediate()

      // Pass 2 keeps ONLY its own 5 tokens / 0.05 cost — zero leakage from Pass 1!
      const view = await readReloaded(h, m.id)
      assert.equal(view.beforeDoc.autonomy?.tokens, 5)
      assert.equal(view.beforeDoc.autonomy?.cost, 0.05)
      assert.deepEqual(view.afterPublic, view.beforePublic)
    } finally {
      await h.dispose()
    }
  })

  it("projects Pass 2 terminal summary and parent link coherently before and after reload", async () => {
    let clock = 50_000
    const now = () => (clock += 100)
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Coordinate", start: true })
      const child = await h.callRpc("create", {
        parentID: parent.id, title: "Child", objective: "Two passes", start: true, autoReport: true,
      })
      const sid = child.sessionID as string

      // Pass 1 completes
      await h.callTool("mission_report", { outcome: "completed", summary: "Pass 1 summary" }, sid)
      // Pass 2 starts manually -> clears reportedRunID
      await h.callRpc("control", { missionID: child.id, action: "start" })
      const storedChild = () => [...h.storageData.values()].find(d => (d as any)?.id === child.id) as MissionDocV3
      assert.equal(storedChild().reportedRunID, undefined)

      // Pass 2 finishes with its own final report
      await h.callTool("mission_report", { outcome: "completed", summary: "Pass 2 summary" }, sid)

      const parentReloaded = await readReloaded(h, parent.id)
      const childReloaded = await readReloaded(h, child.id)
      const projectedBefore = projectParentLinks([parentReloaded.beforeDoc, childReloaded.beforeDoc])
      const projectedAfter = projectParentLinks([parentReloaded.afterDoc, childReloaded.afterDoc])

      assert.equal(childReloaded.afterDoc.summary, "Pass 2 summary")
      assert.deepEqual(
        projectedBefore.map(publicMission),
        projectedAfter.map(publicMission),
      )
      const link = projectMissionLinks(parentReloaded.afterDoc, [parentReloaded.afterDoc, childReloaded.afterDoc])
        .nodes.find(n => n.kind === "mission" && n.childMissionID === child.id)
      assert.equal(link?.status, "completed")
      assert.equal(link?.summary, "Pass 2 summary")

      // repairTerminalDocs is a no-op when already coherent
      const store = harnessStore(h, childReloaded.afterDoc)
      const repair = await repairTerminalDocs(child.id, childReloaded.afterDoc.revision, true, {
        get: id => store.get(id),
        prepare: async (_cur, cand) => cand,
        commit: async () => { throw new Error("unexpected commit") },
        now,
      })
      assert.deepEqual(repair.changed, [])
    } finally {
      await h.dispose()
    }
  })
})

describe("D06 Scenario 3 — Reused sessionID: exclude prior-pass and pre-resume usage", () => {
  it("ignores unbound steps predating the pass start or the post-resume boundary on the same sessionID", async () => {
    let clock = 60_000
    const now = () => (clock += 100)
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const m = await h.callRpc("create", { title: "Reused", objective: "Boundary check", start: true, tokenBudget: 30 })
      const sid = m.sessionID as string
      const storedDoc = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as MissionDocV3
      const session = h.sessions.get(sid)!
      session.time = { busy: DateTime.makeUnsafe(now()) }

      // Advance to turn 1 so turns !== 0
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
      await flushUntil(() => storedDoc().autonomy?.turns === 1)

      // Charge 10 tokens in turn 1
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.1, tokens: TOKENS(8, 2) }, undefined, { id: "evt_t1" })
      await flushUntil(() => storedDoc().autonomy?.tokens === 10)

      // Pause the Mission
      await h.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
      const whilePausedAt = now()

      // Resume the Mission at a later timestamp -> autonomy.since advances past whilePausedAt
      clock += 500
      await h.callRpc("control", { missionID: m.id, action: "resume" })
      assert.ok((storedDoc().autonomy?.since ?? 0) > whilePausedAt)

      // Late unbound step from the while-paused window arrives on the reused sessionID -> MUST be ignored!
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.5, tokens: TOKENS(25, 0) }, undefined, {
        id: "evt_while_paused", created: whilePausedAt,
      })
      // Negative / NaN telemetry -> MUST be ignored!
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: -1, tokens: TOKENS(10, 0) })
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: Number.NaN, tokens: TOKENS(10, 0) })
      await setImmediate()
      await setImmediate()

      const view = await readReloaded(h, m.id)
      assert.equal(view.beforeDoc.status, "running")
      assert.equal(view.beforeDoc.autonomy?.tokens, 10)
      assert.equal(view.beforeDoc.autonomy?.cost, 0.1)
      assert.deepEqual(view.afterPublic, view.beforePublic)
    } finally {
      await h.dispose()
    }
  })

  it("rejects tokenBudget when adopting a pre-existing sessionID", async () => {
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true })
    try {
      h.sessions.set("ses_preexisting", { id: "ses_preexisting", title: "Existing", projectID: "prj_demo" })
      await assert.rejects(
        h.callRpc("create", {
          title: "Adopt", objective: "Cannot set budget", sessionID: "ses_preexisting", tokenBudget: 100,
        }),
        /positive token budget/,
      )
      const adopted = await h.callRpc("create", {
        title: "Adopt", objective: "Valid adoption", sessionID: "ses_preexisting",
      })
      assert.equal(adopted.autonomy, undefined)
      assert.equal(adopted.sessionID, "ses_preexisting")
    } finally {
      await h.dispose()
    }
  })
})

describe("D06 Scenario 4 — Late return after resume, stop, or reload", () => {
  it("grants a fresh allowance on budget resume while preserving usageKeys so replayed pre-pause steps never consume the new allowance", async () => {
    let clock = 70_000
    const now = () => (clock += 100)
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const m = await h.callRpc("create", { title: "BudgetResume", objective: "Allowance", start: true, tokenBudget: 10 })
      const sid = m.sessionID as string
      const storedDoc = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as MissionDocV3

      // Exhaust initial budget of 10 with durable event ID "evt_pre_pause"
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.1, tokens: TOKENS(8, 2) }, undefined, {
        id: "evt_pre_pause",
      })
      await flushUntil(() => storedDoc().status === "paused" && storedDoc().autonomy?.phase === "budget")

      // Resume -> budgetBase = 10, phase = "working", usageKeys preserved!
      await h.callRpc("control", { missionID: m.id, action: "resume" })
      assert.equal(storedDoc().status, "running")
      assert.equal(storedDoc().autonomy?.budgetBase, 10)
      assert.equal(storedDoc().autonomy?.tokens, 10)

      // Replay the pre-pause durable event -> deduplicated, does NOT consume the new allowance!
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.1, tokens: TOKENS(8, 2) }, undefined, {
        id: "evt_pre_pause",
      })
      await setImmediate()
      await setImmediate()
      assert.equal(storedDoc().status, "running")
      assert.equal(storedDoc().autonomy?.tokens, 10)
      assert.equal(storedDoc().autonomy?.cost, 0.1)

      // A genuine new step of 6 tokens stays within the new 10-token allowance (16 - 10 = 6 < 10)
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.06, tokens: TOKENS(4, 2) }, undefined, {
        id: "evt_post_resume_1",
      })
      await flushUntil(() => storedDoc().autonomy?.tokens === 16)
      assert.equal(storedDoc().status, "running")
      assert.equal(storedDoc().autonomy?.phase, "working")

      // Next step of 4 tokens hits 20 (20 - 10 = 10 >= 10) -> pauses for budget again!
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.04, tokens: TOKENS(4, 0) }, undefined, {
        id: "evt_post_resume_2",
      })
      await flushUntil(() => storedDoc().status === "paused" && storedDoc().autonomy?.phase === "budget")

      const view = await readReloaded(h, m.id)
      assert.equal(view.beforeDoc.autonomy?.tokens, 20)
      assert.equal(Math.round((view.beforeDoc.autonomy?.cost ?? 0) * 100) / 100, 0.2)
      assert.equal(view.beforeDoc.autonomy?.budgetBase, 10)
      assert.deepEqual(view.afterPublic, view.beforePublic)
      assert.equal(view.afterContext, view.beforeContext)
    } finally {
      await h.dispose()
    }
  })

  it("folds pending unconfirmed usage on Stop so tokens and cost are never dropped before reload", async () => {
    let clock = 80_000
    const now = () => (clock += 100)
    let refuseUsageWrites = false
    let targetID = ""
    const h = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now,
      failStorageSet: key => refuseUsageWrites && key.endsWith(`/${targetID}`),
    })
    try {
      const m = await h.callRpc("create", { title: "StopFold", objective: "Keep usage on stop", start: true, tokenBudget: 50 })
      targetID = m.id
      const sid = m.sessionID as string
      const storedDoc = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as MissionDocV3

      // Refuse usage writes so the 15-token charge stays in pendingUsage
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
      refuseUsageWrites = true
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.15, tokens: TOKENS(10, 5) }, undefined, {
        id: "evt_pending_before_stop",
      })
      await setImmediate()
      await setImmediate()
      await setImmediate()
      assert.equal(storedDoc().autonomy?.tokens, 0)

      // Storage recovers right as Stop runs -> beginStop folds pendingUsage before transitioning to stopped!
      refuseUsageWrites = false
      await h.callRpc("control", { missionID: m.id, action: "stop" })

      const view = await readReloaded(h, m.id)
      assert.equal(view.beforeDoc.status, "stopped")
      assert.equal(view.beforeDoc.autonomy?.phase, "finished")
      assert.equal(view.beforeDoc.autonomy?.tokens, 15)
      assert.equal(view.beforeDoc.autonomy?.cost, 0.15)
      assert.deepEqual(view.afterPublic, view.beforePublic)
    } finally {
      await h.dispose()
    }
  })

  it("accounts for a late reporting step exactly once after completion and stays identical after reload", async () => {
    let clock = 90_000
    const now = () => (clock += 100)
    const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
    try {
      const m = await h.callRpc("create", { title: "LateFinal", objective: "Close then account", start: true, tokenBudget: 10 })
      const sid = m.sessionID as string
      const storedDoc = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as MissionDocV3

      await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
      await h.callTool("mission_report", { outcome: "completed", summary: "Finished cleanly" }, sid)
      assert.equal(storedDoc().status, "completed")
      assert.equal(storedDoc().autonomy?.phase, "finished")

      // Late reporting step arrives after closure -> charged once, stays completed/finished
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.12, tokens: TOKENS(10, 2) }, undefined, {
        id: "evt_final_step",
      })
      await flushUntil(() => storedDoc().autonomy?.tokens === 12)

      // Duplicate replay of the same late reporting step -> ignored (idempotent)
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.12, tokens: TOKENS(10, 2) }, undefined, {
        id: "evt_final_step",
      })
      await setImmediate()
      await setImmediate()

      const view = await readReloaded(h, m.id)
      assert.equal(view.beforeDoc.status, "completed")
      assert.equal(view.beforeDoc.autonomy?.phase, "finished")
      assert.equal(view.beforeDoc.autonomy?.tokens, 12)
      assert.equal(view.beforeDoc.autonomy?.cost, 0.12)
      assert.deepEqual(view.afterPublic, view.beforePublic)
      assert.equal(view.afterContext, view.beforeContext)
    } finally {
      await h.dispose()
    }
  })

  it("clears pendingUsage and never stalls autonomous continuation after >64 keys evict FIFO entries", async () => {
    let clock = 100_000
    const now = () => (clock += 10)
    let refuseWrites = false
    let refusedSets = 0
    let targetID = ""
    const h = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now,
      failStorageSet: key => {
        if (!refuseWrites || !key.endsWith(`/${targetID}`)) return false
        refusedSets++
        return true
      },
    })
    try {
      const m = await h.callRpc("create", { title: "FifoWindow", objective: "Evict cleanly", start: true, tokenBudget: 5_000 })
      targetID = m.id
      const sid = m.sessionID as string
      const storedDoc = () => [...h.storageData.values()].find(d => (d as any)?.id === m.id) as MissionDocV3
      const session = h.sessions.get(sid)!
      session.time = { busy: DateTime.makeUnsafe(now()) }

      // Accumulate USAGE_KEY_LIMIT (64) unconfirmed step keys in pendingUsage while storage refuses writes.
      refuseWrites = true
      for (let i = 1; i <= USAGE_KEY_LIMIT; i++) {
        await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
        await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.01, tokens: TOKENS(10, 0) }, undefined, {
          id: `fifo_${i}`,
        })
      }
      // Wait deterministically until all 64 failed-write event tasks have failed (2 retry + 1 confirm each).
      await flushUntil(() => refusedSets >= USAGE_KEY_LIMIT * 3, 400)
      assert.equal(storedDoc().autonomy?.tokens, 0)

      // Storage recovers and a 65th step commits, evicting fifo_1 from the 64-key FIFO window.
      refuseWrites = false
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.01, tokens: TOKENS(10, 0) }, undefined, {
        id: `fifo_${USAGE_KEY_LIMIT + 1}`,
      })
      await flushUntil(() => storedDoc().autonomy?.tokens === (USAGE_KEY_LIMIT + 1) * 10, 400)
      assert.equal(storedDoc().autonomy?.usageKeys?.length, USAGE_KEY_LIMIT)
      assert.equal(storedDoc().autonomy?.usageKeys?.includes("evt:fifo_1"), false)
      assert.equal(storedDoc().autonomy?.usageKeys?.includes(`evt:fifo_${USAGE_KEY_LIMIT + 1}`), true)

      // Idle must NOT be blocked by deferDecision / unconfirmedUsage: Mission advances cleanly to turn 1!
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
      await flushUntil(() => storedDoc().autonomy?.turns === 1)
      assert.equal(storedDoc().status, "running")
      assert.equal(storedDoc().autonomy?.tokens, (USAGE_KEY_LIMIT + 1) * 10)
    } finally {
      await h.dispose()
    }
  })

  it("settles a single pending key when 64 newer steps were persisted by another Location", async () => {
    let clock = 110_000
    const now = () => (clock += 10)
    let refuseWrites = false
    let targetID = ""
    const h = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now,
      failStorageSet: key => refuseWrites && key.endsWith(`/${targetID}`),
    })
    try {
      const m = await h.callRpc("create", { title: "PeerFifo", objective: "Peer settled", start: true, tokenBudget: 5_000 })
      targetID = m.id
      const sid = m.sessionID as string
      const docKey = [...h.storageData.keys()].find(k => k.endsWith(`/${m.id}`))!
      const storedDoc = () => h.storageData.get(docKey) as MissionDocV3
      const session = h.sessions.get(sid)!
      session.time = { busy: DateTime.makeUnsafe(now()) }

      // Record 1 unconfirmed step (evt:peer_1) in pendingUsage on this Location.
      refuseWrites = true
      await Effect.runPromise(h.contextHooks[0]!({ sessionID: sid, system: [] }))
      await h.emitSessionEvent("session.step.ended", { sessionID: sid, cost: 0.1, tokens: TOKENS(10, 0) }, undefined, {
        id: "peer_1",
      })
      await setImmediate()
      await setImmediate()
      await setImmediate()
      assert.equal(storedDoc().autonomy?.tokens, 0)

      // Another Location persists 64 strictly newer steps (evt:peer_2..evt:peer_65), evicting evt:peer_1.
      refuseWrites = false
      const cur = storedDoc()
      assert.ok(cur.autonomy)
      const newerKeys = Array.from({ length: USAGE_KEY_LIMIT }, (_, i) => `evt:peer_${i + 2}`)
      h.storageData.set(docKey, {
        ...cur,
        revision: cur.revision + 1,
        autonomy: { ...cur.autonomy, tokens: 650, cost: 6.5, usageKeys: newerKeys },
      } as unknown as Schema.Json)

      // Idle runs recoverUsage -> usageSettled recognizes the full newer FIFO window, clears pendingUsage, and advances!
      await Effect.runPromise(h.idleHooks[0]!({ sessionID: sid, background: [] }))
      await flushUntil(() => storedDoc().autonomy?.turns === 1)
      assert.equal(storedDoc().status, "running")
      assert.equal(storedDoc().autonomy?.tokens, 650)
      assert.equal(storedDoc().autonomy?.cost, 6.5)
    } finally {
      await h.dispose()
    }
  })
})
