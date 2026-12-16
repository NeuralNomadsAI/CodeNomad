import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { MissionRuntimeV3 } from "./runtime"
import { withGoalControl } from "./runtime-locks"
import { missionDocKey, projectTokenFor } from "./schema"
import { createMockPluginHarness, harnessStore, waitUntil } from "./test-harness"

for (const nested of [false, true]) {
  it(`replays a surviving peer idle after reader abort during autonomous admission (nested: ${nested})`, async () => {
    let now = 1_760_000_000_000
    let target = ""
    let reachedGoal = false
    let releaseGoal!: () => void
    let disposed = false
    const goalGate = new Promise<void>(resolve => { releaseGoal = resolve })

    const first = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => ++now,
      beforeGoalRead: async sid => {
        if (sid !== target || reachedGoal) return
        reachedGoal = true
        await goalGate
      },
    })
    const peer = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => ++now,
      sessions: first.sessions,
      storageData: first.storageData,
      goals: first.goals,
    })

    try {
      const parent = nested
        ? await first.callRpc("create", { title: "Parent", objective: "Coordinate" })
        : undefined
      const mission = await first.callRpc("create", {
        title: nested ? "Child" : "Root",
        objective: "Work",
        parentID: parent?.id,
      })
      const runID = mission.runs[0].id
      target = mission.sessionID

      const firstIdle = Effect.runPromise(first.idleHooks[0]!({ sessionID: mission.sessionID, background: [] }))
      await waitUntil(() => reachedGoal)

      if (nested) {
        const reserved = (await peer.callRpc("document", { missionID: mission.id })).mission
        assert.equal(reserved.autonomy.turns, 1)
      }

      // Capture a reentrant idle on the live peer while Location A holds idleReads during admission.
      await Effect.runPromise(peer.idleHooks[0]!({ sessionID: mission.sessionID, background: [] }))
      assert.equal(peer.prompts.length, 0)

      // Abort Location A before admission completes; its signal must not suppress peer B's replay.
      await first.dispose()
      disposed = true
      releaseGoal()
      await firstIdle

      await waitUntil(() => peer.prompts.some(p => p.sessionID === mission.sessionID))
      await setImmediate()

      const saved = (await peer.callRpc("document", { missionID: mission.id })).mission
      assert.equal(saved.status, "running")
      assert.equal(saved.sessionID, mission.sessionID)
      assert.equal(saved.runs[0].id, runID)
      assert.equal(saved.autonomy.phase, "working")
      assert.equal(saved.autonomy.turns, 1)
      assert.equal(first.prompts.filter(p => p.sessionID === mission.sessionID).length, 1)
      assert.equal(peer.prompts.filter(p => p.sessionID === mission.sessionID).length, 1)
    } finally {
      releaseGoal()
      await peer.dispose()
      if (!disposed) await first.dispose()
    }
  })
}

it("does not replay a peer idle after an uncertain synthetic attempt aborts", async () => {
  let now = 1_760_000_000_000
  let target = ""
  let reachedGoal = false
  let enteredSynthetic = false
  let releaseGoal!: () => void
  let disposed = false
  const goalGate = new Promise<void>(resolve => { releaseGoal = resolve })

  const first = await createMockPluginHarness({
    autonomous: true,
    skipStartupReconcile: true,
    now: () => ++now,
    beforeGoalRead: async sid => {
      if (sid !== target || reachedGoal) return
      reachedGoal = true
      await goalGate
    },
    failSynthetic: () => {
      enteredSynthetic = true
      return "hang"
    },
  })
  const peer = await createMockPluginHarness({
    autonomous: true,
    skipStartupReconcile: true,
    now: () => ++now,
    sessions: first.sessions,
    storageData: first.storageData,
    goals: first.goals,
  })

  try {
    const parent = await first.callRpc("create", { title: "Parent", objective: "Coordinate" })
    const child = await first.callRpc("create", { title: "Child", objective: "Work", parentID: parent.id })
    target = child.sessionID

    const firstIdle = Effect.runPromise(first.idleHooks[0]!({ sessionID: child.sessionID, background: [] }))
    await waitUntil(() => reachedGoal)

    await Effect.runPromise(peer.idleHooks[0]!({ sessionID: child.sessionID, background: [] }))
    releaseGoal()
    await waitUntil(() => enteredSynthetic)

    await first.dispose()
    disposed = true
    await firstIdle
    await setImmediate()

    const saved = (await peer.callRpc("document", { missionID: child.id })).mission
    assert.equal(saved.status, "running")
    assert.equal(saved.autonomy.phase, "working")
    assert.equal(saved.autonomy.turns, 0)
    assert.equal(peer.prompts.filter(p => p.sessionID === child.sessionID).length, 0)
  } finally {
    releaseGoal()
    await peer.dispose()
    if (!disposed) await first.dispose()
  }
})

