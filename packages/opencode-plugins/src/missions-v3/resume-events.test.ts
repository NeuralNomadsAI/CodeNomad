import assert from "node:assert/strict"
import { it } from "node:test"
import { DateTime, Effect } from "effect"
import { missionDocKey, projectTokenFor } from "./schema"
import { createMockPluginHarness, type MockHarness } from "./test-harness"

const brief = { title: "Verify", objective: "Finish the pass" }
const daily = { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 hour" } }
const idle = (h: MockHarness, sessionID: string) => Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
const read = async (h: MockHarness, missionID: string) => (await h.callRpc("document", { missionID })).mission

async function tree(h: MockHarness, launchLimit = 1) {
  const root = await h.callRpc("create", { ...brief, schedules: [daily] })
  const key = missionDocKey(projectTokenFor(root.projectID, root.projectCanonical), root.id)
  h.storageData.set(key, { ...root, launchLimit })
  const { id: missionID, sessionID } = root
  await h.callTool("codenomad_mission_tick", { missionID, scheduleID: daily.id }, sessionID)
  const child = await h.callRpc("create", { ...brief, parentID: missionID })
  const { mission: paused } = await h.callRpc("control", { missionID, action: "pause", graceful: true })
  const resume = (notify: () => Promise<void>, refuse = false) => {
    const command = h.ctx.session.command
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => input.text === "resume" && input.sessionID === child.sessionID
        ? Effect.promise(notify).pipe(Effect.andThen(refuse ? Effect.fail(new Error("refused")) : command(input)))
        : command(input),
    })
    return h.callRpc("control", { missionID, action: "resume", expectedRevision: paused.revision, compact: true })
  }
  return { missionID, sessionID, child, key, paused, resume }
}

for (const refused of [false, true]) {
  for (const event of ["idle", "goal and idle", "failed goal"]) {
    it(`settles the final scheduled pass during child resume (${event}, refusal: ${refused})`, async () => {
      const h = await createMockPluginHarness({ skipStartupReconcile: true })
      try {
        const { missionID, sessionID, child, paused, resume } = await tree(h)
        const result = resume(async () => {
          const goal = h.goals.get(sessionID)!
          assert.equal(goal.status, "active")
          if (event === "failed goal") {
            h.sessions.get(sessionID)!.time = { idle: DateTime.makeUnsafe(Number(paused.runs.at(-1).startedAt) + 100) }
            await h.emitGoalChanged(sessionID, { ...goal, status: "paused", reason: "provider error" })
          } else {
            const completed = { ...goal, status: "complete" as const }
            if (event === "idle") h.goals.set(sessionID, completed)
            else await h.emitGoalChanged(sessionID, completed)
            await idle(h, sessionID)
            await idle(h, sessionID)
          }
        }, refused)
        if (refused) await assert.rejects(result, { data: { code: "conflict" } })
        else await result
        const current = await read(h, missionID)
        const outcome = event === "failed goal" ? "failed" : "completed"
        assert.deepEqual([current.status, current.runs.at(-1).status], [outcome, outcome])
        assert.equal(current.runs.at(-1).id, paused.runs.at(-1).id)
        if (event === "failed goal") assert.equal(current.runs.at(-1).summary, "provider error")
        else if (event === "goal and idle") assert.equal(current.goal.status, "complete")
        if (!refused) assert.equal((await result).mission.revision, current.revision)
        assert.equal((await read(h, child.id)).status, refused ? "paused" : "running")
        assert.equal(h.automations.size, 0)
        await idle(h, sessionID)
        assert.equal((await read(h, missionID)).revision, current.revision)
      } finally { await h.dispose() }
    })
  }
}

it("accepts a reentrant idle hook during the live goal read without replaying it in a loop", async () => {
  let hook: (() => Promise<void>) | undefined
  let reads = 0
  const h = await createMockPluginHarness({ skipStartupReconcile: true, beforeGoalRead: async sid => {
    if (sid === rootSession && hook) {
      if (++reads > 4) throw new Error("idle loop")
      await hook()
    }
  } })
  let rootSession: string | undefined
  try {
    const { sessionID, resume } = await tree(h, 2)
    rootSession = sessionID
    const { mission } = await resume(async () => {
      await h.emitGoalChanged(sessionID, { ...h.goals.get(sessionID)!, status: "complete" })
      hook = () => idle(h, sessionID)
    })
    assert.ok(reads > 0 && reads <= 4)
    assert.equal(mission.status, "idle")
    assert.equal(mission.runs.at(-1).status, "completed")
    assert.equal(h.automations.size, 1)
  } finally { await h.dispose() }
})

