import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { Effect, type Schema } from "effect"
import { migrateLegacyMissionsV2ToV3 } from "./migrate"
import {
  MISSION_V3_VERSION,
  missionDocKey,
  missionEpochKey,
  projectTokenFor,
  type MissionDocV3,
} from "./schema"
import { MissionStoreV3 } from "./store"
import { createMockPluginHarness, harnessStore, waitUntil, type MockHarness } from "./test-harness"
import { createMemoryStorage } from "./test-migrate"

const PROJECT_ID = "prj_demo"
const PROJECT_CANONICAL = "/repo/demo"
const PROJECT_TOKEN = projectTokenFor(PROJECT_ID, PROJECT_CANONICAL)
const EPOCH_KEY = missionEpochKey(PROJECT_TOKEN)

function makeTools() {
  return {
    mission_manage: { description: "manage" },
    mission_read: { description: "read" },
    mission_task: { description: "task" },
    mission_report: { description: "report" },
    read: { description: "unrelated read" },
    shell: { description: "unrelated shell" },
  }
}

function seedMissions(storageData: Map<string, Schema.Json>, count: number): void {
  for (let i = 0; i < count; i += 1) {
    const id = `msn_seed_${String(i).padStart(3, "0")}`
    const doc: MissionDocV3 = {
      version: MISSION_V3_VERSION,
      id,
      projectID: PROJECT_ID,
      projectCanonical: PROJECT_CANONICAL,
      parentID: null,
      rootID: id,
      title: `Seed Mission ${i}`,
      objective: `Objective ${i}`,
      template: "custom",
      status: "idle",
      sessionID: `ses_seed_${i}`,
      autoReport: false,
      nodes: [],
      schedules: [],
      runs: [],
      reports: [],
      revision: 1,
      createdAt: 1_760_000_000_000 + i,
      updatedAt: 1_760_000_000_000 + i,
    }
    storageData.set(missionDocKey(PROJECT_TOKEN, id), doc as unknown as Schema.Json)
  }
}

function instrumentStorage(h: MockHarness) {
  const counts = { scans: 0, epochGets: 0, epochSets: 0, gets: 0 }
  const { get, set, scan } = h.ctx.storage
  Object.assign(h.ctx.storage, {
    get: (...args: Parameters<typeof get>) => {
      counts.gets += 1
      if (args[0] === EPOCH_KEY) counts.epochGets += 1
      return get(...args)
    },
    set: (...args: Parameters<typeof set>) => {
      if (args[0] === EPOCH_KEY) counts.epochSets += 1
      return set(...args)
    },
    scan: (...args: Parameters<typeof scan>) => {
      counts.scans += 1
      return scan(...args)
    },
  })
  const reset = () => {
    counts.scans = 0
    counts.epochGets = 0
    counts.epochSets = 0
    counts.gets = 0
  }
  return { counts, reset }
}

async function runContextHook(h: MockHarness, sessionID: string) {
  const tools = makeTools()
  const system: Array<{ type: "text"; text: string }> = []
  await Effect.runPromise(h.contextHooks[0]!({ sessionID, system, tools }))
  return { tools: Object.keys(tools).sort(), system }
}

async function flushSessionEvents(
  h: MockHarness,
  io: ReturnType<typeof instrumentStorage>,
): Promise<void> {
  const before = io.counts.epochGets
  await h.emitSessionEvent("session.execution.failed", {
    sessionID: "ses_event_fifo_barrier",
    error: { status: 500, message: "barrier" },
  })
  await waitUntil(() => io.counts.epochGets >= before + 1)
}

