import assert from "node:assert/strict"
import { it } from "node:test"
import { DateTime, Effect } from "effect"
import { missionDocKey, projectTokenFor } from "./schema"
import { createMockPluginHarness, type MockHarness } from "./test-harness"

const brief = { title: "Verify", objective: "Finish the pass" }
const daily = { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 hour" } }
const conflict = { data: { code: "conflict" } }
const idle = (h: MockHarness, sessionID: string) => Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
const read = async (h: MockHarness, missionID: string) => (await h.callRpc("document", { missionID })).mission
const control = async (h: MockHarness, missionID: string, action: string, graceful = false) =>
  h.callRpc("control", { missionID, action, graceful, expectedRevision: (await read(h, missionID)).revision })

async function lastPass(h: MockHarness, parentID?: string) {
  const m = await h.callRpc("create", { ...brief, parentID, schedules: [daily] })
  const key = missionDocKey(projectTokenFor(m.projectID, m.projectCanonical), m.id)
  h.storageData.set(key, { ...m, launchLimit: 1 })
  await h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: daily.id }, m.sessionID)
  return read(h, m.id)
}

async function complete(h: MockHarness, sessionID: string) {
  await h.emitGoalChanged(sessionID, { ...h.goals.get(sessionID)!, status: "complete" })
  await idle(h, sessionID)
}

for (const action of ["stop", "pause", "graceful"]) {
  it(`settles an untouched child during refused parent ${action}`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", brief)
      const child = await lastPass(h, root.id)
      const command = h.ctx.session.command
      Object.assign(h.ctx.session, {
        command: (input: Parameters<typeof command>[0]) => input.sessionID === root.sessionID
          ? Effect.promise(() => complete(h, child.sessionID)).pipe(Effect.andThen(Effect.fail(new Error("refused"))))
          : command(input),
      })
      await assert.rejects(control(h, root.id, action === "stop" ? "stop" : "pause", action === "graceful"), conflict)
      const saved = await read(h, child.id)
      assert.deepEqual([saved.status, saved.runs.at(-1).status, saved.goal.status], ["completed", "completed", "complete"])
      const parent = await read(h, root.id)
      assert.deepEqual([parent.status, parent.nodes[0].status], ["running", "completed"])
      assert.equal(h.automations.size, 0)
      assert.deepEqual(h.interruptedSessions, [])
    } finally { await h.dispose() }
  })

  it(`preserves the explicit child outcome over idle when parent ${action} fails`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", brief)
      const child = await lastPass(h, root.id)
      const command = h.ctx.session.command
      Object.assign(h.ctx.session, {
        command: (input: Parameters<typeof command>[0]) => input.sessionID === root.sessionID
          ? Effect.promise(async () => {
            await complete(h, child.sessionID)
            await h.callTool("mission_report", { outcome: "failed", summary: "Explicit" }, child.sessionID)
          }).pipe(Effect.andThen(Effect.fail(new Error("refused"))))
          : command(input),
      })
      await assert.rejects(control(h, root.id, action === "stop" ? "stop" : "pause", action === "graceful"), conflict)
      const saved = await read(h, child.id)
      assert.deepEqual([saved.status, saved.summary, saved.reports.length], ["failed", "Explicit", 1])
      assert.equal((await read(h, root.id)).nodes[0].status, "failed")
    } finally { await h.dispose() }
  })
}

for (const action of ["stop", "pause"]) {
  it(`never treats the intervention's own ${action} as a pass outcome after a lost reply`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const m = await lastPass(h)
      const command = h.ctx.session.command
      Object.assign(h.ctx.session, {
        command: (input: Parameters<typeof command>[0]) => command(input).pipe(
          Effect.tap(() => Effect.promise(async () => {
            await h.emitGoalChanged(m.sessionID, h.goals.get(m.sessionID) ?? null)
            await idle(h, m.sessionID)
          })),
          Effect.andThen(Effect.fail(new Error("lost reply"))),
        ),
      })
      await assert.rejects(control(h, m.id, action), conflict)
      const saved = await read(h, m.id)
      assert.deepEqual([saved.status, saved.runs.at(-1).status], ["running", "running"])
      assert.equal(h.commands.length, 2)
    } finally { await h.dispose() }
  })
}

