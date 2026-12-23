import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { Effect } from "effect"
import { MISSION_GOAL_RESTART_REASON } from "./runtime"
import { MISSION_MAX_REPORTS, missionDocKey, missionMigratedKey, projectTokenFor } from "./schema"
import { waitUntil, type MockHarness } from "./test-harness"
import { beforeReturn, brief, daily, done, finish, idle, pair, read, wait } from "./test-coordination"

for (const phase of ["command", "first read", "retry", "after read", "report replay", "unseen replay"]) {
  for (const earlier of ["creation", "same millisecond", "different text", "before dispatch", "progress", "other boot"]) {
    it(`checks competing creations across subscribers (${phase}, ${earlier})`, async () => {
      let release!: () => void, releasePeer!: () => void, reads = 0, originalID = "", report: () => Promise<unknown>
      const replay = phase.endsWith("replay")
      const delayedPeer = phase === "retry" || phase === "unseen replay"
      const gate = new Promise<void>(resolve => { release = resolve })
      const peerGate = new Promise<void>(resolve => { releasePeer = resolve })
      const received: string[] = []
      const drain = async () => {
        release()
        await waitUntil(() => received.length === 3)
        await setImmediate()
      }
      await pair(async (a, spawn, now) => {
        const sid = "ses_adopted"
        let peerCommands: MockHarness["commands"] = []
        a.sessions.set(sid, { id: sid, projectID: "prj_demo", title: "Existing" })
        report = () => finish(a, sid)
        const { command } = a.ctx.session
        Object.assign(a.ctx.session, {
          command: (i: Parameters<typeof command>[0]) => i.text === "clear" ? command(i)
            : command(i).pipe(Effect.tap(() => Effect.promise(async () => {
              const initial = a.goals.get(sid)!
              originalID = initial.id
              await a.emitGoalChanged(sid, { ...initial,
                objective: earlier === "different text" ? "Independent" : initial.objective,
                updatedAt: earlier === "before dispatch" ? 1 : initial.updatedAt,
                rounds: earlier === "progress" ? 1 : 0,
                boot: earlier === "other boot" ? "other" : initial.boot,
              })
              const b = await spawn({ beforeGoalEvent: async goal => {
                if (delayedPeer) await peerGate
                received.push(`peer:${goal?.id}`)
              } })
              peerCommands = b.commands
              const second = { ...initial, id: "second", updatedAt: earlier === "same millisecond" ? initial.updatedAt : now() }
              await Promise.all([a.emitGoalChanged(sid, second), b.emitGoalChanged(sid, second)])
              if (!delayedPeer) await waitUntil(() => received.length === 1)
              if (phase === "command") await drain()
            }))),
        })
        const m = await a.callRpc("create", { ...brief, sessionID: sid, start: true })
        if (phase === "after read") await drain()
        assert.deepEqual(received, ["peer:second", `owner:${originalID}`, "owner:second"])
        const replaced = earlier === "creation" || earlier === "same millisecond"
        if (!replay) {
          const live = a.goals.get(sid)!
          assert.equal(live.id, "second")
          await a.emitGoalChanged(sid, live)
          await finish(a, sid)
        }
        assert.equal(a.goals.get(sid)?.id, replaced ? "second" : undefined)
        assert.equal([...a.commands, ...peerCommands].filter(c => c.text === "clear").length, Number(!replaced))
        if (replaced) {
          const saved = await read(a, m.id)
          assert.ok(!saved.goal?.issued && !saved.goal?.armingID && !saved.goal?.creation && !saved.pendingGoalClear)
        }
      }, {
        beforeGoalRead: async () => {
          reads++
          if (replay && reads === 2) await report()
          const cleanup = replay && reads === (delayedPeer ? 4 : 3)
          if (delayedPeer && (cleanup || (phase === "retry" && reads === 3))) {
            releasePeer()
            await waitUntil(() => received.length === 1)
          }
          if (cleanup || (phase === "first read" && reads === 2) || (phase === "retry" && reads === 3)) await drain()
        },
        failGoalRead: () => delayedPeer && (reads === 2 || (replay && reads === 3)),
        beforeGoalEvent: async goal => { await gate; received.push(`owner:${goal?.id}`) },
      }).finally(() => { releasePeer(); release() })
    })
  }
}