for (const outcome of ["blocked", "progress"] as const) {
  it(`wakes a waiting autonomous parent on deferred native-Goal child report(${outcome}) only when blocked`, async () => {
    let now = 1_760_000_000_000
    const h = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => ++now,
    })

    try {
      const parent = await h.callRpc("create", { title: "Parent", objective: "Coordinate" })
      const childSessionID = "ses_native_child"
      h.sessions.set(childSessionID, { id: childSessionID, title: "Child", projectID: parent.projectID })
      const child = await h.callRpc("create", {
        parentID: parent.id,
        title: "Child",
        objective: "Work",
        sessionID: childSessionID,
      })
      const leaf = await h.callRpc("create", {
        parentID: child.id,
        title: "Leaf",
        objective: "Sub-work",
      })

      const wait = await h.callTool(
        "mission_report",
        { outcome: "progress", summary: "Waiting on child", waitForChildren: true },
        parent.sessionID,
      )
      assert.equal(wait.waitingForChildren, true)

      const waitingParent = (await h.callRpc("document", { missionID: parent.id })).mission
      assert.equal(waitingParent.autonomy.phase, "children")
      assert.deepEqual(waitingParent.autonomy.waiting, [child.id])

      const store = harnessStore(h, child)
      const currentChild = (await store.get(child.id))!
      assert.equal(currentChild.autonomy, undefined)

      const parentPromptsBefore = h.prompts.filter(row => row.sessionID === parent.sessionID).length
      await withGoalControl(store, currentChild, async () => {
        const reply = await h.callTool(
          "mission_report",
          { outcome, summary: outcome === "blocked" ? "Need external decision" : "Still working" },
          childSessionID,
        )
        assert.equal(reply.notifiedParent, false)
        const midParent = (await h.callRpc("document", { missionID: parent.id })).mission
        assert.equal(midParent.autonomy.phase, "children")
      })
      await setImmediate()

      const afterParent = (await h.callRpc("document", { missionID: parent.id })).mission
      const afterChild = (await h.callRpc("document", { missionID: child.id })).mission
      const afterLeaf = (await h.callRpc("document", { missionID: leaf.id })).mission
      const parentPromptsAfter = h.prompts.filter(row => row.sessionID === parent.sessionID).length

      assert.equal(afterChild.status, "running")
      assert.equal(afterLeaf.status, "running")
      assert.deepEqual(h.interruptedSessions, [])

      if (outcome === "blocked") {
        assert.equal(afterParent.nodes[0].status, "blocked")
        assert.equal(afterParent.autonomy.phase, "working")
        assert.equal(afterParent.autonomy.turns, 1)
        assert.equal(parentPromptsAfter, parentPromptsBefore + 1)
      } else {
        assert.equal(afterParent.nodes[0].status, "running")
        assert.equal(afterParent.autonomy.phase, "children")
        assert.equal(afterParent.autonomy.turns, 0)
        assert.equal(parentPromptsAfter, parentPromptsBefore)
      }
    } finally {
      await h.dispose()
    }
  })
}