for (const initial of ["paused", "absent"]) {
  for (const timing of ["before activation", "before newer activation", "before child refusal", "after activation event", "after readback", "fresh timestamp"]) {
    it(`dates idle against the activation confirmed by readback (${initial}, ${timing})`, async () => {
      const h = await createMockPluginHarness({ skipStartupReconcile: true })
      try {
        const { missionID, sessionID, resume } = await tree(h, 2)
        if (initial === "absent") h.goals.set(sessionID, null)
        const command = h.ctx.session.command
        let activated = false
        Object.assign(h.ctx.session, {
          command: (input: Parameters<typeof command>[0]) => {
            if (input.sessionID !== sessionID) return command(input)
            return Effect.promise(async () => {
              assert.equal(h.goals.get(sessionID)?.status, initial === "paused" ? "paused" : undefined)
              await idle(h, sessionID)
            }).pipe(Effect.andThen(command(input)), Effect.tap(() => Effect.promise(async () => {
              activated = true
              if (timing === "after activation event" || timing === "before newer activation") {
                const active = h.goals.get(sessionID)!
                await h.emitGoalChanged(sessionID, active)
                await idle(h, sessionID)
                if (timing === "before newer activation") h.goals.set(sessionID, { ...active, updatedAt: active.updatedAt + 1 })
              }
            })))
          },
        })
        const refused = timing === "before child refusal"
        const result = resume(async () => {
          assert.ok(activated)
          const active = h.goals.get(sessionID)!
          if (timing === "after readback") await idle(h, sessionID)
          if (timing === "fresh timestamp") h.sessions.get(sessionID)!.time = { idle: DateTime.makeUnsafe(active.updatedAt + 1) }
          await h.emitGoalChanged(sessionID, { ...active, status: "complete", updatedAt: active.updatedAt + 2 })
        }, refused)
        if (refused) await assert.rejects(result, { data: { code: "conflict" } })
        const mission = refused ? await read(h, missionID) : (await result).mission
        const early = timing.startsWith("before")
        assert.deepEqual([mission.status, mission.runs.at(-1).status], early ? ["running", "running"] : ["idle", "completed"])
        if (early) {
          await h.callTool("mission_report", { outcome: "failed", summary: "Not finished" }, sessionID)
          assert.equal((await read(h, missionID)).runs.at(-1).status, "failed")
        }
      } finally { await h.dispose() }
    })
  }
}

it("keeps a fresh idle when a duplicate of the activation already read back arrives during child resume", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const { sessionID, resume } = await tree(h)
    const { mission } = await resume(async () => {
      const active = h.goals.get(sessionID)!
      const completed = { ...active, status: "complete" as const, updatedAt: active.updatedAt + 1 }
      h.goals.set(sessionID, completed)
      await idle(h, sessionID)
      await h.emitGoalChanged(sessionID, active)
      await h.emitGoalChanged(sessionID, completed)
    })
    assert.equal(mission.status, "completed")
    assert.equal(mission.runs.at(-1).status, "completed")
  } finally { await h.dispose() }
})