for (const mode of ["FIFO", "late subscriber", "replacement", "progress only"]) {
  it(`keeps creation across subscribers during the first goal read (${mode})`, async () => {
    let release!: () => void, readback: (() => Promise<void>) | undefined
    const gate = new Promise<void>(resolve => { release = resolve })
    const received: string[] = []
    await pair(async (a, spawn, now) => {
      const sid = "ses_adopted"
      a.sessions.set(sid, { id: sid, projectID: "prj_demo", title: "Existing" })
      const { command } = a.ctx.session
      Object.assign(a.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => i.text === "clear" ? command(i)
          : command(i).pipe(Effect.tap(() => Effect.promise(async () => {
            const initial = a.goals.get(sid)!
            if (mode !== "progress only") await a.emitGoalChanged(sid, initial)
            readback = async () => {
              readback = undefined
              // A new subscription has no backlog. Both streams see the
              // progress write; the original stream still drains in FIFO order.
              const b = await spawn({ beforeGoalEvent: async goal => { received.push(`peer:${goal?.rounds}`) } })
              const progress = { ...initial, rounds: 1, updatedAt: now() }
              await Promise.all([a.emitGoalChanged(sid, progress), b.emitGoalChanged(sid, progress)])
              await waitUntil(() => received.includes("peer:1"))
              release()
              await waitUntil(() => received.includes("owner:1"))
              await setImmediate()
            }
          }))),
      })
      const m = await a.callRpc("create", { ...brief, sessionID: sid, start: true })
      assert.deepEqual(received.filter(r => r.startsWith("owner:")), mode === "progress only" ? ["owner:1"] : ["owner:0", "owner:1"])
      assert.equal(received[0], mode === "FIFO" ? "owner:0" : "peer:1")
      const live = a.goals.get(sid)!
      assert.equal((await read(a, m.id)).goal.activatedAt, live.updatedAt)
      const expected = mode === "replacement" ? { ...live, id: "manual", updatedAt: now() } : live
      a.goals.set(sid, expected)
      await finish(a, sid)
      const owned = mode === "FIFO" || mode === "late subscriber"
      assert.deepEqual(a.goals.get(sid), owned ? null : expected)
      assert.equal(a.commands.filter(c => c.text === "clear").length, Number(owned))
    }, {
      beforeGoalRead: async () => { await readback?.() },
      beforeGoalEvent: async goal => {
        if (mode !== "FIFO") await gate
        received.push(`owner:${goal?.rounds}`)
      },
    }).finally(release)
  })
}

it("returns reentrant idle and sibling reports to the other plugin while resuming exactly once", () => pair(async (a, spawn) => {
  const p = await a.callRpc("create", brief)
  const c = await a.callRpc("create", { ...brief, parentID: p.id })
  const d = await a.callRpc("create", { ...brief, parentID: p.id })
  const b = await spawn()
  await a.callTool("mission_report", wait, p.sessionID)
  const command = a.ctx.session.command
  let second
  Object.assign(a.ctx.session, {
    command: (i: Parameters<typeof command>[0]) => i.text !== "resume" ? command(i) : Effect.promise(async () => {
      await idle(b, p.sessionID)
      second = (await finish(b, d.sessionID)).notifiedParent
    }).pipe(Effect.andThen(command(i))),
  })
  const first = await finish(a, c.sessionID)
  assert.deepEqual([first.notifiedParent, second], [true, false])
  assert.equal([...a.commands, ...b.commands].filter(i => i.text === "resume").length, 1)
  assert.deepEqual((await read(b, p.id)).nodes.map((n: { status: string }) => n.status), ["completed", "completed"])
}))