for (const latestOwned of [false, true] as const) {
  it(`replays the surviving peer with the latest reentrant owned state (${latestOwned}) when the later reader aborts`, async () => {
    let now = 1_760_000_000_000
    let target = ""
    let reachedGoal = false
    let releaseGoal!: () => void
    let disposed = false
    const goalGate = new Promise<void>(resolve => { releaseGoal = resolve })

    const first = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => ++now,
      beforeGoalRead: async sid => {
        if (sid !== target || reachedGoal) return
        reachedGoal = true
        await goalGate
      },
    })
    const peer = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => ++now,
      sessions: first.sessions,
      storageData: first.storageData,
      goals: first.goals,
    })

    try {
      const mission = await first.callRpc("create", { title: "Root", objective: "Work" })
      target = mission.sessionID

      const firstIdle = Effect.runPromise(first.idleHooks[0]!({ sessionID: target, background: [] }))
      await waitUntil(() => reachedGoal)

      // Surviving peer B arrives first with the older polarity, then doomed reader A overwrites the latest fact.
      const bg = [{ sessionID: target }]
      await Effect.runPromise(peer.idleHooks[0]!({ sessionID: target, background: latestOwned ? [] : bg }))
      await Effect.runPromise(first.idleHooks[0]!({ sessionID: target, background: latestOwned ? bg : [] }))

      await first.dispose()
      disposed = true
      releaseGoal()
      await firstIdle

      const key = missionDocKey(projectTokenFor(mission.projectID, mission.projectCanonical), mission.id)
      if (latestOwned) {
        await waitUntil(() => (first.storageData.get(key) as { autonomy?: { backgroundAt?: number } } | undefined)?.autonomy?.backgroundAt !== undefined)
        await setImmediate()
        const saved = (await peer.callRpc("document", { missionID: mission.id })).mission
        assert.equal(saved.autonomy.turns, 0)
        assert.ok(saved.autonomy.backgroundAt !== undefined)
        assert.equal(peer.prompts.filter(p => p.sessionID === target).length, 0)
      } else {
        await waitUntil(() => peer.prompts.some(p => p.sessionID === target))
        await setImmediate()
        const saved = (await peer.callRpc("document", { missionID: mission.id })).mission
        assert.equal(saved.autonomy.turns, 1)
        assert.equal(saved.autonomy.backgroundAt, undefined)
        assert.equal(peer.prompts.filter(p => p.sessionID === target).length, 1)
      }
    } finally {
      releaseGoal()
      await peer.dispose()
      if (!disposed) await first.dispose()
    }
  })
}

