import assert from "node:assert/strict"
import { describe, it } from "node:test"
import type { Schema } from "effect"
import {
  MISSION_MAX_NODES,
  MISSION_V3_VERSION,
  type MissionDocV3,
  type MissionNodeV3,
} from "./schema"
import {
  MissionStoreError,
  MissionStoreV3,
  computeRollup,
  hasBlockedByCycle,
  hasParentCycle,
  recomputeNodeReadiness,
  type MissionStorageAdapter,
} from "./store"

function createMemoryStorage(): MissionStorageAdapter & { data: Map<string, Schema.Json> } {
  const data = new Map<string, Schema.Json>()
  return {
    data,
    async get(key) {
      return data.get(key)
    },
    async set(key, value) {
      data.set(key, JSON.parse(JSON.stringify(value)) as Schema.Json)
    },
    async remove(key) {
      data.delete(key)
    },
    async scan({ prefix, after, limit = 100 }) {
      const keys = [...data.keys()].filter(k => k.startsWith(prefix) && (!after || k > after)).sort()
      const slice = keys.slice(0, limit)
      const entries = slice.map(key => ({ key, value: data.get(key)! }))
      const next = keys.length > limit ? slice.at(-1) : undefined
      return { entries, ...(next ? { next } : {}) }
    },
  }
}

function makeDoc(overrides: Partial<MissionDocV3> & { id: string }): MissionDocV3 {
  const now = 1_700_000_000_000
  return {
    version: MISSION_V3_VERSION,
    projectID: "prj_test",
    projectCanonical: "/repo/test",
    parentID: null,
    rootID: overrides.id,
    title: `Mission ${overrides.id}`,
    objective: `Objective for ${overrides.id}`,
    template: "custom",
    status: "running",
    autoReport: false,
    nodes: [],
    schedules: [],
    runs: [],
    reports: [],
    revision: 1,
    createdAt: now,
    updatedAt: now,
    ...overrides,
  }
}

function makeTask(key: string, overrides: Partial<Extract<MissionNodeV3, { kind: "task" }>> = {}): MissionNodeV3 {
  const now = 1_700_000_000_000
  return {
    id: `nod_${key}`,
    key,
    kind: "task",
    title: `Task ${key}`,
    brief: `Do ${key}`,
    role: "worker",
    status: "pending",
    blockedBy: [],
    createdAt: now,
    updatedAt: now,
    ...overrides,
  }
}