for (const scheduled of [false, true]) for (const timing of ["during", "after", "lost readback"]) {
  it(`queues one wake before activation (${timing}, scheduled: ${scheduled})`, async () => {
    let missing = false
    await pair(async (a, spawn, now) => {
      const p = await a.callRpc("create", { ...brief, start: true, schedules: scheduled ? [daily] : [] })
      const c = await a.callRpc("create", { ...brief, parentID: p.id })
      const d = await a.callRpc("create", { ...brief, parentID: p.id })
      const b = await spawn({ deferGoalCommand: true })
      const sid = p.sessionID
      await a.callTool("mission_report", wait, sid)
      const paused = a.goals.get(sid)!
      const command = a.ctx.session.command
      let attempts = 0, second
      Object.assign(a.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => i.text !== "resume" ? command(i) : Effect.promise(async () => {
          if (++attempts === 1 && timing === "during") second = await finish(b, d.sessionID)
          missing = timing === "lost readback"
        }),
      })
      const first = await finish(a, c.sessionID)
      second ??= await finish(b, d.sessionID)
      assert.equal(attempts + b.commands.filter(i => i.text === "resume").length, 1)
      assert.deepEqual([first.notifiedParent, second.notifiedParent], [true, false])
      assert.equal((await read(a, p.id)).goal.status, "paused")
      assert.deepEqual((await read(a, p.id)).nodes.map((n: { status: string }) => n.status), ["completed", "completed"])
      await b.emitGoalChanged(sid, { ...paused, status: "active", reason: undefined, updatedAt: now() })
      const active = await read(b, p.id)
      assert.equal(active.goal.status, "active")
      assert.equal(active.goal.childWait, undefined)
      assert.equal(active.goal.childResult, d.id)
    }, { failGoalRead: () => { const once = missing; missing = false; return once } })
  })
}

for (const restart of [false, true]) {
  it(`retries a queued wake only in a new daemon (restart: ${restart})`, () => pair(async (a, spawn) => {
    const p = await a.callRpc("create", brief)
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    const sid = p.sessionID
    await a.callTool("mission_report", wait, sid)
    const command = a.ctx.session.command
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.text === "resume" ? Effect.void : command(i),
    })
    assert.equal((await finish(a, c.sessionID)).notifiedParent, true)
    if (restart) {
      const key = missionDocKey(projectTokenFor(p.projectID, p.projectCanonical), p.id)
      const stored = await read(a, p.id)
      stored.goal.childWait.queuedIn = "previous-daemon"
      a.storageData.set(key, stored)
    }
    let reads = 0
    const b = await spawn({ skipStartupReconcile: false, beforeGoalRead: async id => { if (id === sid) reads++ } })
    await waitUntil(() => reads >= 2)
    await idle(b, sid)
    if (restart) await waitUntil(() => b.commands.some(i => i.text === "resume"))
    assert.equal(b.commands.filter(i => i.text === "resume").length, restart ? 1 : 0)
    assert.equal(b.goals.get(sid)?.status, restart ? "active" : "paused")
    assert.equal((await read(b, p.id)).runs[0].id, p.runs[0].id)
  }))
}