for (const mode of ["decided", "replaced-execution", "ended-owned", "abort-second-admission", "abort-during-synthetic"] as const) {
  it(`handles admission === "ended" single-owner handoff without duplication or dropped owned work (${mode})`, async () => {
    let now = 1_760_000_000_000
    let target = ""
    let goalCalls = 0
    let reachedGoal = false
    let reachedSecondGoal = false
    let enteredSynthetic = false
    let releaseGoal!: () => void
    let releaseSecondGoal!: () => void
    let disposed = false
    const goalGate = new Promise<void>(resolve => { releaseGoal = resolve })
    const secondGoalGate = new Promise<void>(resolve => { releaseSecondGoal = resolve })

    const first = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => ++now,
      beforeGoalRead: async sid => {
        if (sid !== target) return
        const call = ++goalCalls
        if (call === 1) {
          reachedGoal = true
          await goalGate
        } else if (call === 2 && (mode === "abort-second-admission" || mode === "abort-during-synthetic")) {
          reachedSecondGoal = true
          await secondGoalGate
        }
      },
      failSynthetic: mode === "abort-during-synthetic" ? () => {
        enteredSynthetic = true
        return "hang"
      } : undefined,
    })
    const peer = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => ++now,
      sessions: first.sessions,
      storageData: first.storageData,
      goals: first.goals,
    })

    try {
      const mission = await first.callRpc("create", { title: "Root", objective: "Work" })
      target = mission.sessionID
      const key = missionDocKey(projectTokenFor(mission.projectID, mission.projectCanonical), mission.id)
      const doc = first.storageData.get(key) as { autonomy: { since: number; pendingPrompt?: string } }
      Object.assign(doc.autonomy, { since: 0, pendingPrompt: "Check" })
      const busyAt = ++now
      first.sessions.get(target)!.time = { busy: DateTime.makeUnsafe(busyAt) }

      const initialFirstPrompts = first.prompts.filter(p => p.sessionID === target).length
      const firstIdle = Effect.runPromise(first.idleHooks[0]!({ sessionID: target, background: [] }))
      await waitUntil(() => reachedGoal)

      // The shared execution finishes during the first admission.
      first.sessions.get(target)!.time = { busy: DateTime.makeUnsafe(busyAt), idle: DateTime.makeUnsafe(busyAt + 10) }
      if (mode === "decided" || mode === "replaced-execution" || mode === "ended-owned") {
        await Effect.runPromise(peer.idleHooks[0]!({
          sessionID: target,
          background: mode === "ended-owned" ? [{ sessionID: target }] : [],
        }))
        if (mode === "replaced-execution") {
          const peerGet = peer.ctx.session.get
          let replaced = false
          Object.assign(peer.ctx.session, {
            get: (input: Parameters<typeof peerGet>[0]) => {
              if (!replaced && input.sessionID === target) {
                replaced = true
                first.sessions.get(target)!.time = { busy: DateTime.makeUnsafe(busyAt + 50), idle: DateTime.makeUnsafe(busyAt + 60) }
              }
              return peerGet(input)
            },
          })
        }
      }
      releaseGoal()

      if (mode === "abort-second-admission") {
        await waitUntil(() => reachedSecondGoal)
        await Effect.runPromise(peer.idleHooks[0]!({ sessionID: target, background: [] }))
        await first.dispose()
        disposed = true
        releaseSecondGoal()
        await firstIdle
        await waitUntil(() => peer.prompts.some(p => p.sessionID === target))
        await setImmediate()
        const saved = (await peer.callRpc("document", { missionID: mission.id })).mission
        assert.equal(saved.autonomy.pendingPrompt, undefined)
        assert.equal(saved.autonomy.turns, 0)
        assert.equal(first.prompts.filter(p => p.sessionID === target).length, initialFirstPrompts)
        assert.equal(peer.prompts.filter(p => p.sessionID === target).length, 1)
      } else if (mode === "abort-during-synthetic") {
        await waitUntil(() => reachedSecondGoal)
        await Effect.runPromise(peer.idleHooks[0]!({ sessionID: target, background: [] }))
        releaseSecondGoal()
        await waitUntil(() => enteredSynthetic)
        await first.dispose()
        disposed = true
        await firstIdle
        await setImmediate()
        const saved = (await peer.callRpc("document", { missionID: mission.id })).mission
        assert.equal(saved.autonomy.pendingPrompt, "Check")
        assert.equal(saved.autonomy.turns, 0)
        assert.equal(peer.prompts.filter(p => p.sessionID === target).length, 0)
      } else if (mode === "replaced-execution") {
        await firstIdle
        await setImmediate()
        await setImmediate()
        const saved = (await peer.callRpc("document", { missionID: mission.id })).mission
        assert.equal(saved.autonomy.pendingPrompt, "Check")
        assert.equal(saved.autonomy.turns, 0)
        assert.equal(first.prompts.filter(p => p.sessionID === target).length, initialFirstPrompts)
        assert.equal(peer.prompts.filter(p => p.sessionID === target).length, 0)
      } else if (mode === "ended-owned") {
        await firstIdle
        await waitUntil(() => (first.storageData.get(key) as { autonomy?: { backgroundAt?: number } } | undefined)?.autonomy?.backgroundAt !== undefined)
        await setImmediate()
        const saved = (await peer.callRpc("document", { missionID: mission.id })).mission
        assert.equal(saved.autonomy.pendingPrompt, "Check")
        assert.equal(saved.autonomy.turns, 0)
        assert.ok(saved.autonomy.backgroundAt !== undefined)
        assert.equal(first.prompts.filter(p => p.sessionID === target).length, initialFirstPrompts)
        assert.equal(peer.prompts.filter(p => p.sessionID === target).length, 0)
      } else {
        await firstIdle
        await waitUntil(() => (first.storageData.get(key) as { autonomy?: { pendingPrompt?: string } } | undefined)?.autonomy?.pendingPrompt === undefined)
        await setImmediate()
        const saved = (await peer.callRpc("document", { missionID: mission.id })).mission
        assert.equal(saved.autonomy.pendingPrompt, undefined)
        assert.equal(saved.autonomy.turns, 0)
        const totalNewPrompts = (first.prompts.filter(p => p.sessionID === target).length - initialFirstPrompts)
          + peer.prompts.filter(p => p.sessionID === target).length
        assert.equal(totalNewPrompts, 1)
      }
    } finally {
      releaseGoal()
      releaseSecondGoal()
      await peer.dispose()
      if (!disposed) await first.dispose()
    }
  })
}