for (const graceful of [false, true]) {
  for (const refused of [false, true]) {
    it(`uses the newly armed goal despite its early active event (graceful: ${graceful}, child refusal: ${refused})`, async () => {
      const h = await createMockPluginHarness({ skipStartupReconcile: true })
      try {
        const m = await lastPass(h)
        const child = await h.callRpc("create", { ...brief, parentID: m.id })
        h.goals.set(m.sessionID, null)
        await control(h, m.id, "pause", graceful)
        const command = h.ctx.session.command
        let fresh: string | undefined
        Object.assign(h.ctx.session, {
          command: (input: Parameters<typeof command>[0]) => {
            if (input.sessionID === m.sessionID) return command(input).pipe(Effect.tap(() => Effect.promise(async () => {
              const goal = h.goals.get(m.sessionID)!
              fresh = goal.id
              await h.emitGoalChanged(m.sessionID, goal)
            })))
            return Effect.promise(() => complete(h, m.sessionID)).pipe(
              Effect.andThen(refused ? Effect.fail(new Error("refused")) : command(input)),
            )
          },
        })
        const result = control(h, m.id, "resume")
        if (refused) await assert.rejects(result, conflict)
        else await result
        const saved = await read(h, m.id)
        assert.ok(fresh && fresh !== m.goal.goalID)
        assert.deepEqual([saved.status, saved.runs.at(-1).status], ["completed", "completed"])
        assert.deepEqual([saved.goal.goalID, saved.goal.status], [fresh, "complete"])
        if (!refused) assert.equal((await result).mission.revision, saved.revision)
        assert.equal((await read(h, child.id)).status, refused ? "paused" : "running")
      } finally { await h.dispose() }
    })
  }
}

it("gives a coordinator report received during a deferred goal read priority over idle", async () => {
  let hook: ((sid: string) => Promise<void>) | undefined
  const h = await createMockPluginHarness({ skipStartupReconcile: true, beforeGoalRead: async sid => hook?.(sid) })
  try {
    const m = await lastPass(h)
    const child = await h.callRpc("create", { ...brief, parentID: m.id })
    await control(h, m.id, "pause", true)
    const command = h.ctx.session.command
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => command(input).pipe(Effect.tap(() => Effect.promise(async () => {
        if (input.sessionID !== child.sessionID) return
        await complete(h, m.sessionID)
        hook = async sid => {
          if (sid !== m.sessionID) return
          hook = undefined
          await h.callTool("mission_report", { outcome: "failed", summary: "Explicit" }, sid)
        }
      }))),
    })
    const { mission } = await control(h, m.id, "resume")
    assert.equal(mission.reports.length, 1)
    assert.deepEqual([mission.status, mission.runs.at(-1).status, mission.summary], ["failed", "failed", "Explicit"])
  } finally { await h.dispose() }
})

it("drains signals from a report notification and another signal before returning a refused Stop", async () => {
  let hook: ((sid: string) => Promise<void>) | undefined
  const h = await createMockPluginHarness({ skipStartupReconcile: true, beforeGoalRead: async sid => hook?.(sid) })
  try {
    const root = await h.callRpc("create", brief)
    const first = await lastPass(h, root.id)
    const second = await lastPass(h, root.id)
    const worker = "ses_worker"
    await h.callTool("mission_task", { action: "create", key: "work", sessionID: worker, status: "running" }, first.sessionID)
    const { command, prompt } = h.ctx.session
    const before = h.prompts.length
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => input.sessionID === root.sessionID
        ? Effect.promise(() => h.callTool("mission_report", { outcome: "completed", summary: "Done" }, worker))
          .pipe(Effect.andThen(Effect.fail(new Error("refused"))))
        : command(input),
      prompt: (input: Parameters<typeof prompt>[0]) => prompt(input).pipe(Effect.tap(() => Effect.promise(async () => {
        if (input.sessionID !== first.sessionID) return
        await complete(h, first.sessionID)
        hook = async sid => {
          if (sid !== first.sessionID) return
          hook = undefined
          await complete(h, second.sessionID)
        }
      }))),
    })
    await assert.rejects(control(h, root.id, "stop"), conflict)
    assert.equal(h.prompts.length - before, 1)
    const parent = await read(h, root.id)
    assert.deepEqual(parent.nodes.map((n: { status: string }) => n.status), ["completed", "completed"])
    assert.equal((await read(h, first.id)).nodes[0].status, "completed")
    assert.equal((await read(h, second.id)).runs.at(-1).status, "completed")
  } finally { await h.dispose() }
})