for (const mode of ["active", "queued", "refused", "offline"]) {
  it(`returns and publishes the replayed final report during wake (${mode})`, async () => {
    let offline = false
    await pair(async (a, spawn) => {
      const root = await a.callRpc("create", brief)
      const p = await a.callRpc("create", { ...brief, parentID: root.id, start: true, schedules: [daily] })
      const c = await a.callRpc("create", { ...brief, parentID: p.id })
      const gate = (await read(a, root.id)).nodes[0].key
      await a.callTool("mission_task", { action: "create", key: "after", blockedBy: [gate] }, root.sessionID)
      const b = await spawn()
      const sid = p.sessionID
      const command = a.ctx.session.command
      Object.assign(a.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => {
          if (i.sessionID !== sid) return command(i)
          if (i.text === "pause") return command(i).pipe(Effect.tap(() => Effect.promise(() => finish(b, c.sessionID))))
          if (i.text !== "resume") return command(i)
          return Effect.promise(() => finish(b, sid)).pipe(
            Effect.andThen(mode === "refused" ? Effect.fail(new Error("refused")) : mode === "queued" ? Effect.void : command(i)),
            Effect.tap(() => Effect.sync(() => { offline = mode === "offline" })),
          )
        },
      })
      const reply = await a.callTool("mission_report", wait, sid)
      const actual = await read(b, p.id)
      const [link, next] = (await read(b, root.id)).nodes
      assert.equal(actual.runs[0].status, "completed")
      assert.deepEqual([reply.waitingForChildren, reply.mission.status, reply.mission.revision], [false, "idle", actual.revision])
      assert.deepEqual([link.status, link.summary, next.status], ["completed", done.summary, "ready"])
    }, { failGoalRead: () => { const once = offline; offline = false; return once } })
  })
}

for (const action of ["start", "pause"]) for (const count of [MISSION_MAX_REPORTS - 1, MISSION_MAX_REPORTS]) {
  it(`keeps the replayed parent link through ${count} task reports during ${action}`, () => pair(async (a, spawn) => {
    const root = await a.callRpc("create", brief)
    const m = await a.callRpc("create", { ...brief, parentID: root.id, start: action === "pause" })
    if (action === "pause") await a.callRpc("create", { ...brief, parentID: m.id })
    const sid = m.sessionID
    await a.callTool("mission_task", { action: "create", key: "w", status: "blocked" }, sid)
    const b = await spawn()
    const command = a.ctx.session.command
    // Identical summaries: only the outcome distinguishes the later publication.
    const blocked = { outcome: "blocked", summary: wait.summary }
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => command(i).pipe(Effect.tap(() => Effect.promise(async () => {
        await b.callTool("mission_report", blocked, sid)
        for (let j = 0; j < count; j++) await b.callTool("mission_report", { ...blocked, taskKey: "w", summary: `Check ${j}` }, sid)
      }))),
    })
    const reply = action === "start" ? await a.callRpc("control", { missionID: m.id, action })
      : await a.callTool("mission_report", wait, sid)
    const child = await read(b, m.id)
    assert.equal(reply.mission.revision, child.revision)
    assert.equal(child.reports.length, MISSION_MAX_REPORTS)
    const [link] = (await read(b, root.id)).nodes
    assert.deepEqual([link.status, link.summary], ["blocked", blocked.summary])
    assert.equal((await b.callTool("mission_report", wait, root.sessionID)).waitingForChildren, false)
    assert.equal(b.goals.get(root.sessionID)?.status, "active")
  }))
}

for (const action of ["move", "delete", "control"]) for (const state of ["open", "failed", "completed", "closed dependent"]) {
  it(`unlink: ${action} respects the child prerequisite and later key reuse (${state})`, () => pair(async (a, spawn) => {
    const p = await a.callRpc("create", brief)
    const c = await a.callRpc("create", { ...brief, parentID: p.id, start: true, schedules: [daily] })
    if (state === "open") await a.callRpc("create", { ...brief, parentID: c.id })
    const key = (await read(a, p.id)).nodes[0].key
    const b = await spawn()
    const task = (fields: object) => b.callTool("mission_task", { action: "create", ...fields }, p.sessionID)
    if (state === "completed" || state === "failed") await a.callTool("mission_report", { ...done, outcome: state }, c.sessionID)
    const expectedRevision = (await read(a, c.id)).revision
    await task({ key: "after", blockedBy: [key], ...(state === "closed dependent" && { status: "cancelled" }) })
    const before = structuredClone(a.storageData), rules = structuredClone(a.automations)
    const effects = () => [a.commands.length, a.interruptedSessions.length, a.removedSessions.length, a.deletedAutomations.length]
    const initial = effects()
    const remove = () => action === "move" ? a.callRpc("update", { missionID: c.id, expectedRevision, parentID: null })
      : a.callRpc(action, { missionID: c.id, expectedRevision, deleteSessions: true, ...(action === "control" && { action: "delete" }) })
    if (state === "open" || state === "failed") {
      await assert.rejects(remove(), /dependency/)
      assert.deepEqual(effects(), initial)
      assert.deepEqual(a.storageData, before)
      assert.deepEqual(a.automations, rules)
      return
    }
    await remove()
    await task({ key })
    const parent = await read(b, p.id)
    assert.deepEqual(parent.nodes.map((n: { key: string }) => n.key), ["after", key])
    assert.deepEqual(parent.nodes[0].blockedBy, [])
    assert.equal(parent.nodes[0].status, state === "completed" ? "ready" : "cancelled")
  }))
}