for (const owned of [false, true]) {
  it(`settles a failed ended execution without advancing or masking error with background work (owned: ${owned})`, async () => {
    let now = 1_760_000_000_000
    let target = ""
    let reachedGoal = false
    let releaseGoal!: () => void
    const goalGate = new Promise<void>(resolve => { releaseGoal = resolve })

    const first = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => ++now,
      beforeGoalRead: async sid => {
        if (sid !== target || reachedGoal) return
        reachedGoal = true
        await goalGate
      },
    })
    const peer = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => ++now,
      sessions: first.sessions,
      storageData: first.storageData,
      goals: first.goals,
    })

    try {
      const mission = await first.callRpc("create", { title: "Root", objective: "Work" })
      target = mission.sessionID
      const key = missionDocKey(projectTokenFor(mission.projectID, mission.projectCanonical), mission.id)
      const busyAt = ++now
      first.sessions.get(target)!.time = { busy: DateTime.makeUnsafe(busyAt) }

      const initialFirstPrompts = first.prompts.filter(p => p.sessionID === target).length
      const firstIdle = Effect.runPromise(first.idleHooks[0]!({ sessionID: target, background: [] }))
      await waitUntil(() => reachedGoal)

      // The shared execution fails during admission while peer B captures an idle (with or without owned background work).
      const session = first.sessions.get(target)!
      session.time = { busy: DateTime.makeUnsafe(busyAt), idle: DateTime.makeUnsafe(busyAt + 10) }
      session.outcome = "failed"
      await Effect.runPromise(peer.idleHooks[0]!({ sessionID: target, background: owned ? [{ sessionID: target }] : [] }))
      releaseGoal()
      await firstIdle

      await waitUntil(() => (first.storageData.get(key) as { status?: string } | undefined)?.status === "paused")
      await setImmediate()
      const saved = (await peer.callRpc("document", { missionID: mission.id })).mission
      assert.equal(saved.status, "paused")
      assert.equal(saved.autonomy.phase, "error")
      assert.equal(saved.autonomy.backgroundAt, undefined)
      assert.equal(saved.autonomy.turns, 0)
      assert.equal(first.prompts.filter(p => p.sessionID === target).length, initialFirstPrompts)
      assert.equal(peer.prompts.filter(p => p.sessionID === target).length, 0)
    } finally {
      releaseGoal()
      await peer.dispose()
      await first.dispose()
    }
  })
}

it("keeps the highest observed reentrant signal even when an earlier owner scan finishes later", async () => {
  let now = 1_760_000_000_000
  let target = ""
  let reachedGoal = false
  let delayPeerScan = false
  let peerScanPaused = false
  let releaseGoal!: () => void
  let releasePeerScan!: () => void
  let disposed = false
  const goalGate = new Promise<void>(resolve => { releaseGoal = resolve })
  const peerScanGate = new Promise<void>(resolve => { releasePeerScan = resolve })

  const first = await createMockPluginHarness({
    autonomous: true,
    skipStartupReconcile: true,
    now: () => ++now,
    beforeGoalRead: async sid => {
      if (sid !== target || reachedGoal) return
      reachedGoal = true
      await goalGate
    },
  })
  const peer = await createMockPluginHarness({
    autonomous: true,
    skipStartupReconcile: true,
    now: () => ++now,
    sessions: first.sessions,
    storageData: first.storageData,
    goals: first.goals,
  })

  const peerController = new AbortController()
  try {
    const mission = await first.callRpc("create", { title: "Root", objective: "Work" })
    target = mission.sessionID

    const peerStore = harnessStore(peer, mission)
    const baseRetry = peerStore.withReadRetry.bind(peerStore)
    peerStore.withReadRetry = (retries?: 1 | 2) => {
      const retried = baseRetry(retries)
      const findOwner = retried.findOwnerBySessionID.bind(retried)
      retried.findOwnerBySessionID = async sid => {
        const found = await findOwner(sid)
        if (delayPeerScan && !peerScanPaused && sid === target) {
          peerScanPaused = true
          await peerScanGate
        }
        return found
      }
      return retried
    }
    const peerRuntime = new MissionRuntimeV3(peer.ctx, peerStore, { now: () => ++now, signal: peerController.signal })

    const firstIdle = Effect.runPromise(first.idleHooks[0]!({ sessionID: target, background: [] }))
    await waitUntil(() => reachedGoal)

    // Older signal (smaller observed, owned=true) starts first and pauses after releasing the store lock.
    delayPeerScan = true
    const olderIdle = peerRuntime.handleSessionIdle(target, 1, 1)
    await waitUntil(() => peerScanPaused)

    // Newer signal (larger observed, owned=false) arrives on A and finishes capture first.
    await Effect.runPromise(first.idleHooks[0]!({ sessionID: target, background: [] }))

    // Now the older owner lookup returns after the newer capture; it must not overwrite the newer signal.
    releasePeerScan()
    await olderIdle

    await first.dispose()
    disposed = true
    releaseGoal()
    await firstIdle

    await waitUntil(() => peer.prompts.some(p => p.sessionID === target))
    await setImmediate()
    const saved = (await peer.callRpc("document", { missionID: mission.id })).mission
    assert.equal(saved.autonomy.turns, 1)
    assert.equal(saved.autonomy.backgroundAt, undefined)
    assert.equal(peer.prompts.filter(p => p.sessionID === target).length, 1)
  } finally {
    releasePeerScan()
    releaseGoal()
    peerController.abort()
    await peer.dispose()
    if (!disposed) await first.dispose()
  }
})