for (const variant of ["clear", "complete", "replacement", "refused child"]) {
  it(`keeps the only idle received while checking the coordinator's activity (${variant})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { missionID, sessionID, resume, paused } = await tree(h)
      const get = h.ctx.session.get
      let delivered = false
      const result = resume(async () => {
        const active = h.goals.get(sessionID)!
        await h.emitGoalChanged(sessionID, variant === "complete" ? { ...active, status: "complete" } : null)
        Object.assign(h.ctx.session, {
          get: (input: Parameters<typeof get>[0]) => get(input).pipe(Effect.tap(() => Effect.promise(async () => {
            if (input.sessionID !== sessionID || delivered) return
            delivered = true
            if (variant === "replacement") h.goals.set(sessionID, { ...active, id: "replacement" as typeof active.id })
            await idle(h, sessionID)
          }))),
        })
      }, variant === "refused child")
      if (variant === "refused child") await assert.rejects(result, { data: { code: "conflict" } })
      else await result
      assert.ok(delivered)
      const saved = await read(h, missionID)
      const status = variant === "replacement" ? "running" : "completed"
      assert.deepEqual([saved.status, saved.runs.at(-1).status], [status, status])
      assert.equal(saved.runs.at(-1).id, paused.runs.at(-1).id)
      if (variant !== "refused child") assert.equal((await result).mission.revision, saved.revision)
      if (variant === "replacement") assert.equal(h.goals.get(sessionID)?.id, "replacement")
    } finally { await h.dispose() }
  })
}

for (const end of ["clear", "complete"]) {
  for (const activity of ["idle", "busy", "replacement", "refused child"]) {
    it(`rechecks a busy observation overtaken by another idle (${end}, ${activity})`, async () => {
      const h = await createMockPluginHarness({ skipStartupReconcile: true })
      try {
        const { sessionID, missionID, resume } = await tree(h)
        const get = h.ctx.session.get
        let reads = 0
        const result = resume(async () => {
          const active = h.goals.get(sessionID)!
          await idle(h, sessionID)
          const session = h.sessions.get(sessionID)!
          session.time = { busy: DateTime.makeUnsafe(active.updatedAt + 1) }
          await h.emitGoalChanged(sessionID, end === "clear" ? null : { ...active, status: "complete", updatedAt: active.updatedAt + 2 })
          Object.assign(h.ctx.session, {
            get: (input: Parameters<typeof get>[0]) => get(input).pipe(Effect.tap(() => Effect.promise(async () => {
              if (input.sessionID !== sessionID || ++reads > 4) return
              if (activity === "replacement") h.goals.set(sessionID, { ...active, id: "replacement" as typeof active.id })
              if (activity !== "busy") session.time = { idle: DateTime.makeUnsafe(active.updatedAt + 3) }
              // Every read echoes the notification, even if nothing else changed.
              await idle(h, sessionID)
              await idle(h, sessionID)
            }))),
          })
        }, activity === "refused child")
        if (activity === "refused child") await assert.rejects(result, { data: { code: "conflict" } })
        else await result
        const saved = await read(h, missionID)
        const expected = activity === "busy" || activity === "replacement" ? "running" : "completed"
        assert.deepEqual([saved.status, saved.runs.at(-1).status], [expected, expected])
        assert.equal(reads, activity === "replacement" ? 1 : 2)
        if (activity === "replacement") assert.equal(h.goals.get(sessionID)?.id, "replacement")
        if (activity !== "refused child") assert.equal((await result).mission.revision, saved.revision)
      } finally { await h.dispose() }
    })
  }
}

for (const end of ["clear", "complete"]) {
  it(`retains the real idle after a repeated ${end} invalidates a busy read`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const { sessionID, missionID, resume } = await tree(h)
      const get = h.ctx.session.get
      let reads = 0
      const { mission } = await resume(async () => {
        const active = h.goals.get(sessionID)!
        const goal = end === "clear" ? null : { ...active, status: "complete" as const, updatedAt: active.updatedAt + 2 }
        await idle(h, sessionID)
        const session = h.sessions.get(sessionID)!
        session.time = { busy: DateTime.makeUnsafe(active.updatedAt + 1) }
        await h.emitGoalChanged(sessionID, goal)
        Object.assign(h.ctx.session, {
          get: (input: Parameters<typeof get>[0]) => get(input).pipe(Effect.tap(() => Effect.promise(async () => {
            if (input.sessionID !== sessionID) return
            if (++reads === 1) await h.emitGoalChanged(sessionID, goal)
            if (reads === 2) {
              session.time = { idle: DateTime.makeUnsafe(active.updatedAt + 3) }
              await idle(h, sessionID)
            }
          }))),
        })
      })
      assert.deepEqual([mission.status, mission.runs.at(-1).status], ["completed", "completed"])
      assert.equal((await read(h, missionID)).revision, mission.revision)
      assert.equal(reads, 3)
      assert.equal(h.automations.size, 0)
    } finally { await h.dispose() }
  })

  for (const timing of ["during", "after"]) {
    for (const failure of ["transient", "persistent", "stale", "replacement", "late replacement", "reentrant", "new pass", "transient then idle"]) {
      it(`checks ${end} after ${failure} session read ${timing} resume`, async () => {
        const h = await createMockPluginHarness({ skipStartupReconcile: true })
        try {
          const { missionID, sessionID, resume, paused, key } = await tree(h)
          const get = h.ctx.session.get
          let reads = 0, nested = 0, timeout = false
          const notify = async () => {
            const active = h.goals.get(sessionID)!
            const session = h.sessions.get(sessionID)!
            session.time = { idle: DateTime.makeUnsafe(active.updatedAt + 2) }
            await h.emitGoalChanged(sessionID, end === "clear" ? null : { ...active, status: "complete", updatedAt: active.updatedAt + 1 })
            Object.assign(h.ctx.session, {
              get: (input: Parameters<typeof get>[0]) => {
                if (input.sessionID !== sessionID) return get(input)
                reads++
                if (failure === "late replacement" && reads === 2) {
                  h.goals.set(sessionID, { ...active, id: "replacement" as typeof active.id })
                }
                if (failure === "transient then idle" && reads === 2) {
                  session.time = { busy: DateTime.makeUnsafe(active.updatedAt + 2) }
                  return get(input).pipe(Effect.tap(() => Effect.promise(async () => {
                    session.time = { idle: DateTime.makeUnsafe(active.updatedAt + 3) }
                    await idle(h, sessionID)
                  })))
                }
                if (failure === "reentrant") {
                  if (reads > 3) return get(input)
                  return get(input).pipe(Effect.tap(() => h.idleHooks[0]!({ sessionID, background: [] }).pipe(
                    Effect.tap(() => Effect.sync(() => { nested++ })),
                    Effect.timeoutOption(300),
                    Effect.tap(result => Effect.sync(() => { timeout ||= result._tag === "None" })),
                  )))
                }
                if (reads === 1 || failure === "persistent") {
                  if (failure === "stale") session.time = { idle: DateTime.makeUnsafe(active.updatedAt) }
                  if (failure === "replacement") h.goals.set(sessionID, { ...active, id: "replacement" as typeof active.id })
                  if (failure === "new pass") {
                    const doc = structuredClone(h.storageData.get(key)) as typeof paused
                    doc.runs.at(-1).id = "replacement"
                    doc.revision++
                    h.storageData.set(key, doc)
                  }
                  return Effect.fail(new Error("session read refused"))
                }
                return get(input)
              },
            })
            await idle(h, sessionID)
          }
          const { mission } = await resume(async () => { if (timing === "during") await notify() })
          if (timing === "after") await notify()
          const saved = await read(h, missionID)
          const expected = failure.startsWith("transient") || failure === "reentrant" ? "completed" : "running"
          assert.equal(timeout, false)
          if (failure === "reentrant") assert.ok(nested > 0)
          assert.deepEqual([saved.status, saved.runs.at(-1).status], [expected, expected])
          assert.equal(saved.runs.at(-1).id, failure === "new pass" ? "replacement" : paused.runs.at(-1).id)
          if (timing === "during") assert.equal(mission.revision, saved.revision)
          if (failure.endsWith("replacement")) assert.equal(h.goals.get(sessionID)?.id, "replacement")
          assert.ok(reads >= 1 && reads <= (failure === "transient then idle" ? 3 : 2))
        } finally { await h.dispose() }
      })
    }
  }
}

it("rechecks busy activity even after a duplicate idle already invalidated the goal read", async () => {
  let echo: ((sid: string) => Promise<void>) | undefined
  const h = await createMockPluginHarness({ skipStartupReconcile: true, beforeGoalRead: async sid => echo?.(sid) })
  try {
    const { sessionID, resume } = await tree(h)
    const get = h.ctx.session.get
    let reads = 0
    const { mission } = await resume(async () => {
      const active = h.goals.get(sessionID)!
      const session = h.sessions.get(sessionID)!
      await idle(h, sessionID)
      session.time = { busy: DateTime.makeUnsafe(active.updatedAt + 1) }
      await h.emitGoalChanged(sessionID, null)
      echo = async sid => {
        if (sid !== sessionID) return
        echo = undefined
        await idle(h, sid)
      }
      Object.assign(h.ctx.session, {
        get: (input: Parameters<typeof get>[0]) => get(input).pipe(Effect.tap(() => Effect.promise(async () => {
          if (input.sessionID !== sessionID || ++reads > 1) return
          session.time = { idle: DateTime.makeUnsafe(active.updatedAt + 2) }
          await idle(h, sessionID)
        }))),
      })
    })
    assert.equal(mission.status, "completed")
    assert.equal(reads, 2)
  } finally { await h.dispose() }
})

it("keeps an idle delivered concurrently with recording the clear", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const { sessionID, missionID, resume } = await tree(h)
    const get = h.ctx.session.get
    let delivery: Promise<void> | undefined
    const result = await resume(async () => {
      const active = h.goals.get(sessionID)!
      await h.emitGoalChanged(sessionID, null)
      Object.assign(h.ctx.session, {
        get: (input: Parameters<typeof get>[0]) => get(input).pipe(Effect.tap(() => Effect.sync(() => {
          if (input.sessionID !== sessionID || delivery) return
          h.sessions.get(sessionID)!.time = { idle: DateTime.makeUnsafe(active.updatedAt + 1) }
          delivery = idle(h, sessionID)
        }))),
      })
    })
    assert.ok(delivery)
    await delivery
    const saved = await read(h, missionID)
    assert.deepEqual([saved.status, saved.runs.at(-1).status], ["completed", "completed"])
    assert.equal(result.mission.runs.at(-1).id, saved.runs.at(-1).id)
  } finally { await h.dispose() }
})

it("does not clear a replacement goal arriving during deferred cleanup", async () => {
  let hook: ((sid: string) => void) | undefined
  const h = await createMockPluginHarness({ skipStartupReconcile: true, beforeGoalRead: async sid => hook?.(sid) })
  try {
    const { sessionID, resume } = await tree(h)
    let reads = 0
    const { mission } = await resume(async () => {
      const active = h.goals.get(sessionID)!
      h.goals.set(sessionID, { ...active, status: "paused", reason: "refused" })
      await idle(h, sessionID)
      hook = sid => {
        if (sid === sessionID && ++reads === 2) h.goals.set(sid, { ...active, id: "replacement" as typeof active.id })
      }
    })
    assert.equal(mission.status, "failed")
    assert.equal(h.goals.get(sessionID)?.id, "replacement")
    assert.ok(!h.commands.some(c => c.text === "clear"))
  } finally { await h.dispose() }
})

for (const change of ["pass", "session", "goal", "active", "background", "unavailable", "pass during read"]) {
  it(`discards pending completion after a change of ${change}`, async () => {
    let unavailable: string | undefined
    let duringRead: ((sid: string) => void) | undefined
    const h = await createMockPluginHarness({
      skipStartupReconcile: true, failGoalRead: sid => unavailable === sid, beforeGoalRead: async sid => duringRead?.(sid),
    })
    try {
      const { missionID, sessionID, key, resume } = await tree(h)
      await resume(async () => {
        const goal = h.goals.get(sessionID)!
        await h.emitGoalChanged(sessionID, { ...goal, status: "complete" })
        if (change === "background") {
          await Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [{}] }))
          return
        }
        await idle(h, sessionID)
        if (change === "unavailable") { unavailable = sessionID; return }
        if (change === "goal") h.goals.set(sessionID, { ...goal, id: "replacement" as typeof goal.id, status: "complete" })
        else if (change === "active") h.goals.set(sessionID, goal)
        else {
          const doc = await read(h, missionID)
          if (change === "session") doc.sessionID = "ses_other"
          else doc.runs.at(-1).id = "run_other"
          const replace = () => h.storageData.set(key, { ...doc, revision: doc.revision + 1 })
          if (change === "pass during read") duringRead = sid => {
            if (sid !== sessionID) return
            duringRead = undefined
            replace()
          }
          else replace()
        }
      })
      const current = await read(h, missionID)
      assert.deepEqual([current.status, current.runs.at(-1).status], ["running", "running"])
      if (change !== "background") assert.equal(current.goal.status, "active")
      assert.ok(!h.commands.some(c => c.text === "clear"))
    } finally { await h.dispose() }
  })
}

it("preserves the next launch and lets explicit reports settle before idle cleanup", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const { missionID, sessionID, resume } = await tree(h, 2)
    const { mission } = await resume(async () => {
      h.goals.set(sessionID, { ...h.goals.get(sessionID)!, status: "complete" })
      await idle(h, sessionID)
      await h.callTool("mission_report", { outcome: "failed", summary: "Explicit outcome" }, sessionID)
    })
    assert.equal(mission.status, "idle")
    assert.equal(mission.runs.at(-1).status, "failed")
    assert.equal((await read(h, missionID)).summary, "Explicit outcome")
    assert.equal(h.automations.size, 1)
  } finally { await h.dispose() }
})

it("closes a scheduled child and updates the root link before the tree receipt", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", brief)
    const child = await h.callRpc("create", { ...brief, parentID: root.id, schedules: [daily] })
    await h.callTool("codenomad_mission_tick", { missionID: child.id, scheduleID: daily.id }, child.sessionID)
    const grand = await h.callRpc("create", { ...brief, parentID: child.id })
    await h.callRpc("control", { missionID: root.id, action: "pause", graceful: true })
    const command = h.ctx.session.command
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => command(input).pipe(Effect.tap(() => Effect.promise(async () => {
        if (input.text !== "resume" || input.sessionID !== grand.sessionID) return
        h.goals.set(child.sessionID, null)
        await idle(h, child.sessionID)
      }))),
    })
    const { mission } = await h.callRpc("control", { missionID: root.id, action: "resume", compact: true })
    assert.equal(mission.nodes[0].status, "completed")
    assert.equal(mission.revision, (await read(h, root.id)).revision)
    const current = await read(h, child.id)
    assert.equal(current.status, "idle")
    assert.equal(current.runs.at(-1).status, "completed")
    assert.equal(current.goal.goalID, undefined)
    assert.equal(h.automations.size, 1)
  } finally { await h.dispose() }
})