it("unlink: rechecks a prerequisite added while deletion drains a descendant", () => pair(async (a, spawn) => {
  const p = await a.callRpc("create", brief)
  const c = await a.callRpc("create", { ...brief, parentID: p.id })
  const leaf = await a.callRpc("create", { ...brief, parentID: c.id, schedules: [daily] })
  const key = (await read(a, p.id)).nodes[0].key
  const b = await spawn()
  const api = a.ctx.experimental.automation, { create } = api
  let release!: () => void, entered!: () => void
  const pending = new Promise<void>(resolve => { release = resolve })
  const ready = new Promise<void>(resolve => { entered = resolve })
  Object.assign(api, { create: (input: Parameters<typeof create>[0]) =>
    create(input).pipe(Effect.tap(() => Effect.promise(() => { entered(); return pending }))) })
  const edit = a.callRpc("update", { missionID: leaf.id, schedules: [{ ...daily, name: "Changed" }] })
  await ready
  const removal = a.callRpc("delete", { missionID: c.id, deleteSessions: true })
  try {
    await setImmediate()
    await b.callTool("mission_task", { action: "create", key: "after", blockedBy: [key] }, p.sessionID)
  } finally { release() }
  await edit
  await assert.rejects(removal, /dependency/)
  assert.deepEqual(a.removedSessions, [])
  assert.deepEqual(a.interruptedSessions, [])
  assert.equal((await read(a, leaf.id)).schedules[0].name, "Changed")
  assert.equal(a.automations.size, 1)
  assert.deepEqual((await read(a, p.id)).nodes[1].blockedBy, [key])
}))

for (const completed of [false, true]) {
  it(`unlink: protects a new dependency and preserves concurrent edits on a peer (completed: ${completed})`, () => pair(async (a, spawn) => {
    const p = await a.callRpc("create", brief)
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    if (completed) await finish(a, c.sessionID)
    const key = (await read(a, p.id)).nodes[0].key
    const b = await spawn()
    const task = (fields: Record<string, unknown>) => b.callTool("mission_task", fields, p.sessionID)
    await task({ action: "create", key: "other" })
    await task({ action: "create", key: "after", blockedBy: completed ? [key] : [] })
    const { interrupt } = a.ctx.session
    let raced = false, refused = false
    Object.assign(a.ctx.session, { interrupt: (input: Parameters<typeof interrupt>[0]) =>
      interrupt(input).pipe(Effect.tap(() => Effect.promise(async () => {
        if (input.sessionID !== c.sessionID) return
        refused = await task({ action: "create", key: "late", blockedBy: [key] }).then(() => false, () => true)
        await task({ action: "update", key: "after", title: "Concurrent", blockedBy: completed ? [key, "other"] : ["other"] })
        raced = true
      }))) })
    await a.callRpc("delete", { missionID: c.id, deleteSessions: false })
    assert.ok(raced && refused)
    const parent = await read(a, p.id)
    assert.deepEqual(parent.nodes.map((n: { key: string }) => n.key), ["other", "after"])
    assert.deepEqual(parent.nodes[1].blockedBy, ["other"])
    assert.equal(parent.nodes[1].title, "Concurrent")
    assert.equal(parent.nodes[1].status, "pending")
    await task({ action: "create", key })
    await b.callTool("mission_report", { ...done, taskKey: "other" }, p.sessionID)
    assert.equal((await read(a, p.id)).nodes[1].status, "ready")
  }))
}