for (const stage of ["capture", "replay"] as const) {
  it(`refuses reentrant peer signal from a replaced pass (${stage})`, async () => {
    let now = 1_760_000_000_000
    let target = ""
    let reachedGoal = false
    let releaseGoal!: () => void
    let disposed = false
    const goalGate = new Promise<void>(resolve => { releaseGoal = resolve })

    const first = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => ++now,
      beforeGoalRead: async sid => {
        if (sid !== target || reachedGoal) return
        reachedGoal = true
        await goalGate
      },
    })
    const peer = await createMockPluginHarness({
      autonomous: true,
      skipStartupReconcile: true,
      now: () => ++now,
      sessions: first.sessions,
      storageData: first.storageData,
      goals: first.goals,
    })

    try {
      const mission = await first.callRpc("create", { title: "Root", objective: "Work" })
      target = mission.sessionID
      const key = missionDocKey(projectTokenFor(mission.projectID, mission.projectCanonical), mission.id)
      const replacePass = () => {
        const cur = structuredClone(first.storageData.get(key)) as any
        const nextRunID = "run_replaced_pass"
        const replacedAt = ++now
        cur.revision += 1
        cur.runs = [{ id: nextRunID, status: "running", startedAt: replacedAt, trigger: "manual" }]
        cur.autonomy = { ...cur.autonomy, turns: 0, since: replacedAt }
        first.storageData.set(key, cur)
        return nextRunID
      }

      const firstIdle = Effect.runPromise(first.idleHooks[0]!({ sessionID: target, background: [] }))
      await waitUntil(() => reachedGoal)

      if (stage === "capture") {
        // Pass 2 replaces Pass 1 before peer B's idle arrives: Pass 1's admissionRead must refuse capture
        // and let Pass 2 wait for the lifecycle lock rather than swallowing it into Pass 1.
        const nextRunID = replacePass()
        const peerIdle = Effect.runPromise(peer.idleHooks[0]!({ sessionID: target, background: [] }))
        await setImmediate()
        await first.dispose()
        disposed = true
        releaseGoal()
        await firstIdle
        await peerIdle
        await setImmediate()
        const saved = (await peer.callRpc("document", { missionID: mission.id })).mission
        assert.equal(saved.runs[0].id, nextRunID)
        assert.equal(saved.autonomy.turns, 1)
        assert.equal(peer.prompts.filter(p => p.sessionID === target).length, 1)
      } else {
        // Peer B captures Pass 1, then Pass 2 replaces Pass 1 before A aborts: replay must refuse under lock.
        await Effect.runPromise(peer.idleHooks[0]!({ sessionID: target, background: [] }))
        const nextRunID = replacePass()
        await first.dispose()
        disposed = true
        releaseGoal()
        await firstIdle
        await setImmediate()
        const saved = (await peer.callRpc("document", { missionID: mission.id })).mission
        assert.equal(saved.runs[0].id, nextRunID)
        assert.equal(saved.autonomy.turns, 0)
        assert.equal(peer.prompts.filter(p => p.sessionID === target).length, 0)
      }
    } finally {
      releaseGoal()
      await peer.dispose()
      if (!disposed) await first.dispose()
    }
  })
}