it("settles the still-running child after partial Stop and preserves the parent's pending interruption", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", brief)
    const child = await lastPass(h, root.id)
    const command = h.ctx.session.command
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => input.sessionID === child.sessionID
        ? Effect.promise(() => complete(h, child.sessionID)).pipe(Effect.andThen(Effect.fail(new Error("refused"))))
        : command(input),
    })
    await assert.rejects(control(h, root.id, "stop"), conflict)
    const parent = await read(h, root.id)
    assert.equal(parent.status, "paused")
    assert.equal(parent.nodes[0].status, "completed")
    assert.equal((await read(h, child.id)).status, "completed")
    assert.equal((await control(h, root.id, "stop")).mission.status, "stopped")
    assert.deepEqual(h.interruptedSessions, [root.sessionID])
  } finally { await h.dispose() }
})

for (const previous of ["cleared", "completed before pause", "completed during pause", "late old event", "idle only", "unchanged", "foreign"]) {
  it(`checks a rearmed goal that completes before the command returns (${previous})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", brief)
      const m = await lastPass(h, root.id)
      const old = { ...h.goals.get(m.sessionID)!, status: "complete" as const }
      if (previous !== "completed during pause") h.goals.set(m.sessionID, previous === "cleared" ? null : old)
      await control(h, m.id, "pause", true)
      if (previous === "completed during pause") h.goals.set(m.sessionID, old)
      const command = h.ctx.session.command
      Object.assign(h.ctx.session, {
        command: (input: Parameters<typeof command>[0]) => command(input).pipe(Effect.tap(() => Effect.promise(async () => {
          const fresh = h.goals.get(m.sessionID)!
          if (previous === "unchanged") h.goals.set(m.sessionID, { ...old, updatedAt: fresh.updatedAt })
          else if (previous === "idle only") {
            h.goals.set(m.sessionID, { ...fresh, status: "complete" })
            await idle(h, m.sessionID)
            return
          } else {
            if (previous === "foreign") h.goals.set(m.sessionID, { ...fresh, objective: "Different work" })
            await h.emitGoalChanged(m.sessionID, h.goals.get(m.sessionID)!)
          }
          await complete(h, m.sessionID)
          if (previous === "late old event") {
            const completed = h.goals.get(m.sessionID)!
            await h.emitGoalChanged(m.sessionID, old)
            h.goals.set(m.sessionID, completed)
          }
        }))),
      })
      const { mission } = await control(h, m.id, "resume")
      const expected = previous === "unchanged" || previous === "foreign" ? "running" : "completed"
      assert.deepEqual([mission.status, mission.runs.at(-1).status, (await read(h, root.id)).nodes[0].status],
        [expected, expected, expected])
      if (expected === "completed") {
        assert.equal(mission.goal.goalID, h.goals.get(m.sessionID)?.id)
        assert.notEqual(mission.goal.goalID, old.id)
        assert.equal(mission.goal.status, "complete")
      }
    } finally { await h.dispose() }
  })
}

for (const when of ["before dispatch", "during dispatch", "after dispatch"]) {
  it(`ignores an idle from the paused child while its resume is queued (${when})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", brief)
      const child = await lastPass(h, root.id)
      await control(h, root.id, "pause", true)
      const command = h.ctx.session.command
      const requests: string[] = []
      Object.assign(h.ctx.session, {
        command: (input: Parameters<typeof command>[0]) => {
          requests.push(input.text)
          if (input.text !== "resume") return command(input)
          const queued = input.sessionID === child.sessionID
          const effect = queued ? Effect.void : command(input)
          if (when === "after dispatch" || queued !== (when === "during dispatch")) return effect
          return effect.pipe(Effect.tap(() => Effect.promise(() => idle(h, child.sessionID))))
        },
      })
      await control(h, root.id, "resume")
      if (when === "after dispatch") await idle(h, child.sessionID)
      const saved = await read(h, child.id)
      assert.deepEqual([saved.status, saved.runs.at(-1).status, (await read(h, root.id)).nodes[0].status],
        ["running", "running", "running"])
      assert.deepEqual(requests, ["resume", "resume"])
      assert.equal(h.goals.get(child.sessionID)?.status, "paused")
      await h.emitGoalChanged(child.sessionID, {
        ...h.goals.get(child.sessionID)!, status: "active", updatedAt: saved.goal.armingAt + 1,
      })
      await complete(h, child.sessionID)
      assert.equal((await read(h, child.id)).status, "completed")
    } finally { await h.dispose() }
  })
}