describe("MissionStoreV3", () => {
  it("supports CRUD and rejects duplicate IDs and missing updates", async () => {
    let clock = 1_700_000_000_000
    const storage = createMemoryStorage()
    const store = new MissionStoreV3(storage, "prj_test", "/repo/test", () => ++clock)

    const created = await store.create(makeDoc({ id: "msn_root", title: "Root Mission" }))
    assert.equal(created.revision, 1)
    assert.equal((await store.get("msn_root"))?.title, "Root Mission")

    await assert.rejects(
      () => store.create(makeDoc({ id: "msn_root" })),
      err => err instanceof MissionStoreError && err.code === "already-exists",
    )

    const updated = await store.update("msn_root", 1, cur => ({ ...cur, title: "Renamed Root" }))
    assert.equal(updated.revision, 2)
    assert.equal(updated.title, "Renamed Root")

    assert.deepEqual((await store.list()).map(d => d.id), ["msn_root"])
    assert.equal(await store.remove("msn_root"), true)
    assert.equal(await store.remove("msn_root"), false)
    assert.equal(await store.get("msn_root"), undefined)
  })

  it("enforces optimistic revision CAS conflict detection", async () => {
    const store = new MissionStoreV3(createMemoryStorage(), "prj_test", "/repo/test")
    await store.create(makeDoc({ id: "msn_cas" }))
    await store.update("msn_cas", 1, cur => ({ ...cur, title: "v2" }))

    await assert.rejects(
      () => store.update("msn_cas", 1, cur => ({ ...cur, title: "stale" })),
      err => err instanceof MissionStoreError && err.code === "conflict",
    )
  })

  it("maintains recursive parent/child trees, rootID propagation, and descendants", async () => {
    const store = new MissionStoreV3(createMemoryStorage(), "prj_test", "/repo/test")
    const root = await store.create(makeDoc({ id: "msn_root", status: "running" }))
    const childA = await store.create(makeDoc({ id: "msn_a", parentID: root.id, autoReport: true, status: "running" }))
    const childB = await store.create(makeDoc({ id: "msn_b", parentID: root.id, autoReport: true, status: "idle" }))
    const grand = await store.create(makeDoc({ id: "msn_a1", parentID: childA.id, autoReport: true, status: "paused" }))

    assert.equal(childA.rootID, "msn_root")
    assert.equal(grand.rootID, "msn_root")

    const descendants = await store.descendantsOf("msn_root")
    assert.deepEqual(descendants.map(d => d.id), ["msn_a", "msn_b", "msn_a1"])

    const tree = await store.treeOf("msn_root")
    assert.equal(tree?.root.id, "msn_root")
    assert.deepEqual(tree?.docs.map(d => d.id), ["msn_root", "msn_a", "msn_b", "msn_a1"])
  })

  it("rejects parent cycles and blockedBy cycles", async () => {
    const store = new MissionStoreV3(createMemoryStorage(), "prj_test", "/repo/test")
    await store.create(makeDoc({ id: "msn_1" }))
    await store.create(makeDoc({ id: "msn_2", parentID: "msn_1" }))
    await store.create(makeDoc({ id: "msn_3", parentID: "msn_2" }))

    const docs = await store.list()
    assert.equal(hasParentCycle(docs, "msn_1", "msn_3"), true)
    assert.equal(hasParentCycle(docs, "msn_1", "msn_1"), true)
    assert.equal(hasParentCycle(docs, "msn_3", "msn_1"), false)

    await assert.rejects(
      () => store.update("msn_1", 1, cur => ({ ...cur, parentID: "msn_3" })),
      err => err instanceof MissionStoreError && err.code === "cycle",
    )

    assert.equal(
      hasBlockedByCycle([
        makeTask("a", { blockedBy: ["b"] }),
        makeTask("b", { blockedBy: ["c"] }),
        makeTask("c", { blockedBy: ["a"] }),
      ]),
      true,
    )

    assert.equal(
      hasBlockedByCycle([
        makeTask("a"),
        makeTask("b", { blockedBy: ["a"] }),
        makeTask("c", { blockedBy: ["a", "b"] }),
      ]),
      false,
    )

    await assert.rejects(
      () =>
        store.update("msn_1", 1, cur => ({
          ...cur,
          nodes: [makeTask("x", { blockedBy: ["y"] }), makeTask("y", { blockedBy: ["x"] })],
        })),
      err => err instanceof MissionStoreError && err.code === "cycle",
    )
  })

  it("recomputes node readiness without erasing explicit blocked status and computes accurate tree rollups", async () => {
    const readyCheck = recomputeNodeReadiness([
      makeTask("t1", { status: "completed" }),
      makeTask("t2", { status: "pending", blockedBy: ["t1"] }),
      makeTask("t3", { status: "pending", blockedBy: ["t2"] }),
      makeTask("t4", { status: "blocked", blockedBy: [] }),
      makeTask("t5", { status: "blocked", blockedBy: ["t1"] }),
    ])
    assert.deepEqual(
      readyCheck.map(n => [n.key, n.status]),
      [
        ["t1", "completed"],
        ["t2", "ready"],
        ["t3", "pending"],
        ["t4", "blocked"],
        ["t5", "blocked"],
      ],
    )

    const docs: MissionDocV3[] = [
      makeDoc({
        id: "msn_root",
        status: "running",
        nodes: [
          makeTask("r1", { status: "running" }),
          makeTask("r2", { status: "completed" }),
          {
            id: "nod_sub",
            key: "sub_c1",
            kind: "mission",
            title: "Child 1",
            brief: "Sub",
            status: "running",
            blockedBy: [],
            childMissionID: "msn_c1",
            createdAt: 1,
            updatedAt: 1,
          },
        ],
      }),
      makeDoc({
        id: "msn_c1",
        parentID: "msn_root",
        rootID: "msn_root",
        status: "idle",
        schedules: [{
          id: "sch_1",
          name: "Daily",
          kind: "mission",
          enabled: true,
          trigger: { type: "cron", cron: "0 9 * * *", tz: "UTC" },
        }],
        nodes: [
          makeTask("c1_a", { status: "blocked", blockedBy: ["c1_b"] }),
          makeTask("c1_b", { status: "failed" }),
        ],
      }),
      makeDoc({
        id: "msn_c2",
        parentID: "msn_root",
        rootID: "msn_root",
        status: "completed",
      }),
    ]

    assert.deepEqual(computeRollup("msn_root", docs), {
      missionID: "msn_root",
      totalMissions: 3,
      activeMissions: 1,
      idleMissions: 1,
      pausedMissions: 0,
      completedMissions: 1,
      failedMissions: 0,
      totalTasks: 4,
      runningTasks: 1,
      blockedTasks: 1,
      completedTasks: 1,
      failedTasks: 1,
      scheduledCount: 1,
    })
  })

  it("serializes concurrent updates via per-project mutex and resolves session owners", async () => {
    const store = new MissionStoreV3(createMemoryStorage(), "prj_lock", "/repo/lock")
    await store.create(
      makeDoc({
        id: "msn_lock",
        sessionID: "ses_coord",
        nodes: [makeTask("w1", { sessionID: "ses_worker_1", status: "running" })],
      }),
    )

    await Promise.all(
      Array.from({ length: 10 }, (_, idx) =>
        store.update("msn_lock", undefined, cur => ({
          ...cur,
          notes: `${cur.notes ?? ""}${idx},`,
        })),
      ),
    )

    const final = await store.get("msn_lock")
    assert.equal(final?.revision, 11)
    assert.equal(final?.notes?.split(",").filter(Boolean).length, 10)

    const coordOwner = await store.findOwnerBySessionID("ses_coord")
    assert.equal(coordOwner?.mission.id, "msn_lock")
    assert.equal(coordOwner?.node, undefined)

    const workerOwner = await store.findOwnerBySessionID("ses_worker_1")
    assert.equal(workerOwner?.mission.id, "msn_lock")
    assert.equal(workerOwner?.node?.key, "w1")
  })

  it("propagates new rootID to all descendants when parentID changes", async () => {
    const store = new MissionStoreV3(createMemoryStorage(), "prj_reparent", "/repo/reparent")
    await store.create(makeDoc({ id: "msn_root_a" }))
    await store.create(makeDoc({ id: "msn_root_b" }))
    await store.create(makeDoc({ id: "msn_mid", parentID: "msn_root_a" }))
    await store.create(makeDoc({ id: "msn_leaf", parentID: "msn_mid" }))
    assert.equal((await store.get("msn_leaf"))?.rootID, "msn_root_a")

    await store.update("msn_mid", 1, cur => ({ ...cur, parentID: "msn_root_b" }))
    assert.equal((await store.get("msn_mid"))?.rootID, "msn_root_b")
    assert.equal((await store.get("msn_leaf"))?.rootID, "msn_root_b")

    await store.update("msn_mid", 2, cur => ({ ...cur, parentID: null }))
    assert.equal((await store.get("msn_mid"))?.rootID, "msn_mid")
    assert.equal((await store.get("msn_leaf"))?.rootID, "msn_mid")
  })

  it("rejects duplicate sessionID ownership atomically across concurrent creates and task nodes", async () => {
    const store = new MissionStoreV3(createMemoryStorage(), "prj_sess", "/repo/sess")
    await store.create(
      makeDoc({
        id: "msn_owner",
        sessionID: "ses_coord_1",
        nodes: [makeTask("t1", { sessionID: "ses_task_1", status: "running" })],
      }),
    )

    await assert.rejects(
      () => store.create(makeDoc({ id: "msn_dup_coord", sessionID: "ses_coord_1" })),
      err => err instanceof MissionStoreError && err.code === "conflict",
    )
    await assert.rejects(
      () => store.create(makeDoc({ id: "msn_dup_task", sessionID: "ses_task_1" })),
      err => err instanceof MissionStoreError && err.code === "conflict",
    )

    const results = await Promise.allSettled([
      store.create(makeDoc({ id: "msn_race_a", sessionID: "ses_race" })),
      store.create(makeDoc({ id: "msn_race_b", sessionID: "ses_race" })),
    ])
    const fulfilled = results.filter(r => r.status === "fulfilled")
    const rejected = results.filter((r): r is PromiseRejectedResult => r.status === "rejected")
    assert.equal(fulfilled.length, 1)
    assert.equal(rejected.length, 1)
    assert.ok(rejected[0]!.reason instanceof MissionStoreError && rejected[0]!.reason.code === "conflict")

    // A stale kind:"mission" node carrying a sessionID must not block adopting an unowned session.
    await store.create(
      makeDoc({
        id: "msn_with_stale_sub",
        nodes: [{
          id: "nod_stale",
          key: "sub_deleted1",
          kind: "mission",
          title: "Deleted Child",
          brief: "Gone",
          status: "completed",
          blockedBy: [],
          childMissionID: "msn_deleted1",
          sessionID: "ses_stale_sub",
          createdAt: 1,
          updatedAt: 1,
        }],
      }),
    )
    assert.equal(await store.findOwnerBySessionID("ses_stale_sub"), undefined)
    const adoptedStale = await store.create(makeDoc({ id: "msn_adopt_stale", sessionID: "ses_stale_sub" }))
    assert.equal(adoptedStale.sessionID, "ses_stale_sub")
  })

  it("reparents atomically without partial writes when new parent fails validation at MISSION_MAX_NODES", async () => {
    const store = new MissionStoreV3(createMemoryStorage(), "prj_atomic", "/repo/atomic")
    const oldParent = await store.create(
      makeDoc({
        id: "msn_old_parent",
        nodes: [{
          id: "nod_child",
          key: "sub_child001",
          kind: "mission",
          title: "Child",
          brief: "Obj",
          status: "running",
          blockedBy: [],
          childMissionID: "msn_child001",
          createdAt: 1,
          updatedAt: 1,
        }],
      }),
    )
    const fullNodes = Array.from({ length: MISSION_MAX_NODES }, (_, idx) => makeTask(`t_${idx}`))
    const fullParent = await store.create(makeDoc({ id: "msn_full_parent", nodes: fullNodes }))
    const child = await store.create(makeDoc({ id: "msn_child001", parentID: oldParent.id }))
    const grand = await store.create(makeDoc({ id: "msn_grand001", parentID: child.id }))

    await assert.rejects(
      () =>
        store.updateWithReparent(
          child.id,
          child.revision,
          cur => ({ ...cur, parentID: fullParent.id }),
          (doc, _existing, _parent, ts) => ({
            id: "nod_new",
            key: `sub_${doc.id.slice(-8)}`,
            kind: "mission",
            title: doc.title,
            brief: doc.objective,
            status: "running",
            blockedBy: [],
            childMissionID: doc.id,
            createdAt: ts,
            updatedAt: ts,
          }),
        ),
      err => err instanceof MissionStoreError && err.code === "invalid",
    )

    // None of child, grandchild, oldParent, or fullParent may have changed.
    assert.deepEqual(await store.get(child.id), child)
    assert.deepEqual(await store.get(grand.id), grand)
    assert.deepEqual(await store.get(oldParent.id), oldParent)
    assert.deepEqual(await store.get(fullParent.id), fullParent)
  })
})