it("ignores an older replayed idle arriving during admission without hijacking the initiating decision", async () => {
  let now = 1_760_000_000_000
  let target = ""
  let reachedGoal = false
  let delayPeerScan = false
  let peerScanPaused = false
  let releaseGoal!: () => void
  let releasePeerScan!: () => void
  const goalGate = new Promise<void>(resolve => { releaseGoal = resolve })
  const peerScanGate = new Promise<void>(resolve => { releasePeerScan = resolve })

  const first = await createMockPluginHarness({
    autonomous: true,
    skipStartupReconcile: true,
    now: () => ++now,
    beforeGoalRead: async sid => {
      if (sid !== target || reachedGoal) return
      reachedGoal = true
      await goalGate
    },
  })
  const peer = await createMockPluginHarness({
    autonomous: true,
    skipStartupReconcile: true,
    now: () => ++now,
    sessions: first.sessions,
    storageData: first.storageData,
    goals: first.goals,
  })

  const peerController = new AbortController()
  try {
    const mission = await first.callRpc("create", { title: "Root", objective: "Work" })
    target = mission.sessionID
    const peerStore = harnessStore(peer, mission)
    const baseRetry = peerStore.withReadRetry.bind(peerStore)
    peerStore.withReadRetry = (retries?: 1 | 2) => {
      const retried = baseRetry(retries)
      const findOwner = retried.findOwnerBySessionID.bind(retried)
      retried.findOwnerBySessionID = async sid => {
        const found = await findOwner(sid)
        if (delayPeerScan && !peerScanPaused && sid === target) {
          peerScanPaused = true
          await peerScanGate
        }
        return found
      }
      return retried
    }
    const peerRuntime = new MissionRuntimeV3(peer.ctx, peerStore, { now: () => ++now, signal: peerController.signal })

    // An older idle (smaller observed, owned=true) begins before the initiating hook and pauses after releasing store.lock.
    delayPeerScan = true
    const olderIdle = peerRuntime.handleSessionIdle(target, 1, 1)
    await waitUntil(() => peerScanPaused)

    // Initiating hook (larger observed, owned=false) enters admission while olderIdle is still delayed.
    const initialFirstPrompts = first.prompts.filter(p => p.sessionID === target).length
    const firstIdle = Effect.runPromise(first.idleHooks[0]!({ sessionID: target, background: [] }))
    await waitUntil(() => reachedGoal)

    // Older idle reaches idleReads during A's admission: must be ignored as stale and never hijack A into backgroundAt.
    releasePeerScan()
    await olderIdle
    releaseGoal()
    await firstIdle
    await setImmediate()

    const saved = (await peer.callRpc("document", { missionID: mission.id })).mission
    assert.equal(saved.autonomy.turns, 1)
    assert.equal(saved.autonomy.backgroundAt, undefined)
    assert.equal(first.prompts.filter(p => p.sessionID === target).length, initialFirstPrompts + 1)
    assert.equal(peer.prompts.filter(p => p.sessionID === target).length, 0)
  } finally {
    releasePeerScan()
    releaseGoal()
    peerController.abort()
    await peer.dispose()
    await first.dispose()
  }
})