for (const autoReport of [false, true]) {
  it(`keeps a blocked report received during Start (autoReport: ${autoReport})`, () => pair(async (a, spawn) => {
    const root = await a.callRpc("create", brief)
    const c = await a.callRpc("create", { ...brief, parentID: root.id, start: false, schedules: [daily], autoReport })
    const b = await spawn()
    const command = a.ctx.session.command
    const blocked = { outcome: "blocked", summary: "Need input" }
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => command(i).pipe(
        Effect.tap(() => Effect.promise(() => b.callTool("mission_report", blocked, c.sessionID)))),
    })
    const { mission } = await a.callRpc("control", { missionID: c.id, action: "start" })
    assert.equal(mission.summary, blocked.summary)
    assert.equal(mission.revision, (await read(b, c.id)).revision)
    const [link] = (await read(b, root.id)).nodes
    assert.deepEqual([link.status, link.summary], ["blocked", autoReport ? blocked.summary : undefined])
    if (!autoReport) assert.ok(![...a.prompts, ...b.prompts].some(p => p.sessionID === root.sessionID && p.text.includes(blocked.summary)))
    assert.equal((await a.callTool("mission_report", wait, root.sessionID)).waitingForChildren, false)
    assert.equal(a.goals.get(root.sessionID)?.status, "active")
  }))
}

it("drains the pending pause before a peer stops and restarts the tree", () => pair(async (a, spawn) => {
  const p = await a.callRpc("create", brief)
  await a.callRpc("create", { ...brief, parentID: p.id })
  const b = await spawn()
  let restart!: Promise<unknown>
  const command = a.ctx.session.command
  Object.assign(a.ctx.session, {
    command: (i: Parameters<typeof command>[0]) => i.text !== "pause" ? command(i) : Effect.promise(async () => {
      const control = (action: string) => b.callRpc("control", { missionID: p.id, action })
      restart = control("stop").then(() => control("start"))
      await setImmediate()
    }).pipe(Effect.andThen(command(i))),
  })
  await a.callTool("mission_report", wait, p.sessionID)
  await restart
  const stored = await read(b, p.id)
  assert.notEqual(stored.runs.at(-1).id, p.runs[0].id)
  assert.equal(a.goals.get(p.sessionID)?.status, "active")
}))

it("accepts independent results but keeps the worker reserved until the other plugin finishes Stop", () => pair(async (a, spawn) => {
  const old = await a.callRpc("create", brief)
  const next = await a.callRpc("create", brief)
  const worker = "ses_worker"
  a.sessions.set(worker, { id: worker, projectID: old.projectID, title: "Worker" })
  await a.callTool("mission_task", { action: "create", key: "old", status: "running", sessionID: worker }, old.sessionID)
  const child = await a.callRpc("create", { ...brief, parentID: next.id })
  const gate = (await read(a, next.id)).nodes[0].key
  await a.callTool("mission_task", { action: "create", key: "new", sessionID: worker, blockedBy: [gate] }, next.sessionID)
  const b = await spawn()
  const dispatch = () => b.callTool("mission_task", { action: "update", key: "new", status: "running" }, next.sessionID)
  const interrupt = a.ctx.session.interrupt
  let admitted
  Object.assign(a.ctx.session, {
    interrupt: (i: Parameters<typeof interrupt>[0]) => i.sessionID !== worker ? interrupt(i) : Effect.promise(async () => {
      await finish(b, child.sessionID)
      admitted = await dispatch().then(() => true, () => false)
    }).pipe(Effect.andThen(interrupt(i))),
  })
  await a.callRpc("control", { missionID: old.id, action: "stop" })
  assert.equal(admitted, false)
  assert.equal((await read(b, next.id)).nodes[1].status, "ready")
  await dispatch()
}))