for (const evidence of ["idle", "activity", "hook only", "no idle", "busy", "stale", "unrelated"]) {
  it(`distinguishes a provider failure from a refused clear (${evidence})`, async () => {
    const h = await createMockPluginHarness({ skipStartupReconcile: true })
    try {
      const root = await h.callRpc("create", brief)
      const m = await lastPass(h, root.id)
      const command = h.ctx.session.command
      let first = true
      Object.assign(h.ctx.session, {
        command: (input: Parameters<typeof command>[0]) => {
          if (!first || input.text !== "clear") return command(input)
          first = false
          return Effect.promise(async () => {
            const goal = h.goals.get(m.sessionID)!
            const at = Number(m.runs.at(-1).startedAt) + (evidence === "stale" ? -10 : 10)
            if (evidence !== "hook only" && evidence !== "no idle") {
              h.sessions.get(m.sessionID)!.time = evidence === "busy"
                ? { busy: DateTime.makeUnsafe(at) } : { idle: DateTime.makeUnsafe(at) }
            }
            await h.emitGoalChanged(m.sessionID, {
              ...goal, status: "paused", reason: "provider error",
              ...(evidence === "unrelated" ? { id: "replacement" as typeof goal.id } : {}),
            })
            if (evidence !== "activity" && evidence !== "no idle") await idle(h, m.sessionID)
          }).pipe(Effect.andThen(Effect.fail(new Error("refused"))))
        },
      })
      await assert.rejects(control(h, m.id, "stop"), conflict)
      const saved = await read(h, m.id)
      const expected = ["idle", "activity", "hook only"].includes(evidence) ? "failed" : "running"
      assert.deepEqual([saved.status, saved.runs.at(-1).status, (await read(h, root.id)).nodes[0].status],
        [expected, expected, expected])
      if (expected === "failed") assert.equal(saved.runs.at(-1).summary, "provider error")
      else assert.equal(h.goals.get(m.sessionID)?.status, "paused")
      assert.deepEqual(h.interruptedSessions, [])
    } finally { await h.dispose() }
  })
}

it("discards pre-dispatch idle even if the resumed goal completes before the next idle hook", async () => {
  const h = await createMockPluginHarness({ skipStartupReconcile: true })
  try {
    const root = await h.callRpc("create", brief)
    const child = await lastPass(h, root.id)
    await control(h, root.id, "pause", true)
    const command = h.ctx.session.command
    Object.assign(h.ctx.session, {
      command: (input: Parameters<typeof command>[0]) => command(input).pipe(Effect.tap(() => Effect.promise(async () => {
        if (input.sessionID === root.sessionID) await idle(h, child.sessionID)
        else await h.emitGoalChanged(child.sessionID, { ...h.goals.get(child.sessionID)!, status: "complete" })
      }))),
    })
    await control(h, root.id, "resume")
    assert.equal((await read(h, child.id)).status, "running")
    await idle(h, child.sessionID)
    assert.equal((await read(h, child.id)).status, "completed")
  } finally { await h.dispose() }
})