it("preserves owned background work on ended execution when a prior execution failed before pendingPrompt", async () => {
  let now = 1_760_000_000_000
  let target = ""
  let reachedGoal = false
  let releaseGoal!: () => void
  const goalGate = new Promise<void>(resolve => { releaseGoal = resolve })

  const first = await createMockPluginHarness({
    autonomous: true,
    skipStartupReconcile: true,
    now: () => ++now,
    beforeGoalRead: async sid => {
      if (sid !== target || reachedGoal) return
      reachedGoal = true
      await goalGate
    },
  })
  const peer = await createMockPluginHarness({
    autonomous: true,
    skipStartupReconcile: true,
    now: () => ++now,
    sessions: first.sessions,
    storageData: first.storageData,
    goals: first.goals,
  })

  try {
    const mission = await first.callRpc("create", { title: "Root", objective: "Work" })
    target = mission.sessionID
    const key = missionDocKey(projectTokenFor(mission.projectID, mission.projectCanonical), mission.id)
    const doc = first.storageData.get(key) as { autonomy: { since: number; pendingPrompt?: string } }
    Object.assign(doc.autonomy, { since: 0, pendingPrompt: "Check" })
    const busyAt = ++now
    first.sessions.get(target)!.time = { busy: DateTime.makeUnsafe(busyAt) }

    const initialFirstPrompts = first.prompts.filter(p => p.sessionID === target).length
    const firstIdle = Effect.runPromise(first.idleHooks[0]!({ sessionID: target, background: [] }))
    await waitUntil(() => reachedGoal)

    const session = first.sessions.get(target)!
    session.time = { busy: DateTime.makeUnsafe(busyAt), idle: DateTime.makeUnsafe(busyAt + 10) }
    session.outcome = "failed"
    await Effect.runPromise(peer.idleHooks[0]!({ sessionID: target, background: [{ sessionID: target }] }))
    releaseGoal()
    await firstIdle

    await waitUntil(() => (first.storageData.get(key) as { autonomy?: { backgroundAt?: number } } | undefined)?.autonomy?.backgroundAt !== undefined)
    await setImmediate()
    const saved = (await peer.callRpc("document", { missionID: mission.id })).mission
    assert.equal(saved.status, "running")
    assert.equal(saved.autonomy.pendingPrompt, "Check")
    assert.equal(saved.autonomy.turns, 0)
    assert.ok(saved.autonomy.backgroundAt !== undefined)
    assert.equal(first.prompts.filter(p => p.sessionID === target).length, initialFirstPrompts)
    assert.equal(peer.prompts.filter(p => p.sessionID === target).length, 0)
  } finally {
    releaseGoal()
    await peer.dispose()
    await first.dispose()
  }
})

it("prefers a distinct live peer over the initiating reader on ended while keeping latest polarity", async () => {
  let now = 1_760_000_000_000
  let target = ""
  let reachedGoal = false
  let releaseGoal!: () => void
  const goalGate = new Promise<void>(resolve => { releaseGoal = resolve })

  const first = await createMockPluginHarness({
    autonomous: true,
    skipStartupReconcile: true,
    now: () => ++now,
    beforeGoalRead: async sid => {
      if (sid !== target || reachedGoal) return
      reachedGoal = true
      await goalGate
    },
  })
  const peer = await createMockPluginHarness({
    autonomous: true,
    skipStartupReconcile: true,
    now: () => ++now,
    sessions: first.sessions,
    storageData: first.storageData,
    goals: first.goals,
  })

  try {
    const mission = await first.callRpc("create", { title: "Root", objective: "Work" })
    target = mission.sessionID
    const key = missionDocKey(projectTokenFor(mission.projectID, mission.projectCanonical), mission.id)
    const doc = first.storageData.get(key) as { autonomy: { since: number; pendingPrompt?: string } }
    Object.assign(doc.autonomy, { since: 0, pendingPrompt: "Check" })
    const busyAt = ++now
    first.sessions.get(target)!.time = { busy: DateTime.makeUnsafe(busyAt) }

    const initialFirstPrompts = first.prompts.filter(p => p.sessionID === target).length
    const firstIdle = Effect.runPromise(first.idleHooks[0]!({ sessionID: target, background: [] }))
    await waitUntil(() => reachedGoal)

    first.sessions.get(target)!.time = { busy: DateTime.makeUnsafe(busyAt), idle: DateTime.makeUnsafe(busyAt + 10) }
    // Peer B arrives first with owned=true, then initiating reader A arrives later with owned=false.
    await Effect.runPromise(peer.idleHooks[0]!({ sessionID: target, background: [{ sessionID: target }] }))
    await Effect.runPromise(first.idleHooks[0]!({ sessionID: target, background: [] }))
    releaseGoal()
    await firstIdle

    await waitUntil(() => peer.prompts.some(p => p.sessionID === target))
    await setImmediate()
    const saved = (await peer.callRpc("document", { missionID: mission.id })).mission
    assert.equal(saved.autonomy.pendingPrompt, undefined)
    assert.equal(saved.autonomy.backgroundAt, undefined)
    assert.equal(saved.autonomy.turns, 0)
    assert.equal(first.prompts.filter(p => p.sessionID === target).length, initialFirstPrompts)
    assert.equal(peer.prompts.filter(p => p.sessionID === target).length, 1)
  } finally {
    releaseGoal()
    await peer.dispose()
    await first.dispose()
  }
})