describe("Ordinary session KV read optimization", () => {
  for (const missionCount of [0, 20, 50]) {
    it(`uses 0 storage.scan after warm-up across ordinary turns with ${missionCount} Missions and 1 lookup on interrupted (user)`, async () => {
      const h = await createMockPluginHarness({ skipStartupReconcile: true })
      try {
        seedMissions(h.storageData, missionCount)
        h.sessions.set("ses_ordinary", { id: "ses_ordinary", title: "Chat", projectID: PROJECT_ID })
        const io = instrumentStorage(h)

        // Warm-up turn populates the _epoch-validated snapshot (at most 1 scan).
        const warm = await runContextHook(h, "ses_ordinary")
        assert.deepEqual(warm.tools, ["mission_manage", "mission_read", "read", "shell"])
        assert.equal(warm.system.length, 0)
        assert.equal(io.counts.scans, 1)

        // Repeated ordinary turns: context, experimental.idle, interrupted (user/inactivity), failed, goal.changed.
        io.reset()
        for (let turn = 0; turn < 3; turn += 1) {
          const ctxRes = await runContextHook(h, "ses_ordinary")
          assert.deepEqual(ctxRes.tools, ["mission_manage", "mission_read", "read", "shell"])
          assert.equal(ctxRes.system.length, 0)

          await Effect.runPromise(h.idleHooks[0]!({ sessionID: "ses_ordinary", background: [] }))

          const beforeUserAndInactivity = io.counts.epochGets
          await h.emitUserInterrupt("ses_ordinary")
          await waitUntil(() => io.counts.epochGets >= beforeUserAndInactivity + 1)
          await h.emitSessionEvent("session.execution.interrupted", { sessionID: "ses_ordinary", reason: "inactivity" })
          await waitUntil(() => io.counts.epochGets >= beforeUserAndInactivity + 2)
          // 1 mutualized lookup for interrupted (user) + 1 lookup for interrupted (inactivity) on the same accounting FIFO.
          assert.equal(io.counts.epochGets - beforeUserAndInactivity, 2)

          const beforeFailed = io.counts.epochGets
          await h.emitSessionEvent("session.execution.failed", {
            sessionID: "ses_ordinary",
            error: { status: 500, message: "boom" },
          })
          await waitUntil(() => io.counts.epochGets >= beforeFailed + 1)

          await h.emitGoalChanged("ses_ordinary", null)
        }

        assert.equal(io.counts.scans, 0)
      } finally {
        await h.dispose()
      }
    })
  }

  it("caches depth-2 ordinary subagent ancestry after turn 1 and purges on session.deleted", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      await h.callRpc("create", { title: "Existing", objective: "Keep snapshot non-empty" })
      h.sessions.set("ses_root", { id: "ses_root", title: "Root", projectID: PROJECT_ID })
      h.sessions.set("ses_mid", { id: "ses_mid", title: "Mid", parentID: "ses_root", projectID: PROJECT_ID })
      h.sessions.set("ses_leaf", { id: "ses_leaf", title: "Leaf", parentID: "ses_mid", projectID: PROJECT_ID })

      const sessionGets: string[] = []
      const origSessionGet = h.ctx.session.get
      Object.assign(h.ctx.session, {
        get: (input: Parameters<typeof origSessionGet>[0]) => {
          sessionGets.push(input.sessionID)
          return origSessionGet(input)
        },
      })
      const io = instrumentStorage(h)

      // Turn 1 walks ses_leaf -> ses_mid -> ses_root and caches all three hops.
      const first = await runContextHook(h, "ses_leaf")
      assert.deepEqual(first.tools, ["mission_manage", "mission_read", "read", "shell"])
      assert.deepEqual(sessionGets, ["ses_leaf", "ses_mid", "ses_root"])
      assert.equal(io.counts.scans, 1)

      // Turns 2 and 3 reuse both _epoch snapshot and ancestry cache: 0 session.get, 0 storage.scan.
      sessionGets.length = 0
      io.reset()
      for (let i = 0; i < 2; i += 1) {
        const res = await runContextHook(h, "ses_leaf")
        assert.deepEqual(res.tools, ["mission_manage", "mission_read", "read", "shell"])
        assert.equal(res.system.length, 0)
      }
      assert.deepEqual(sessionGets, [])
      assert.equal(io.counts.scans, 0)

      // session.deleted purges ses_leaf so the next turn re-reads ses_leaf via session.get.
      await h.emitSessionDeleted("ses_leaf")
      await flushSessionEvents(h, io)
      const afterDelete = await runContextHook(h, "ses_leaf")
      assert.deepEqual(afterDelete.tools, ["mission_manage", "mission_read", "read", "shell"])
      assert.deepEqual(sessionGets, ["ses_leaf"])
      assert.equal(io.counts.scans, 0)
    } finally {
      await h.dispose()
    }
  })

  it("immediately detects concurrent second-Location writes, direct _epoch changes, ancestor adoption, and task assignment", async () => {
    const first = await createMockPluginHarness({ skipStartupReconcile: true })
    const second = await createMockPluginHarness({
      skipStartupReconcile: true,
      storageData: first.storageData,
      sessions: first.sessions,
    })
    try {
      const base = await first.callRpc("create", { title: "Base", objective: "Seed" })
      first.sessions.set("ses_adopt_me", { id: "ses_adopt_me", title: "Adopt", projectID: PROJECT_ID })
      first.sessions.set("ses_parent_ord", { id: "ses_parent_ord", title: "Parent Ord", projectID: PROJECT_ID })
      first.sessions.set("ses_mid_ord", { id: "ses_mid_ord", title: "Mid Ord", parentID: "ses_parent_ord", projectID: PROJECT_ID })
      first.sessions.set("ses_leaf_ord", { id: "ses_leaf_ord", title: "Leaf Ord", parentID: "ses_mid_ord", projectID: PROJECT_ID })

      // Warm snapshot + ancestry cache on Location 1.
      assert.deepEqual((await runContextHook(first, "ses_adopt_me")).tools, ["mission_manage", "mission_read", "read", "shell"])
      assert.deepEqual((await runContextHook(first, "ses_leaf_ord")).tools, ["mission_manage", "mission_read", "read", "shell"])

      // 1. Concurrent adoption of an ordinary session from Location 2 is seen immediately on Location 1.
      const adopted = await second.callRpc("create", {
        title: "Adopted",
        objective: "Take over ordinary session",
        sessionID: "ses_adopt_me",
      })
      const adoptedCtx = await runContextHook(first, "ses_adopt_me")
      assert.deepEqual(adoptedCtx.tools, ["mission_manage", "mission_read", "mission_report", "mission_task", "read", "shell"])
      assert.equal(adoptedCtx.system.length, 1)
      assert.ok(adoptedCtx.system[0]!.text.includes(adopted.id))

      // 2. Assigning a task to cached ordinary ancestor ses_mid_ord is seen immediately for ses_leaf_ord.
      await second.callTool(
        "mission_task",
        { action: "create", key: "sub_task", title: "Work", status: "running", sessionID: "ses_mid_ord" },
        base.sessionID!,
      )
      const taskDescCtx = await runContextHook(first, "ses_leaf_ord")
      assert.deepEqual(taskDescCtx.tools, ["mission_read", "read", "shell"])
      assert.equal(taskDescCtx.system.length, 1)
      assert.ok(taskDescCtx.system[0]!.text.includes(base.id))

      // Cancel task and re-warm with a new ordinary chain to test root ancestor adoption.
      first.sessions.set("ses_anc_root", { id: "ses_anc_root", title: "Anc Root", projectID: PROJECT_ID })
      first.sessions.set("ses_anc_child", { id: "ses_anc_child", title: "Anc Child", parentID: "ses_anc_root", projectID: PROJECT_ID })
      assert.deepEqual((await runContextHook(first, "ses_anc_child")).tools, ["mission_manage", "mission_read", "read", "shell"])

      const adoptedAnc = await second.callRpc("create", {
        title: "Adopted Ancestor",
        objective: "Promote root",
        sessionID: "ses_anc_root",
      })
      const ancDescCtx = await runContextHook(first, "ses_anc_child")
      assert.deepEqual(ancDescCtx.tools, ["mission_read", "read", "shell"])
      assert.equal(ancDescCtx.system.length, 1)
      assert.ok(ancDescCtx.system[0]!.text.includes(adoptedAnc.id))

      // 3. Direct KV write changing _epoch (simulating another process) forces a fresh scan on next read.
      const io = instrumentStorage(first)
      assert.deepEqual((await runContextHook(first, "ses_anc_child")).tools, ["mission_read", "read", "shell"])
      assert.equal(io.counts.scans, 0)
      await Effect.runPromise(first.ctx.storage.set(EPOCH_KEY, "external-process-epoch-nonce"))
      await runContextHook(first, "ses_anc_child")
      assert.equal(io.counts.scans, 1)
    } finally {
      await second.dispose()
      await first.dispose()
    }
  })

  it("fails closed on storage.get(_epoch) error and tolerates storage.set(_epoch) failures without poisoning cache", async () => {
    let failEpochGet = false
    let failEpochSet = false
    const h = await createMockPluginHarness({
      skipStartupReconcile: true,
      failStorageGet: key => failEpochGet && key === EPOCH_KEY,
      failStorageSet: key => failEpochSet && key === EPOCH_KEY,
    })
    try {
      // Initial read when _epoch is absent and storage.set(_epoch) fails must succeed without poisoning cache.
      failEpochSet = true
      const initial = await runContextHook(h, "ses_ordinary")
      assert.deepEqual(initial.tools, ["mission_manage", "mission_read", "read", "shell"])
      assert.equal(h.storageData.get(EPOCH_KEY), undefined)

      // Business mutation (create) must succeed even when best-effort _epoch write fails.
      const created: MissionDocV3 = await h.callRpc("create", {
        title: "Resilient",
        objective: "Succeed despite _epoch write failure",
      })
      assert.ok(created.id)

      // Next read must observe the created Mission (no poisoned stale empty snapshot).
      const coordCtx = await runContextHook(h, created.sessionID!)
      assert.deepEqual(coordCtx.tools, ["mission_manage", "mission_read", "mission_report", "mission_task", "read", "shell"])
      assert.equal(coordCtx.system.length, 1)
      failEpochSet = false

      // Warm snapshot cleanly, then fail storage.get(_epoch): context hook must fail closed (hide all 4 mission_* tools).
      await runContextHook(h, created.sessionID!)
      failEpochGet = true
      const closed = await runContextHook(h, created.sessionID!)
      assert.deepEqual(closed.tools, ["read", "shell"])
      assert.equal(closed.system.length, 0)
      failEpochGet = false

      // Recovery once storage.get(_epoch) succeeds again.
      const recovered = await runContextHook(h, created.sessionID!)
      assert.deepEqual(recovered.tools, ["mission_manage", "mission_read", "mission_report", "mission_task", "read", "shell"])
    } finally {
      await h.dispose()
    }
  })

  it("never caches ancestry for projectID === 'global' sessions and detects directory moves immediately", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", { title: "Root", objective: "Check global" })
      h.sessions.set("ses_global_child", {
        id: "ses_global_child",
        title: "Global Child",
        parentID: root.sessionID!,
        projectID: "global",
        location: { directory: PROJECT_CANONICAL },
      })

      let sessionGetCalls = 0
      const origGet = h.ctx.session.get
      Object.assign(h.ctx.session, {
        get: (input: Parameters<typeof origGet>[0]) => {
          if (input.sessionID === "ses_global_child") sessionGetCalls += 1
          return origGet(input)
        },
      })

      // Turn 1: inside project directory -> descendant role.
      const turn1 = await runContextHook(h, "ses_global_child")
      assert.deepEqual(turn1.tools, ["mission_read", "read", "shell"])
      assert.equal(sessionGetCalls, 1)

      // Turn 2: must re-query session.get (never cached for global).
      const turn2 = await runContextHook(h, "ses_global_child")
      assert.deepEqual(turn2.tools, ["mission_read", "read", "shell"])
      assert.equal(sessionGetCalls, 2)

      // Move session directory outside project -> immediately treated as ordinary (not descendant).
      h.sessions.get("ses_global_child")!.location = { directory: "/repo/other" }
      const turn3 = await runContextHook(h, "ses_global_child")
      assert.deepEqual(turn3.tools, ["mission_manage", "mission_read", "read", "shell"])
      assert.equal(turn3.system.length, 0)
      assert.equal(sessionGetCalls, 3)
    } finally {
      await h.dispose()
    }
  })

  it("purges cached intermediate ancestors on session.moved when a session leaves the project", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", { title: "Root", objective: "Check move purge" })
      h.sessions.set("ses_mid", { id: "ses_mid", title: "Mid", parentID: root.sessionID!, projectID: PROJECT_ID })
      h.sessions.set("ses_leaf", { id: "ses_leaf", title: "Leaf", parentID: "ses_mid", projectID: PROJECT_ID })

      const io = instrumentStorage(h)
      const sessionGets: string[] = []
      const origGet = h.ctx.session.get
      Object.assign(h.ctx.session, {
        get: (input: Parameters<typeof origGet>[0]) => {
          sessionGets.push(input.sessionID)
          return origGet(input)
        },
      })

      // Turn 1 caches ses_leaf -> ses_mid and ses_mid -> root.sessionID; turn 2 hits cache.
      const turn1 = await runContextHook(h, "ses_leaf")
      assert.deepEqual(turn1.tools, ["mission_read", "read", "shell"])
      assert.deepEqual(sessionGets, ["ses_leaf", "ses_mid"])
      sessionGets.length = 0

      const turn2 = await runContextHook(h, "ses_leaf")
      assert.deepEqual(turn2.tools, ["mission_read", "read", "shell"])
      assert.deepEqual(sessionGets, [])

      // Move ses_mid out of the project and emit session.moved (including peer directory).
      h.sessions.set("ses_mid", {
        id: "ses_mid",
        title: "Mid",
        parentID: root.sessionID!,
        projectID: "prj_other",
        location: { directory: "/repo/other" },
      })
      await h.emitSessionEvent(
        "session.moved",
        { sessionID: "ses_mid", projectID: "prj_other", location: { directory: "/repo/other" } },
        "/repo/other",
      )
      await flushSessionEvents(h, io)

      const turn3 = await runContextHook(h, "ses_leaf")
      assert.deepEqual(turn3.tools, ["mission_manage", "mission_read", "read", "shell"])
      assert.equal(turn3.system.length, 0)
      assert.deepEqual(sessionGets, ["ses_mid"])
    } finally {
      await h.dispose()
    }
  })

  it("evicts the oldest ancestry cache entry once the 512-entry LRU limit is exceeded", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      await h.callRpc("create", { title: "Seed", objective: "Keep snapshot non-empty" })
      for (let i = 0; i <= 512; i += 1) {
        const sid = `ses_lru_${i}`
        h.sessions.set(sid, { id: sid, title: sid, projectID: PROJECT_ID })
      }

      const sessionGets: string[] = []
      const origGet = h.ctx.session.get
      Object.assign(h.ctx.session, {
        get: (input: Parameters<typeof origGet>[0]) => {
          sessionGets.push(input.sessionID)
          return origGet(input)
        },
      })

      for (let i = 0; i <= 512; i += 1) {
        await runContextHook(h, `ses_lru_${i}`)
      }
      sessionGets.length = 0

      // Entry 512 is still cached (0 session.get); entry 0 was evicted (1 session.get).
      await runContextHook(h, "ses_lru_512")
      assert.deepEqual(sessionGets, [])
      await runContextHook(h, "ses_lru_0")
      assert.deepEqual(sessionGets, ["ses_lru_0"])
    } finally {
      await h.dispose()
    }
  })

  it("invalidates _epoch on uncertain single-doc lost ack, _epoch set-failure fallback, and partial migration failure", async () => {
    // 1. Single-doc write whose acknowledgement is lost still bumps _epoch so readers observe the landed document.
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const created: MissionDocV3 = await h.callRpc("create", { title: "Initial", objective: "Check ack loss" })
      await runContextHook(h, created.sessionID!)
      const epochBefore = h.storageData.get(EPOCH_KEY)
      assert.equal(typeof epochBefore, "string")

      const docKey = missionDocKey(PROJECT_TOKEN, created.id)
      const origSet = h.ctx.storage.set
      let lostOnce = false
      Object.assign(h.ctx.storage, {
        set: (...args: Parameters<typeof origSet>) => {
          if (!lostOnce && args[0] === docKey) {
            lostOnce = true
            return origSet(...args).pipe(Effect.andThen(Effect.fail(new Error("lost acknowledgement"))))
          }
          return origSet(...args)
        },
      })
      const store = harnessStore(h, created)
      await assert.rejects(
        store.update(created.id, created.revision, cur => ({ ...cur, title: "Landed Title" })),
        /lost acknowledgement/,
      )
      Object.assign(h.ctx.storage, { set: origSet })
      assert.notEqual(h.storageData.get(EPOCH_KEY), epochBefore)
      const fresh = await store.readSnapshot()
      assert.equal(fresh.byId.get(created.id)?.title, "Landed Title")

      // 2. If storage.set(_epoch) fails during bumpReadEpoch, fallback removes _epoch rather than leaving a stale nonce.
      const epochBeforeFallback = h.storageData.get(EPOCH_KEY)
      assert.equal(typeof epochBeforeFallback, "string")
      Object.assign(h.ctx.storage, {
        set: (...args: Parameters<typeof origSet>) =>
          args[0] === EPOCH_KEY ? Effect.fail(new Error("epoch write failed")) : origSet(...args),
      })
      const updated = await store.update(created.id, undefined, cur => ({ ...cur, title: "After Fallback" }))
      Object.assign(h.ctx.storage, { set: origSet })
      assert.equal(updated.title, "After Fallback")
      assert.equal(h.storageData.get(EPOCH_KEY), undefined)
    } finally {
      await h.dispose()
    }

    // 3. Partial failure during migrateLegacyMissionsV2ToV3 still bumps _epoch in finally so landed docs are visible.
    const migProjectID = "prj_mig_partial"
    const migCanonical = "/repo/mig-partial"
    const migToken = projectTokenFor(migProjectID, migCanonical)
    const migEpochKey = missionEpochKey(migToken)
    const mem = createMemoryStorage()
    const docsPrefix = `codenomad-missions/documents-v1/project/${migToken}/missions`
    for (const [id, title] of [["msn_mig_1", "First"], ["msn_mig_2", "Second"]] as const) {
      await mem.set(`${docsPrefix}/${id}`, {
        version: 1,
        id,
        projectID: migProjectID,
        projectCanonical: migCanonical,
        revision: 1,
        createdAt: 1_760_000_000_000,
        state: "idle",
        configuration: { title, objective: title, template: "custom", launch: { when: [] } },
        history: [],
      })
    }
    const reader = new MissionStoreV3(mem, migProjectID, migCanonical)
    const emptySnapshot = await reader.readSnapshot()
    assert.equal(emptySnapshot.docs.length, 0)
    const initialEpoch = await mem.get(migEpochKey)
    assert.equal(typeof initialEpoch, "string")

    const origMemSet = mem.set
    mem.set = async (key, value) => {
      if (key === missionDocKey(migToken, "msn_mig_2")) throw new Error("partial migration disk full")
      return origMemSet(key, value)
    }
    await assert.rejects(
      migrateLegacyMissionsV2ToV3(mem, migProjectID, migCanonical, () => 1_760_000_001_000),
      /partial migration disk full/,
    )
    mem.set = origMemSet

    assert.notEqual(await mem.get(migEpochKey), initialEpoch)
    const afterPartial = await reader.readSnapshot()
    assert.deepEqual(afterPartial.docs.map(doc => doc.id), ["msn_mig_1"])
  })

  it("bumps _epoch when a multi-document batch rolls back after an earlier write landed", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const parentA: MissionDocV3 = await h.callRpc("create", { title: "Parent A", objective: "Old parent" })
      const parentB: MissionDocV3 = await h.callRpc("create", { title: "Parent B", objective: "New parent" })
      const child: MissionDocV3 = await h.callRpc("create", { title: "Child", objective: "Reparent", parentID: parentA.id })

      await runContextHook(h, parentA.sessionID!)
      const epochBefore = h.storageData.get(EPOCH_KEY)
      assert.equal(typeof epochBefore, "string")

      const origSet = h.ctx.storage.set
      let docWrites = 0
      Object.assign(h.ctx.storage, {
        set: (...args: Parameters<typeof origSet>) => {
          if (!args[0].endsWith("/_epoch") && ++docWrites === 2) {
            return Effect.fail(new Error("second doc failed"))
          }
          return origSet(...args)
        },
      })

      await assert.rejects(
        h.callRpc("update", { missionID: child.id, parentID: parentB.id }),
        /second doc failed/,
      )
      Object.assign(h.ctx.storage, { set: origSet })

      const savedChild = (await h.callRpc("get", { missionID: child.id })).mission as MissionDocV3
      assert.equal(savedChild.parentID, parentA.id)
      assert.notEqual(h.storageData.get(EPOCH_KEY), epochBefore)
    } finally {
      await h.dispose()
    }
  })

  it("does not cache stale ancestry when session.moved arrives while session.get is in flight", async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root: MissionDocV3 = await h.callRpc("create", { title: "Root", objective: "Check TOCTOU" })
      h.sessions.set("ses_mid", { id: "ses_mid", title: "Mid", parentID: root.sessionID!, projectID: PROJECT_ID })
      h.sessions.set("ses_leaf", { id: "ses_leaf", title: "Leaf", parentID: "ses_mid", projectID: PROJECT_ID })

      const io = instrumentStorage(h)
      await runContextHook(h, root.sessionID!)

      let midGets = 0
      let markEntered!: () => void
      let releaseMid!: () => void
      const entered = new Promise<void>(resolve => { markEntered = resolve })
      const gate = new Promise<void>(resolve => { releaseMid = resolve })
      const origGet = h.ctx.session.get
      Object.assign(h.ctx.session, {
        get: (input: Parameters<typeof origGet>[0]) => {
          if (input.sessionID !== "ses_mid") return origGet(input)
          midGets += 1
          if (midGets === 1) {
            const staleSnapshot = { time: {}, ...h.sessions.get("ses_mid")! }
            return Effect.promise(async () => {
              markEntered()
              await gate
              return staleSnapshot
            })
          }
          return origGet(input)
        },
      })

      // Start resolving ses_leaf; pause while session.get("ses_mid") is in flight with stale projectID.
      const inFlight = runContextHook(h, "ses_leaf")
      await entered

      // Move ses_mid out of the project and flush session.moved before the in-flight get completes.
      h.sessions.set("ses_mid", {
        id: "ses_mid",
        title: "Mid",
        parentID: root.sessionID!,
        projectID: "prj_other",
        location: { directory: "/repo/other" },
      })
      await h.emitSessionEvent(
        "session.moved",
        { sessionID: "ses_mid", projectID: "prj_other", location: { directory: "/repo/other" } },
        "/repo/other",
      )
      await flushSessionEvents(h, io)

      // Release the stale in-flight response; parentCacheEpoch mismatch must prevent caching ses_mid.
      releaseMid()
      await inFlight

      const afterMove = await runContextHook(h, "ses_leaf")
      assert.deepEqual(afterMove.tools, ["mission_manage", "mission_read", "read", "shell"])
      assert.equal(afterMove.system.length, 0)
      assert.equal(midGets, 2)
    } finally {
      await h.dispose()
    }
  })
})