for (const state of ["paused", "finished"]) {
  it(`checks coordinator ownership after a delayed migration of a ${state} Mission`, async () => {
    const projectID = "prj_demo", projectCanonical = "/repo/demo", sid = "ses_adopted", id = "msn_old"
    const token = projectTokenFor(projectID, projectCanonical)
    const key = `codenomad-missions/documents-v1/project/${token}/missions/${id}`
    let reads = 0
    await pair(async (a, spawn) => {
      a.sessions.set(sid, { id: sid, projectID, title: "Existing" })
      const p = await a.callRpc("create", { ...brief, sessionID: sid })
      const c = await a.callRpc("create", { ...brief, parentID: p.id })
      assert.equal((await a.callTool("mission_report", wait, sid)).waitingForChildren, true)
      const b = await spawn()
      assert.equal((await read(b, id)).sessionID, sid)
      const report = await finish(b, c.sessionID)
      assert.equal((await read(b, p.id)).nodes[0].status, "completed")
      assert.equal(report.notifiedParent, state === "finished")
      assert.equal(b.goals.get(sid)?.status, state === "finished" ? "active" : "paused")
    }, {
      storageData: new Map([[key, { id, projectID, projectCanonical, state, configuration: {
        ...brief, coordinatorSessionID: sid,
        launch: { timing: { kind: "cron", expression: "0 9 * * *", zone: "UTC" }, ends: { maxLaunches: 1 } },
      } }]]),
      failStorageGet: k => k === missionMigratedKey(token) && ++reads === 1,
    })
  })
}

it("keeps the earlier child free to report while Stop waits for its parent's pause", () => pair(async (a, spawn) => {
  const [c, p] = [await a.callRpc("create", brief), await a.callRpc("create", brief)].sort((x, y) => x.id.localeCompare(y.id))
  await a.callRpc("update", { missionID: c.id, parentID: p.id })
  const b = await spawn()
  let stop!: Promise<unknown>, returned = false
  const command = a.ctx.session.command
  Object.assign(a.ctx.session, {
    command: (i: Parameters<typeof command>[0]) => i.text !== "pause" ? command(i) : Effect.promise(async () => {
      stop = b.callRpc("control", { missionID: p.id, action: "stop" })
      await setImmediate()
      returned = await beforeReturn(finish(b, c.sessionID))
    }).pipe(Effect.andThen(command(i))),
  })
  await a.callTool("mission_report", wait, p.sessionID)
  await stop
  assert.equal(returned, true)
  assert.equal((await read(b, p.id)).status, "stopped")
  assert.equal((await read(b, c.id)).status, "completed")
}))

for (const transient of [false, true]) it(`reconciles an independent root during a peer pause (retry: ${transient})`, () => pair(async (a, spawn, now) => {
  const roots = [await a.callRpc("create", brief), await a.callRpc("create", brief)].sort((x, y) => x.id.localeCompare(y.id))
  const [p, other] = roots
  await a.callRpc("create", { ...brief, parentID: p.id })
  a.goals.set(other.sessionID, { ...a.goals.get(other.sessionID)!, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() })
  let resumed = false
  const command = a.ctx.session.command
  Object.assign(a.ctx.session, {
    command: (i: Parameters<typeof command>[0]) => i.text !== "pause" ? command(i) : Effect.promise(async () => {
      let reads = 0
      const b = await spawn({
        skipStartupReconcile: false, reconcileRetryDelayMs: 1,
        failGoalRead: id => transient && id === other.sessionID && ++reads === 1,
      })
      await waitUntil(() => b.commands.some(cmd => cmd.sessionID === other.sessionID && cmd.text === "resume"), 500)
        .then(() => { resumed = true }, () => {})
    }).pipe(Effect.andThen(command(i))),
  })
  await a.callTool("mission_report", wait, p.sessionID)
  assert.equal(resumed, true)
}))
