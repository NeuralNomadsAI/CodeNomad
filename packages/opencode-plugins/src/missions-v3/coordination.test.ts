import assert from "node:assert/strict"
import { it } from "node:test"
import { setImmediate } from "node:timers/promises"
import { fileURLToPath } from "node:url"
import { DateTime, Effect } from "effect"
import { MISSION_GOAL_RESTART_REASON, MissionRuntimeV3 } from "./runtime"
import { withMissionLifecycleLock } from "./runtime-locks"
import { MISSION_MAX_REPORTS, missionDocKey, missionMigratedKey, projectTokenFor, type MissionDocV3 } from "./schema"
import { createMockPluginHarness, harnessStore, tickArgs, waitUntil, type MockHarness, type MockHarnessOptions } from "./test-harness"

// Another Location loads a fresh module graph in the same process, with the same native services.
async function loadPeer(): Promise<typeof createMockPluginHarness> {
  const bun = await import("bun" as string)
  const entry = fileURLToPath(new URL("./test-harness.ts", import.meta.url))
  const build = await bun.build({ entrypoints: [entry], target: "bun", packages: "external", write: false })
  const contents = await build.outputs[0].text()
  const name = "missions-v3-peer"
  bun.plugin({ name, setup(b: { module(id: string, load: () => unknown): void }) {
    b.module(name, () => ({ contents, loader: "js" }))
  } })
  return (await import(name)).createMockPluginHarness
}
const peer = loadPeer()
const brief = { title: "Check", objective: "Verify" }
const wait = { outcome: "progress", summary: "Waiting", waitForChildren: true }
const done = { outcome: "completed", summary: "Done" }
const daily = { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1h" } }
const read = async (h: MockHarness, missionID: string) => (await h.callRpc("document", { missionID })).mission
const idle = (h: MockHarness, sessionID: string) => Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
const finish = (h: MockHarness, sid: string) => h.callTool("mission_report", done, sid)

// Release the native call even on failure, so an awaited hook cannot hang the suite.
async function beforeReturn(callback: Promise<unknown>) {
  let timeout!: ReturnType<typeof setTimeout>
  try {
    return await Promise.race([
      callback.then(() => true),
      new Promise<false>(resolve => { timeout = setTimeout(() => resolve(false), 500) }),
    ])
  } finally { clearTimeout(timeout) }
}

async function pair(run: (a: MockHarness, spawn: (options?: MockHarnessOptions) => Promise<MockHarness>, now: () => number) => Promise<void>,
  options: MockHarnessOptions = {}) {
  let t = 1_760_000_000_000
  const now = () => ++t
  const a = await createMockPluginHarness({ skipStartupReconcile: true, now, ...options })
  let b: MockHarness | undefined
  try {
    await run(a, async extra => {
      b = await (await peer)({ skipStartupReconcile: true, now, storageData: a.storageData, goals: a.goals, ...extra })
      for (const [id, session] of a.sessions) b.sessions.set(id, session)
      for (const [id, rule] of a.automations) b.automations.set(id, rule)
      return b
    }, now)
  } finally { await b?.dispose(); await a.dispose() }
}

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

it("keeps a live shell through peer startup and serializes the next invocation", async () => {
  let release!: () => void, started = false, overlapping = false
  const gate = new Promise<void>(resolve => { release = resolve })
  await pair(async (a, spawn) => {
    const m = await a.callRpc("create", { ...brief, schedules: [{ ...daily, kind: "shell", command: "fixture" }] })
    const tick = (h: MockHarness) => h.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: daily.id }, m.sessionID)
    const first = tick(a)
    try {
      await waitUntil(() => started)
      let reading = false
      const b = await spawn({
        skipStartupReconcile: false, failStorageGet: k => { if (k.endsWith(m.id)) reading = true; return false },
        runShell: async () => { overlapping = started; return { exitCode: 0, output: "peer" } },
      })
      await waitUntil(() => reading)
      const second = tick(b)
      await setImmediate()
      release()
      const results = await Promise.all([first, second])
      assert.equal(overlapping, false)
      assert.equal(results[0].outcome, "fired")
      assert.equal((await read(a, m.id)).runs[0].summary, "original")
    } finally { release() }
  }, { runShell: async () => { started = true; await gate; started = false; return { exitCode: 0, output: "original" } } })
})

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

for (const mode of ["same daemon", "new daemon", "refused", "replacement", "limit"]) {
  it(`checks the outstanding restart command before retrying (${mode})`, () => pair(async (a, spawn, now) => {
    const m = await a.callRpc("create", { ...brief, start: true, schedules: [daily] })
    const sid = m.sessionID
    const pause = { ...a.goals.get(sid)!, status: "paused" as const, reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() }
    const command = a.ctx.session.command
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.text === "resume" ? Effect.void : command(i),
    })
    await a.emitGoalChanged(sid, pause)
    const stored = await read(a, m.id)
    assert.ok(stored.goal.armingAt)
    const key = missionDocKey(projectTokenFor(m.projectID, m.projectCanonical), m.id)
    if (mode !== "same daemon") {
      stored.goal.restartPending.queueID = "previous-daemon"
      if (mode === "limit") stored.goal.restartResumes = 3
      a.storageData.set(key, stored)
    }
    if (mode === "replacement") a.goals.set(sid, { ...pause, id: "another" })
    let reads = 0, refuse = mode === "refused"
    const b = await spawn({ skipStartupReconcile: false, failGoalCommand: () => refuse,
      beforeGoalRead: async id => { if (id === sid) reads++ } })
    await waitUntil(() => reads >= 2)
    await idle(b, sid)
    if (mode === "limit") {
      assert.equal((await read(b, m.id)).runs[0].status, "failed")
      assert.equal(b.commands.some(i => i.text === "resume"), false)
      return
    }
    if (refuse) {
      const { goal } = await read(b, m.id)
      assert.equal(goal.restartResumes, 1)
      assert.equal(goal.status, "paused")
      refuse = false
    }
    await b.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: daily.id }, sid)
    const retry = mode === "new daemon" || mode === "refused"
    assert.equal(b.commands.filter(i => i.text === "resume").length, retry ? 1 : 0)
    assert.equal(b.goals.get(sid)?.status, retry ? "active" : "paused")
    const current = await read(b, m.id)
    assert.equal(current.goal.restartResumes, retry ? 2 : 1)
    assert.deepEqual(current.runs, m.runs)
  }))
}

for (const hook of ["idle", "report"]) for (const scheduled of [false, true]) for (const stage of ["session", "goal", "confirm"]) {
  it(`returns ${hook} during restart ${stage} verification (scheduled: ${scheduled})`, () => pair(async (a, spawn, now) => {
    const p = await a.callRpc("create", { ...brief, start: true, schedules: scheduled ? [daily] : [] })
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    const sid = p.sessionID
    await a.callTool("mission_report", wait, sid)
    const command = a.ctx.session.command
    Object.assign(a.ctx.session, { command: (i: Parameters<typeof command>[0]) => i.text === "resume" ? Effect.void : command(i) })
    await finish(a, c.sessionID)
    const stored = await read(a, p.id)
    stored.goal.childWait.queuedIn = "previous-daemon"
    a.storageData.set(missionDocKey(projectTokenFor(p.projectID, p.projectCanonical), p.id), stored)
    a.goals.set(sid, { ...a.goals.get(sid)!, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() })
    let returned: boolean | undefined, reads = 0
    const reenter = async () => {
      returned = await beforeReturn(hook === "idle" ? idle(a, sid)
        : a.callTool("mission_report", { outcome: "progress", summary: "Checking" }, sid))
    }
    const b = await spawn({
      skipStartupReconcile: false,
      beforeGoalRead: async id => {
        if (stage !== "session" && id === sid && ++reads === (stage === "goal" ? 1 : scheduled ? 3 : 2)) await reenter()
      },
    })
    const get = b.ctx.session.get
    Object.assign(b.ctx.session, {
      get: (i: Parameters<typeof get>[0]) => Effect.promise(async () => {
        if (stage !== "session" || i.sessionID !== sid) return
        Object.assign(b.ctx.session, { get })
        await reenter()
      }).pipe(Effect.andThen(get(i))),
    })
    await waitUntil(() => returned !== undefined)
    assert.equal(returned, true)
    await waitUntil(() => b.goals.get(sid)?.status === "active")
    await idle(b, sid)
    assert.deepEqual(b.commands.map(i => i.text), ["resume"])
    if (hook === "report") assert.equal((await read(b, p.id)).summary, "Checking")
  }))
}

for (const trigger of ["start", "tick", "event", "idle", "clear"]) {
  it(`allows a peer idle during the first goal read on ${trigger}`, () => pair(async (a, spawn, now) => {
    const p = await a.callRpc("create", { ...brief, start: trigger !== "start", schedules: [daily] })
    const sid = p.sessionID
    if (trigger === "event" || trigger === "tick") {
      const child = await a.callRpc("create", { ...brief, parentID: p.id })
      await a.callTool("mission_report", wait, sid)
      await finish(a, child.sessionID)
    }
    let returned: boolean | undefined, reads = 0
    const b = await spawn({ beforeGoalRead: async id => {
      if (id === sid && ++reads === 1) returned = await beforeReturn(idle(a, sid))
    } })
    if (trigger === "start") await b.callRpc("control", { missionID: p.id, action: "start" })
    if (trigger === "clear") await finish(b, sid)
    if (trigger === "idle") await idle(b, sid)
    if (trigger === "event") {
      await b.emitGoalChanged(sid, { ...b.goals.get(sid)!, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() })
    }
    if (trigger === "tick") await b.callTool("codenomad_mission_tick", { missionID: p.id, scheduleID: daily.id }, sid)
    await waitUntil(() => returned !== undefined)
    assert.equal(returned, true)
    assert.equal((await read(b, p.id)).status, trigger === "clear" ? "idle" : "running")
  }))
}

// Inject after startup, so the first failed read belongs to the event itself.
function loseEventRead(h: MockHarness, sid: string, retry?: () => Promise<void>) {
  const { get } = h.ctx.session
  let reads = 0
  Object.assign(h.ctx.session, { get: (input: Parameters<typeof get>[0]) => {
    if (input.sessionID !== sid) return get(input)
    if (++reads === 1) return Effect.fail(new Error("session unavailable"))
    if (reads === 2 && retry) return Effect.promise(retry).pipe(Effect.andThen(get(input)))
    return get(input)
  } })
  return () => reads
}

for (const [directory, fault] of [
  ["/repo/demo", "none"], ["/repo/peer", "none"], ["/repo/demo", "one read"], ["/repo/peer", "one read"],
  ["/repo/peer", "link changed"], ["/repo/peer", "pass changed"], ["/repo/peer", "foreign marker"], ["/repo/peer", "new wait"],
] as const) {
  it(`${fault === "none" ? "calendar" : "events"}: recovers an autonomous wait once after the sender closes (${directory}, ${fault})`, () => pair(async (a, spawn) => {
    const p = await a.callRpc("create", brief)
    const sid = "ses_adopted"
    a.sessions.set(sid, { id: sid, title: "Child", projectID: p.projectID, location: { directory: "/repo/demo" } })
    const c = await a.callRpc("create", { ...brief, sessionID: sid, parentID: p.id })
    await idle(a, p.sessionID)
    assert.equal((await read(a, p.id)).autonomy.phase, "children")
    let reconciled = false, clearing = false
    const b = await spawn({ skipStartupReconcile: false, beforeGoalRead: async id => { if (id === sid) reconciled = true } })
    Object.assign(b.ctx.location, { directory })
    await waitUntil(() => reconciled)
    const { command } = a.ctx.session
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.sessionID === sid && i.text === "clear"
        ? command(i).pipe(Effect.tap(() => Effect.sync(() => { clearing = true })), Effect.andThen(Effect.never)) : command(i),
    })
    const report = finish(a, c.sessionID)
    await waitUntil(() => clearing)
    await a.dispose()
    await report
    assert.equal((await read(b, p.id)).autonomy.phase, "children")
    const event = (dir: string) => b.emitSessionEvent("session.tool.success", { sessionID: sid }, dir)
    await event("/other/project")
    await setImmediate()
    assert.equal(b.prompts.length, 0)
    const reads = fault !== "none" && loseEventRead(b, sid, async () => {
      if (fault === "foreign marker") b.sessions.get(sid)!.metadata = { "codenomad.mission": { missionID: "different" } }
      if (fault === "link changed" || fault === "pass changed" || fault === "new wait") {
        const doc = await read(b, fault === "link changed" ? c.id : p.id)
        if (fault === "link changed") doc.parentID = null
        else if (fault === "new wait") doc.autonomy.since++
        else doc.runs.at(-1).id = "replacement"
        b.storageData.set(missionDocKey(projectTokenFor(p.projectID, p.projectCanonical), doc.id), doc)
      }
    })
    await event("/repo/demo")
    if (fault !== "none" && fault !== "one read") {
      await setImmediate()
      assert.equal(reads && reads(), 2)
      assert.equal(b.prompts.length, 0)
      assert.equal((await read(b, p.id)).autonomy.phase, "children")
      return
    }
    await waitUntil(() => b.prompts.length === 1, 650)
    if (reads) assert.equal(reads(), 2)
    await event("/repo/demo")
    await setImmediate()
    assert.deepEqual(b.prompts.map(row => row.sessionID), [p.sessionID])
    assert.equal((await read(b, p.id)).autonomy.turns, 1)
    assert.equal(b.commands.length, 0)
  }, { autonomous: true }))
}

for (const autonomous of [true, false]) for (const mode of ["shared", "changed link", "foreign marker"]) {
  it(`admission: recovers only the awaited migrated child sharing an earlier session (${mode}, autonomous: ${autonomous})`, () => pair(async (a, spawn) => {
    const p = await a.callRpc("create", brief)
    const prior = await a.callRpc("create", { ...brief, parentID: p.id })
    await finish(a, prior.sessionID)
    const sid = "ses_shared"
    a.sessions.set(sid, { id: sid, title: "Current", projectID: p.projectID, location: { directory: "/repo/demo" } })
    const c = await a.callRpc("create", { ...brief, sessionID: sid, parentID: p.id })
    // Migration can retain the same coordinator on historical launches.
    const key = (id: string) => missionDocKey(projectTokenFor(p.projectID, p.projectCanonical), id)
    const history = structuredClone(a.storageData.get(key(prior.id))) as any
    const plan = structuredClone(a.storageData.get(key(p.id))) as any
    history.sessionID = plan.nodes[0].sessionID = sid
    a.storageData.set(key(prior.id), history)
    a.storageData.set(key(p.id), plan)
    if (autonomous) await idle(a, p.sessionID)
    else assert.equal((await a.callTool("mission_report", wait, p.sessionID)).waitingForChildren, true)
    let reconciled = false, clearing = false
    const b = await spawn({ autonomous, skipStartupReconcile: false, beforeGoalRead: async id => { if (id === sid) reconciled = true } })
    await waitUntil(() => reconciled)
    await setImmediate()
    Object.assign(b.ctx.location, { directory: "/repo/peer" })
    const { command } = a.ctx.session
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.sessionID === sid && i.text === "clear"
        ? command(i).pipe(Effect.tap(() => Effect.sync(() => { clearing = true })), Effect.andThen(Effect.never)) : command(i),
    })
    const report = finish(a, sid)
    await waitUntil(() => clearing)
    await a.dispose()
    await report
    const waiting = await read(b, p.id)
    assert.deepEqual(waiting.nodes.map((n: { sessionID: string }) => n.sessionID), [sid, sid])
    assert.deepEqual(autonomous ? waiting.autonomy.waiting : [waiting.goal.childResult], [c.id])
    assert.equal(b.prompts.length, 0)
    const reads = loseEventRead(b, sid, async () => {
      if (mode === "foreign marker") b.sessions.get(sid)!.metadata = { "codenomad.mission": { missionID: prior.id } }
      if (mode === "changed link") {
        const latest = structuredClone(b.storageData.get(key(p.id))) as any
        latest.nodes[1].id = "replacement"
        b.storageData.set(key(p.id), latest)
      }
    })
    const notify = () => b.emitSessionEvent("session.tool.success", { sessionID: sid }, "/repo/demo")
    await notify()
    const deliveries = () => autonomous ? b.prompts.length : b.commands.filter(cmd => cmd.text === "resume").length
    if (mode === "shared") await waitUntil(() => deliveries() === 1, 650)
    await setImmediate()
    assert.equal(reads(), 2)
    if (mode === "shared") await notify()
    await setImmediate()
    assert.equal(deliveries(), Number(mode === "shared"))
    assert.deepEqual(b.storageData.get(key(prior.id)), history)
    if (autonomous) assert.equal((await read(b, p.id)).autonomy.turns, Number(mode === "shared"))
    else assert.equal(b.goals.get(p.sessionID)?.status, mode === "shared" ? "active" : "paused")
  }, { autonomous }))
}

for (const autonomous of [true, false]) for (const move of ["attach", "detach", "change pass", "detach and delete", "reassigned", "changed parent"]) {
  const detaching = move !== "attach" && move !== "change pass"
  const expected = move === "attach" || move === "detach" || move === "detach and delete"
  it(`${["attach", "detach", "change pass"].includes(move) ? "receipts" : "admission"}: a peer revokes the same coordinator through a move (${move}, autonomous: ${autonomous})`, () => pair(async (a, spawn) => {
    const root = await a.callRpc("create", { ...brief, start: false })
    const p = await a.callRpc("create", { ...brief, parentID: detaching ? root.id : null })
    const child = await a.callRpc("create", { ...brief, parentID: p.id })
    if (autonomous) await idle(a, p.sessionID)
    else assert.equal((await a.callTool("mission_report", wait, p.sessionID)).waitingForChildren, true)
    const b = await spawn({ autonomous })
    Object.assign(b.ctx.location, { directory: "/repo/peer" })
    await a.dispose()
    let moved = false
    loseEventRead(b, p.sessionID, async () => {
      if (move === "change pass") {
        const key = missionDocKey(projectTokenFor(p.projectID, p.projectCanonical), p.id)
        const next = structuredClone(b.storageData.get(key)) as any
        next.runs.at(-1).id = "replacement"
        b.storageData.set(key, next)
      } else {
        await b.callRpc("update", { missionID: p.id, parentID: move === "attach" ? root.id : null })
        if (detaching && move !== "detach") {
          await b.callRpc("delete", { missionID: root.id, deleteSessions: true })
          if (move === "reassigned") b.sessions.get(p.sessionID)!.metadata = { "codenomad.mission": { missionID: "different" } }
          if (move === "changed parent") {
            const key = missionDocKey(projectTokenFor(p.projectID, p.projectCanonical), p.id)
            const changed = structuredClone(b.storageData.get(key)) as any
            changed.nativeParentSessionID = "ses_foreign"
            b.storageData.set(key, changed)
          }
        }
      }
      moved = true
    })
    await b.emitSessionEvent("session.execution.interrupted", { sessionID: p.sessionID, reason: "user" }, "/repo/demo")
    await waitUntil(() => moved, 600)
    await setImmediate()
    const doc = await read(b, p.id)
    const revoked = autonomous ? doc.autonomy.phase === "interrupted" : !!doc.goal.childWait.interrupted
    assert.equal(revoked, expected)
    if (!expected) return
    assert.equal(doc.runs.at(-1).id, p.runs.at(-1).id)
    if (autonomous) {
      await waitUntil(() => b.interruptedSessions.includes(child.sessionID), 600)
      assert.equal((await read(b, child.id)).status, "paused")
    } else {
      await finish(b, child.sessionID)
      assert.equal(b.goals.get(p.sessionID)?.status, "paused")
      assert.ok(!b.commands.some(c => c.text === "resume"))
    }
    assert.equal(b.prompts.length, 0)
  }, { autonomous }))
}

for (const nested of [false, true]) for (const valid of [true, false]) for (const early of [true, false]) {
  it(`boundary: a peer samples the provisional turn after last detach (nested: ${nested}, valid: ${valid}, early: ${early})`, () => pair(async (a, spawn) => {
    const parentID = nested ? (await a.callRpc("create", { ...brief, start: false })).id : null
    const p = await a.callRpc("create", { ...brief, parentID })
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    await idle(a, p.sessionID)
    const b = await spawn({ autonomous: true })
    Object.assign(b.ctx.location, { directory: "/repo/peer" })
    const { get } = a.ctx.session
    const sample = async (h: MockHarness) => {
      const { status, autonomy: { phase, turns, stalls, waiting }, runs, nodes } = await read(h, p.id)
      return { status, phase, turns, stalls, waiting, run: runs.at(-1).id, children: nodes.length,
        prompts: a.prompts.length + b.prompts.length }
    }
    const waiting = { status: "running", phase: "children", turns: 0, stalls: 0, waiting: [c.id],
      run: p.runs.at(-1).id, children: 0, prompts: 2 }
    const provisional = { ...waiting, phase: "working", turns: 1, waiting: undefined }
    let observed: Awaited<ReturnType<typeof sample>> | undefined
    let checking = false, released = false, release!: () => void
    const hold = new Promise<void>(resolve => { release = resolve })
    const reads = loseEventRead(b, p.sessionID, async () => {
      observed = await sample(b)
      await hold
      released = true
    })
    Object.assign(a.ctx.session, { get: (input: Parameters<typeof get>[0]) => {
      if (checking || input.sessionID !== p.sessionID) return get(input)
      checking = true
      return Effect.promise(async () => {
        await b.emitSessionEvent("session.execution.interrupted", { sessionID: p.sessionID, reason: "user" },
          valid ? "/repo/demo" : "/other/project")
        await waitUntil(() => !!observed, 600)
        if (early) {
          release()
          await setImmediate()
        }
      }).pipe(Effect.andThen(get(input)))
    } })
    try {
      await a.callRpc("update", { missionID: c.id, parentID: null })
      assert.deepEqual(observed, nested ? provisional : waiting)
      assert.equal(released, early)
      assert.ok(reads() >= 2)
      if (!early) assert.deepEqual(await sample(a), waiting)
    } finally { release() }
    const key = missionDocKey(projectTokenFor(p.projectID, p.projectCanonical), p.id)
    await waitUntil(() => valid ? (a.storageData.get(key) as any).status === "paused" : a.prompts.length + b.prompts.length > 2, 600)
    await setImmediate()
    const saved = await read(a, p.id)
    assert.equal(saved.runs.at(-1).id, p.runs.at(-1).id)
    assert.equal(saved.nodes.length, 0)
    assert.equal(saved.status, valid ? "paused" : "running")
    assert.equal(saved.autonomy.waiting, undefined)
    assert.deepEqual([saved.autonomy.phase, saved.autonomy.turns, saved.autonomy.stalls],
      [valid ? "interrupted" : "working", Number(!valid), 0])
    assert.deepEqual([...a.prompts.slice(2), ...b.prompts].map(row => row.sessionID), valid ? [] : [p.sessionID])
  }, { autonomous: true }))
}

for (const autonomous of [true, false]) for (const valid of [true, false]) {
  it(`identity: detaching the last child during peer interruption verification (valid: ${valid}, autonomous: ${autonomous})`, () => pair(async (a, spawn) => {
    const p = await a.callRpc("create", brief)
    const child = await a.callRpc("create", { ...brief, parentID: p.id })
    if (autonomous) await idle(a, p.sessionID)
    else assert.equal((await a.callTool("mission_report", wait, p.sessionID)).waitingForChildren, true)
    const b = await spawn({ autonomous })
    Object.assign(b.ctx.location, { directory: "/repo/peer" })
    const deliveries = () => autonomous ? a.prompts.length + b.prompts.length - 2
      : [...a.commands, ...b.commands].filter(c => c.text === "resume").length
    let detached = false, during = -1
    loseEventRead(b, p.sessionID, async () => {
      await a.callRpc("update", { missionID: child.id, parentID: null })
      // Drain the wake scheduled by the detach before rejecting the event.
      await setImmediate()
      await withMissionLifecycleLock(projectTokenFor(p.projectID, p.projectCanonical), p.id, async () => {}, "after-control")
      during = deliveries()
      detached = true
    })
    await b.emitSessionEvent("session.execution.interrupted", { sessionID: p.sessionID, reason: "user" },
      valid ? "/repo/demo" : "/other/project")
    await waitUntil(() => detached, 600)
    assert.equal(during, 0)
    if (!valid) await waitUntil(() => deliveries() === 1, 600)
    await setImmediate()
    const saved = await read(b, p.id)
    assert.equal(saved.nodes.length, 0)
    assert.equal(saved.runs.at(-1).id, p.runs.at(-1).id)
    if (autonomous) assert.equal(saved.autonomy.phase, valid ? "interrupted" : "working")
    else assert.equal(b.goals.get(p.sessionID)?.status, valid ? "paused" : "active")
    assert.equal(deliveries(), Number(!valid))
  }, { autonomous }))
}

it("receipts: a peer repairs an unconfirmed root wake after last detach without resending", () => pair(async (a, spawn) => {
  const p = await a.callRpc("create", brief)
  const child = await a.callRpc("create", { ...brief, parentID: p.id })
  await idle(a, p.sessionID)
  const key = missionDocKey(projectTokenFor(p.projectID, p.projectCanonical), p.id)
  let failures = 0
  const b = await spawn({ autonomous: true, failStorageSet: k => k === key && ++failures <= 2 })
  Object.assign(b.ctx.location, { directory: "/repo/peer" })
  loseEventRead(b, p.sessionID, async () => {
    await a.callRpc("update", { missionID: child.id, parentID: null })
    await setImmediate()
  })
  const foreign = (h: MockHarness) => h.emitSessionEvent("session.execution.interrupted",
    { sessionID: p.sessionID, reason: "user" }, "/other/project")
  await foreign(b)
  await waitUntil(() => failures === 2, 600)
  assert.equal((await read(a, p.id)).autonomy.phase, "children")
  assert.deepEqual(b.prompts.map(row => row.sessionID), [p.sessionID])
  await foreign(a)
  await waitUntil(() => (a.storageData.get(key) as any).autonomy.turns === 1, 600)
  const saved = await read(a, p.id)
  assert.equal(saved.runs.at(-1).id, p.runs.at(-1).id)
  assert.equal(saved.autonomy.phase, "working")
  assert.equal(saved.autonomy.waiting, undefined)
  assert.equal(a.prompts.length + b.prompts.length, 3)
}, { autonomous: true }))

for (const mode of ["survivor", "concurrent report", "foreign marker", "both peers"]) {
  it(`handoff: a verified peer revokes the autonomous child wake once (${mode})`, () => pair(async (a, spawn) => {
    const p = await a.callRpc("create", brief)
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    await idle(a, p.sessionID)
    const b = await spawn({ autonomous: true })
    Object.assign(b.ctx.location, { directory: "/repo/peer" })
    if (mode !== "both peers") await a.dispose()
    const interrupt = (directory: string) => b.emitSessionEvent("session.execution.interrupted", { sessionID: p.sessionID, reason: "user" }, directory)
    await interrupt("/other/project")
    await setImmediate()
    assert.equal((await read(b, p.id)).autonomy.phase, "children")
    if (mode === "foreign marker") b.sessions.get(p.sessionID)!.metadata = { "codenomad.mission": { missionID: "different" } }
    if (mode === "concurrent report") loseEventRead(b, p.sessionID, async () => { await finish(b, c.sessionID) })
    await interrupt("/repo/demo")
    if (mode === "both peers") await a.emitUserInterrupt(p.sessionID)
    if (mode === "foreign marker") {
      await setImmediate()
      assert.equal((await read(b, p.id)).autonomy.phase, "children")
      return
    }
    await waitUntil(() => [...b.storageData.values()].some(d => (d as any).id === p.id && (d as any).autonomy.phase === "interrupted"), 600)
    if (mode !== "concurrent report") await waitUntil(() => a.interruptedSessions.includes(c.sessionID) || b.interruptedSessions.includes(c.sessionID))
    else assert.equal((await read(b, c.id)).status, "completed")
    const paused = await read(b, p.id)
    await interrupt("/repo/demo")
    await b.emitSessionEvent("session.tool.success", { sessionID: c.sessionID }, "/repo/demo")
    await setImmediate()
    assert.equal((await read(b, p.id)).revision, paused.revision)
    assert.deepEqual([paused.status, paused.autonomy.turns, b.prompts.length, a.prompts.length], ["paused", 0, 0, 2])
    assert.equal([...a.interruptedSessions, ...b.interruptedSessions].filter(id => id === c.sessionID).length,
      mode === "concurrent report" ? 0 : 1)
  }, { autonomous: true }))
}

for (const fault of ["none", "one read", "report during retry", "foreign", "persistent"]) {
  it(`${fault === "none" ? "calendar" : "events"}: a peer honors only a verified cross-directory interruption (${fault})`, () => pair(async (a, spawn) => {
    const p = await a.callRpc("create", brief)
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    assert.equal((await a.callTool("mission_report", wait, p.sessionID)).waitingForChildren, true)
    const b = await spawn()
    Object.assign(b.ctx.location, { directory: "/repo/peer" })
    await a.dispose()
    const interrupt = (directory: string) => b.emitSessionEvent("session.execution.interrupted", { sessionID: p.sessionID, reason: "user" }, directory)
    await interrupt("/other/project")
    await setImmediate()
    assert.ok(!(await read(b, p.id)).goal.childWait.interrupted)
    const reads = fault !== "none" && loseEventRead(b, p.sessionID, async () => {
      if (fault === "report during retry") await finish(b, c.sessionID)
      if (fault === "foreign") b.sessions.get(p.sessionID)!.location = { directory: "/other/project" }
      if (fault === "persistent") throw new Error("still unavailable")
    })
    await interrupt("/repo/demo")
    if (fault === "persistent" || fault === "foreign") {
      await setImmediate()
      assert.equal(reads && reads(), 2)
      assert.ok(!(await read(b, p.id)).goal.childWait.interrupted)
      return
    }
    if (fault === "one read") {
      await setImmediate()
      await finish(b, c.sessionID)
      assert.equal(b.goals.get(p.sessionID)?.status, "paused")
    }
    await waitUntil(() => [...b.storageData.values()].some(d => (d as any)?.goal?.childWait?.interrupted), 600)
    if (fault === "none") await finish(b, c.sessionID)
    assert.equal((await read(b, c.id)).status, "completed")
    assert.equal(b.goals.get(p.sessionID)?.status, "paused")
    assert.equal(b.commands.some(cmd => cmd.text === "resume"), false)
  }))
}

it("calendar: only the owning Location charges an event delivered to both peers", () => pair(async (a, spawn) => {
  const p = await a.callRpc("create", brief)
  const b = await spawn()
  Object.assign(b.ctx.location, { directory: "/repo/peer" })
  const step = { sessionID: p.sessionID, cost: 0.1, tokens: { input: 8, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } }
  for (const host of [a, b]) {
    await Effect.runPromise(host.contextHooks[0]!({ sessionID: p.sessionID, system: [] }))
    await host.emitSessionEvent("session.step.ended", step, "/repo/demo")
  }
  await waitUntil(() => [...a.storageData.values()].some(d => (d as any).autonomy?.tokens > 0))
  await setImmediate()
  assert.equal((await read(b, p.id)).autonomy.tokens, 10)
}, { autonomous: true }))

for (const scheduled of [false, true]) for (const lost of [false, true]) {
  it(`${lost ? "events: " : ""}tracks the receipt first read after the startup inventory when the sender closes (scheduled: ${scheduled})`, () => pair(async (a, spawn, now) => {
    const p = await a.callRpc("create", { ...brief, start: true, schedules: scheduled ? [daily] : [] })
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    const d = await a.callRpc("create", { ...brief, parentID: p.id })
    const sid = p.sessionID
    await a.callTool("mission_report", wait, sid)
    await finish(a, c.sessionID)
    const command = a.ctx.session.command
    let release!: () => void, entered = false, clearing = false, offline = true, checks = 0
    const hold = new Promise<void>(resolve => { release = resolve })
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.sessionID === sid && i.text === "resume"
        ? Effect.promise(() => { entered = true; return hold }).pipe(Effect.andThen(command(i)), Effect.andThen(Effect.fail(new Error("lost"))))
        : i.sessionID === d.sessionID && i.text === "clear"
          ? command(i).pipe(Effect.tap(() => Effect.sync(() => { clearing = true })), Effect.andThen(Effect.never))
          : command(i),
      context: () => Effect.fail(new Error("offline")),
    })
    await a.emitGoalChanged(sid, { ...a.goals.get(sid)!, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() })
    assert.ok(entered)
    let independent = false
    const b = await spawn({ skipStartupReconcile: false, reconcileRetryDelayMs: 1,
      beforeGoalRead: async id => { if (id === d.sessionID) independent = true } })
    Object.assign(b.ctx.session, { context: () => Effect.suspend(() => {
      checks++
      return offline ? Effect.fail(new Error("offline")) : Effect.succeed([])
    }) })
    try {
      await waitUntil(() => independent)
      assert.equal((await read(b, p.id)).goal.childWait, undefined)
    } finally { release() }
    await waitUntil(() => checks >= 3)
    const report = finish(a, d.sessionID)
    await waitUntil(() => clearing)
    await a.dispose()
    await report
    const before = await read(b, p.id)
    assert.ok(before.goal.childWait.resumeAt)
    assert.equal(before.goal.childResult, d.id)
    offline = false
    if (lost) Object.assign(b.ctx.location, { directory: "/repo/peer" })
    const reads = lost && loseEventRead(b, d.sessionID)
    const notify = () => lost ? b.emitSessionEvent("session.tool.success", { sessionID: d.sessionID }, "/repo/demo") : b.emitToolSuccess(d.sessionID)
    await notify()
    await waitUntil(() => b.prompts.length > 0, 500)
    if (reads) assert.equal(reads(), 2)
    await notify()
    await setImmediate()
    assert.equal((await read(b, p.id)).goal.childWait, undefined)
    assert.deepEqual(b.prompts.map(msg => msg.sessionID), [sid])
  }))
}

for (const scheduled of [false, true]) for (const trigger of ["report", "tool", "interrupted", "replacement", "delivered"])
for (const during of trigger === "report" || trigger === "delivered" ? [false, true] : [false]) {
  it(`rechecks a restart delivery on ${trigger} ${during ? "during verification " : ""}(scheduled: ${scheduled})`, () => pair(async (a, spawn, now) => {
    const p = await a.callRpc("create", { ...brief, start: true, schedules: scheduled ? [daily] : [] })
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    const d = await a.callRpc("create", { ...brief, parentID: p.id })
    const sid = p.sessionID
    await a.callTool("mission_report", wait, sid)
    await finish(a, c.sessionID)
    a.goals.set(sid, { ...a.goals.get(sid)!, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() })
    const b = await spawn({ skipStartupReconcile: false, reconcileRetryDelayMs: 1 })
    const command = b.ctx.session.command
    const token = projectTokenFor(p.projectID, p.projectCanonical)
    const joinParent = () => withMissionLifecycleLock(token, p.id, async () => {}, "after-control")
    let release!: () => void
    const hold = new Promise<void>(resolve => { release = resolve })
    let offline = true, checks = 0
    Object.assign(b.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.text !== "resume" ? command(i)
        : command(i).pipe(Effect.andThen(Effect.fail(new Error("refused")))),
      context: () => Effect.suspend(() => {
        checks++
        if (during && checks === 3) return Effect.promise(() => hold).pipe(Effect.andThen(Effect.fail(new Error("offline"))))
        if (offline) return Effect.fail(new Error("offline"))
        const active = b.goals.get(sid)!
        return Effect.succeed(trigger === "delivered" ? [
          { type: "synthetic", metadata: { goalID: active.id }, time: { created: DateTime.makeUnsafe(active.updatedAt) } },
        ] : [])
      }),
    })
    const tool = trigger === "tool"
    const eligible = trigger !== "interrupted" && trigger !== "replacement"
    const direct = eligible && !tool
    try {
      // The third read starts inside the parent's reservation, before deferred reports drain.
      await waitUntil(() => checks >= 3)
      if (!during) await joinParent()
      assert.ok((await read(b, p.id)).goal.childWait)
      if (trigger === "interrupted") {
        const events = b.rpcEvents.length
        await b.emitUserInterrupt(sid)
        await waitUntil(() => b.rpcEvents.length > events)
      }
      if (trigger === "replacement") b.goals.set(sid, { ...b.goals.get(sid)!, id: "replacement" })
      offline = tool
      const report = finish(b, d.sessionID)
      if (during) assert.ok(await beforeReturn(report))
      assert.equal((await report).notifiedParent, direct && !during)
      if (during) {
        assert.equal(checks, 3)
        assert.equal(b.prompts.length, 0)
        const pending = await read(b, p.id)
        assert.ok(pending.goal.childWait)
        assert.equal(pending.goal.childResult, d.id)
      }
    } finally { release() }
    if (during) await joinParent()
    offline = false
    const checkDelivery = async () => {
      const current = await read(b, p.id)
      assert.deepEqual(b.storageData.get(missionDocKey(token, p.id)), current)
      assert.equal(current.nodes[1].status, "completed")
      assert.equal(current.goal.childResult, d.id)
      if (eligible) assert.equal(current.goal.childWait, undefined)
      else assert.ok(current.goal.childWait)
      assert.equal(b.prompts.length, eligible && trigger !== "delivered" ? 1 : 0)
      assert.deepEqual(b.commands.filter(i => i.text === "resume").map(i => i.sessionID), [sid])
      if (direct) {
        assert.equal(checks, 4)
        assert.equal(current.status, "running")
        assert.deepEqual(current.runs, p.runs)
        assert.equal(current.goal.status, "active")
        assert.equal(current.goal.activatedAt, b.goals.get(sid)!.updatedAt)
        assert.equal(current.goal.restartResumes, 1)
        assert.equal(current.nodes[0].status, "completed")
        assert.equal((await read(b, d.id)).status, "completed")
        if (trigger === "report") {
          assert.equal(b.prompts[0]!.sessionID, sid)
          assert.equal(b.prompts[0]!.delivery, "queue")
          assert.ok(b.prompts[0]!.text.includes(d.id))
        }
      }
      return current
    }
    const before = direct ? await checkDelivery() : undefined
    for (let i = 0; i < (direct ? 2 : 1); i++) {
      await b.emitToolSuccess(d.sessionID)
      if (tool) await waitUntil(() => b.prompts.length === 1, 500)
      await setImmediate()
      await joinParent()
      const after = await checkDelivery()
      if (direct) assert.deepEqual(after, before)
    }
  }))
}

for (const mode of ["missed", "manual pause", "replacement", "interrupted", "stale", "refused", "deferred"]) {
  it(`checks a restart pause after a queued child wake (${mode})`, () => pair(async (a, spawn, now) => {
    const p = await a.callRpc("create", { ...brief, start: true, schedules: [daily] })
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    const sid = p.sessionID
    await a.callTool("mission_report", wait, sid)
    const command = a.ctx.session.command
    Object.assign(a.ctx.session, { command: (i: Parameters<typeof command>[0]) => i.text === "resume" ? Effect.void : command(i) })
    assert.equal((await finish(a, c.sessionID)).notifiedParent, true)
    if (mode === "interrupted") {
      const events = a.rpcEvents.length
      await a.emitUserInterrupt(sid)
      await waitUntil(() => a.rpcEvents.length > events)
    }
    const key = missionDocKey(projectTokenFor(p.projectID, p.projectCanonical), p.id)
    const stored = await read(a, p.id)
    stored.goal.childWait.queuedIn = "previous-daemon"
    a.storageData.set(key, stored)
    const paused = a.goals.get(sid)!
    a.goals.set(sid, { ...paused, id: mode === "replacement" ? "another" : paused.id, boot: "previous",
      reason: mode === "manual pause" ? paused.reason : MISSION_GOAL_RESTART_REASON,
      updatedAt: mode === "stale" ? paused.updatedAt : now() })
    let reads = 0, refuse = mode === "refused"
    const b = await spawn({ skipStartupReconcile: false, failGoalCommand: () => refuse, deferGoalCommand: mode === "deferred",
      beforeGoalRead: async id => { if (id === sid) reads++ } })
    await waitUntil(() => reads >= 2)
    await idle(b, sid)
    if (refuse) {
      assert.equal((await read(b, p.id)).goal.restartResumes, 0)
      refuse = false
    }
    await b.callTool("codenomad_mission_tick", { missionID: p.id, scheduleID: daily.id }, sid)
    const retry = mode === "missed" || mode === "refused" || mode === "deferred"
    assert.equal(b.commands.filter(i => i.text === "resume").length, retry ? 1 : 0)
    if (retry) {
      if (mode === "deferred") {
        await b.emitGoalChanged(sid, { ...b.goals.get(sid)!, status: "active", reason: undefined, updatedAt: now() })
      }
      const doc = await read(b, p.id)
      assert.deepEqual(doc.runs, p.runs)
      assert.equal(doc.goal.childWait, undefined)
      assert.equal(doc.goal.childResult, c.id)
      assert.equal(doc.goal.status, "active")
      assert.equal(doc.goal.restartResumes, 1)
    }
  }))
}

it("keeps the scheduled child pass through idle while the restart resume is queued", () => pair(async (a, spawn, now) => {
  const p = await a.callRpc("create", brief)
  const c = await a.callRpc("create", { ...brief, parentID: p.id, start: true, schedules: [daily] })
  const gate = (await read(a, p.id)).nodes[0].key
  await a.callTool("mission_task", { action: "create", key: "after", blockedBy: [gate] }, p.sessionID)
  const active = a.goals.get(c.sessionID)!
  a.goals.set(c.sessionID, { ...active, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() })
  const b = await spawn({ deferGoalCommand: true, skipStartupReconcile: false })
  await waitUntil(() => b.commands.some(i => i.text === "resume"))
  await idle(b, c.sessionID)
  assert.equal((await read(b, c.id)).runs[0].status, "running")
  await b.emitGoalChanged(c.sessionID, { ...active, updatedAt: now() })
  await finish(b, c.sessionID)
  assert.equal((await read(b, p.id)).nodes[1].status, "ready")
}))

for (const action of ["resume", "pause"]) for (const worker of [true, false]) {
  it(`replays a ${worker ? "worker" : "coordinator"} report awaited by child wait ${action}`, () => pair(async (a, spawn) => {
    const m = await a.callRpc("create", { ...brief, start: true, schedules: [daily] })
    const c = await a.callRpc("create", { ...brief, parentID: m.id })
    const sid = m.sessionID
    if (worker) {
      a.sessions.set("ses_worker", { id: "ses_worker", title: "Worker", projectID: m.projectID })
      await a.callTool("mission_task", { action: "create", key: "w", sessionID: "ses_worker", status: "running" }, sid)
      await a.callTool("mission_report", { outcome: "blocked", summary: "Pending" }, "ses_worker")
    }
    const b = await spawn()
    const command = a.ctx.session.command
    let returned = false
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.text !== action ? command(i) : command(i).pipe(Effect.tap(() =>
        Effect.promise(async () => {
          returned = await beforeReturn(worker ? finish(b, "ses_worker")
            : b.callTool("mission_report", { outcome: "progress", summary: "Updated" }, sid))
        }))),
    })
    await a.callTool("mission_report", wait, sid)
    if (action === "resume") await finish(a, c.sessionID)
    const doc = await read(b, m.id)
    assert.equal(returned, true)
    assert.equal(doc.reports.length, worker ? 3 : 2)
    if (worker) assert.equal(doc.nodes[1].status, "completed")
    else assert.equal(doc.summary, "Updated")
  }))
}

for (const timing of ["direct", "deferred"]) for (const fault of [
  "transient", "persistent", "final transient", "final goal", "final session", "final receipt", "personal active", "personal paused",
]) {
  it(`single clear: a peer publishes the one-shot result before waking the parent (${timing}, ${fault})`, async () => {
    let now = 1_760_000_000_000
    const options = { autonomous: true, now: () => now }
    await pair(async (a, spawn) => {
      const p = await a.callRpc("create", brief)
      const sid = "ses_adopted", once = { ...daily, trigger: { type: "at", at: "in 1 minute" } }
      a.sessions.set(sid, { id: sid, title: "Native", projectID: p.projectID })
      const c = await a.callRpc("create", { ...brief, parentID: p.id, sessionID: sid, schedules: [once] })
      const id = c.schedules[0].automationID, args = tickArgs(a, id)
      const token = projectTokenFor(p.projectID, "/repo/demo")
      const stored = (id: string) => a.storageData.get(missionDocKey(token, id)) as MissionDocV3
      const visible: string[][] = []
      let reads = 0, issuedID = ""
      const b = await spawn({
        ...options,
        failGoalRead: session => {
          if (session !== sid) return false
          if (++reads === 3 && fault.startsWith("personal")) a.goals.set(sid, {
            id: "manual", objective: "Personal", status: fault === "personal active" ? "active" : "paused",
            reason: "Personal reason", rounds: 1, maxRounds: 20, boot: "test", updatedAt: now,
          })
          if (reads === 3 && fault === "final receipt") {
            const key = missionDocKey(token, c.id)
            const cur = structuredClone(a.storageData.get(key)) as any
            cur.goal.issued = false
            a.storageData.set(key, cur)
          }
          return reads === 1 || fault === "persistent" || (fault === "final goal" && reads >= 3)
            || (fault === "final transient" && reads === 3)
        },
        failSessionGet: session => session === sid && fault === "final session" && reads >= 2,
        failSynthetic: () => {
          visible.push([stored(c.id).runs[0]!.status, stored(p.id).nodes[0]!.status])
          return false
        },
      })
      const clear = async () => {
        issuedID = a.goals.get(sid)!.id
        a.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(++now) }
        await b.emitGoalChanged(sid, null)
      }
      assert.equal((await a.callTool("mission_report", wait, p.sessionID)).waitingForChildren, true)
      if (timing === "deferred") {
        const { command } = a.ctx.session
        Object.assign(a.ctx.session, { command: (i: Parameters<typeof command>[0]) => command(i).pipe(
          Effect.tap(() => Effect.promise(async () => {
            await b.emitGoalChanged(sid, a.goals.get(sid)!)
            await clear()
          })),
        ) })
      }
      now += 60_000
      a.automations.delete(id)
      b.automations.delete(id)
      const pass = await a.callTool("codenomad_mission_tick", args, sid, id)
      if (timing === "direct") await clear()
      const closed = fault === "transient" || fault === "final transient", status = closed ? "completed" : "running"
      const child = stored(c.id), parent = stored(p.id)
      assert.deepEqual([child.runs[0]!.id, child.runs[0]!.status, parent.nodes[0]!.status], [pass.runID, status, status])
      assert.deepEqual(visible, closed ? [["completed", "completed"]] : [])
      assert.equal(parent.autonomy?.turns, Number(closed))
      assert.equal(a.commands.length + b.commands.length, 1)
      if (fault === "persistent") assert.equal(reads, 2)
      if (!closed) assert.equal(child.goal?.goalID, issuedID)
      if (fault.startsWith("personal")) assert.equal(a.goals.get(sid)?.id, "manual")
    }, options)
  })
}

for (const reentry of ["progress", "idle", "clear"] as const) {
  it(`single clear: replays direct clear after ${reentry} arrives during recordClear`, async () => {
    let now = 1_760_000_000_000
    const options = { autonomous: true, now: () => now }
    await pair(async (a, spawn) => {
      const p = await a.callRpc("create", brief)
      const sid = "ses_adopted", once = { ...daily, trigger: { type: "at", at: "in 1 minute" } }
      a.sessions.set(sid, { id: sid, title: "Native", projectID: p.projectID })
      const c = await a.callRpc("create", { ...brief, parentID: p.id, sessionID: sid, schedules: [once] })
      const id = c.schedules[0].automationID, args = tickArgs(a, id)
      const token = projectTokenFor(p.projectID, "/repo/demo")
      const stored = (mid: string) => a.storageData.get(missionDocKey(token, mid)) as MissionDocV3
      const visible: string[][] = []
      const b = await spawn({
        ...options,
        failSynthetic: () => {
          visible.push([stored(c.id).runs[0]!.status, stored(p.id).nodes[0]!.status])
          return false
        },
      })
      assert.equal((await a.callTool("mission_report", wait, p.sessionID)).waitingForChildren, true)
      now += 60_000
      a.automations.delete(id)
      b.automations.delete(id)
      const pass = await a.callTool("codenomad_mission_tick", args, sid, id)
      const store = harnessStore(b, c)
      const runtime = new MissionRuntimeV3(b.ctx, store, { now: () => now })
      const withRetry = store.withReadRetry.bind(store)
      let injected = false
      store.withReadRetry = (retries?: 1 | 2) => {
        const retried = withRetry(retries)
        const update = retried.update.bind(retried)
        retried.update = async (missionID, expected, mutate, mode, worker) => {
          if (!injected && missionID === c.id && mode === undefined && reentry !== "progress") {
            injected = true
            if (reentry === "idle") await runtime.handleSessionIdle(sid, 0)
            else await runtime.handleGoalChanged(sid, null)
          }
          const updated = await update(missionID, expected, mutate, mode, worker)
          if (!injected && missionID === c.id && updated.status === "running" && updated.goal && !updated.goal.goalID) {
            injected = true
            await a.callTool("mission_report", { outcome: "progress", summary: "Mid-clear" }, sid)
          }
          return updated
        }
        return retried
      }
      a.goals.set(sid, null)
      a.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(++now) }
      await runtime.handleGoalChanged(sid, null)
      const child = stored(c.id), parent = stored(p.id)
      assert.equal(injected, true)
      assert.deepEqual([child.runs[0]!.id, child.runs[0]!.status, parent.nodes[0]!.status], [pass.runID, "completed", "completed"])
      assert.deepEqual(visible, [["completed", "completed"]])
      assert.equal(parent.autonomy?.turns, 1)
      if (reentry === "progress") assert.equal(child.reports.some(r => r.summary === "Mid-clear"), true)
    }, options)
  })
}

for (const mode of ["observeActivation clear", "merged idle complete"] as const) {
  it(`single clear: preserves deferred signal during commandless goal control (${mode})`, async () => {
    let now = 1_760_000_000_000
    const options = { autonomous: true, now: () => now }
    await pair(async (a, spawn) => {
      const p = await a.callRpc("create", brief)
      const sid = "ses_adopted", once = { ...daily, trigger: { type: "at", at: "in 1 minute" } }
      a.sessions.set(sid, { id: sid, title: "Native", projectID: p.projectID })
      const c = await a.callRpc("create", { ...brief, parentID: p.id, sessionID: sid, schedules: [once] })
      const id = c.schedules[0].automationID, args = tickArgs(a, id)
      const token = projectTokenFor(p.projectID, "/repo/demo")
      const stored = (mid: string) => a.storageData.get(missionDocKey(token, mid)) as MissionDocV3
      const visible: string[][] = []
      const b = await spawn({
        ...options,
        failSynthetic: () => {
          visible.push([stored(c.id).runs[0]!.status, stored(p.id).nodes[0]!.status])
          return false
        },
      })
      assert.equal((await a.callTool("mission_report", wait, p.sessionID)).waitingForChildren, true)
      now += 60_000
      a.automations.delete(id)
      b.automations.delete(id)
      const pass = await a.callTool("codenomad_mission_tick", args, sid, id)
      const store = harnessStore(b, c)
      const runtime = new MissionRuntimeV3(b.ctx, store, { now: () => now })
      const active = { ...a.goals.get(sid)!, updatedAt: ++now }
      a.goals.set(sid, active)
      const update = store.update.bind(store)
      let injected = false
      store.update = async (missionID, expected, mutate, updateMode, worker) => {
        if (!injected && missionID === c.id) {
          injected = true
          a.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(++now) }
          a.goals.set(sid, null)
          await runtime.handleGoalChanged(sid, null)
          if (mode === "merged idle complete") {
            a.goals.set(sid, { ...active, status: "complete", updatedAt: now })
            await runtime.handleSessionIdle(sid, 0)
          }
        }
        return update(missionID, expected, mutate, updateMode, worker)
      }
      await runtime.handleSessionIdle(sid, 0)
      const child = stored(c.id), parent = stored(p.id)
      assert.equal(injected, true)
      assert.deepEqual([child.runs[0]!.id, child.runs[0]!.status, parent.nodes[0]!.status], [pass.runID, "completed", "completed"])
      assert.deepEqual(visible, [["completed", "completed"]])
      assert.equal(parent.autonomy?.turns, 1)
    }, options)
  })
}

for (const end of ["complete", "clear", "complete without active event"]) {
  it(`keeps ${end} and idle received during the child wake`, () => pair(async (a, spawn, now) => {
    const root = await a.callRpc("create", brief)
    const m = await a.callRpc("create", { ...brief, parentID: root.id, start: true, schedules: [daily] })
    const gate = (await read(a, root.id)).nodes[0].key
    await a.callTool("mission_task", { action: "create", key: "after", blockedBy: [gate] }, root.sessionID)
    const c = await a.callRpc("create", { ...brief, parentID: m.id })
    const b = await spawn()
    const sid = m.sessionID
    await a.callTool("mission_report", wait, sid)
    const command = a.ctx.session.command
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.text !== "resume" ? command(i) : command(i).pipe(Effect.tap(() =>
        Effect.promise(async () => {
          const active = a.goals.get(sid)!
          if (end !== "complete without active event") await b.emitGoalChanged(sid, active)
          await b.emitGoalChanged(sid, end === "clear" ? null : { ...active, status: "complete", updatedAt: now() })
          await idle(b, sid)
          a.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
        }))),
    })
    await finish(a, c.sessionID)
    const doc = await read(b, m.id)
    assert.deepEqual([doc.status, doc.runs[0].status, doc.goal.status], ["idle", "completed", end === "clear" ? undefined : "complete"])
    assert.equal((await read(b, root.id)).nodes[1].status, "ready")
  }))
}

for (const scheduled of [false, true]) for (const refused of [false, true]) {
  it(`keeps a native pause during Start (scheduled: ${scheduled}, lost acknowledgement: ${refused})`, () => pair(async (a, spawn, now) => {
    const m = await a.callRpc("create", { ...brief, start: false, schedules: scheduled ? [daily] : [] })
    const b = await spawn()
    const command = a.ctx.session.command
    const sid = m.sessionID
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.text === "clear" ? command(i) : command(i).pipe(
        Effect.tap(() => Effect.promise(async () => {
          const active = a.goals.get(sid)!
          await b.emitGoalChanged(sid, active)
          a.sessions.get(sid)!.time = { idle: DateTime.makeUnsafe(now()) }
          await b.emitGoalChanged(sid, { ...active, status: "paused", reason: "No progress", updatedAt: now() })
        })), Effect.andThen(refused ? Effect.fail(new Error("lost")) : Effect.void)),
    })
    await a.callRpc("control", { missionID: m.id, action: "start" })
    const doc = await read(a, m.id)
    assert.equal(doc.runs[0].status, scheduled ? "failed" : "running")
    assert.equal(doc.goal.status, "paused")
    assert.equal(doc.goal.armingAt, undefined)
    if (scheduled) assert.equal(a.prompts.length, 0)
  }))
}

for (const scheduled of [false, true]) {
  it(`records a clear during the final report without reopening its pass (scheduled: ${scheduled})`, () => pair(async (a, spawn) => {
    const m = await a.callRpc("create", { ...brief, start: true, schedules: scheduled ? [daily] : [] })
    const b = await spawn()
    const command = a.ctx.session.command
    Object.assign(a.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => command(i).pipe(Effect.tap(() => Effect.promise(() => b.emitGoalChanged(m.sessionID, null)))),
    })
    await finish(a, m.sessionID)
    const doc = await read(a, m.id)
    assert.deepEqual([doc.status, doc.runs[0].status, doc.goal.status], [scheduled ? "idle" : "completed", "completed", undefined])
  }))
}

it("does not settle a new pass from the previous goal during a refused arm", () => pair(async (a, spawn, now) => {
  const m = await a.callRpc("create", { ...brief, start: true, schedules: [daily] })
  const sid = m.sessionID
  const previous = a.goals.get(sid)!
  await finish(a, sid)
  const b = await spawn()
  Object.assign(a.ctx.session, {
    command: () => Effect.promise(async () => {
      await b.emitGoalChanged(sid, { ...previous, status: "complete", updatedAt: now() })
      await idle(b, sid)
    }).pipe(Effect.andThen(Effect.fail(new Error("refused")))),
  })
  await a.callRpc("control", { missionID: m.id, action: "start" })
  const doc = await read(b, m.id)
  assert.equal(doc.runs[0].status, "completed")
  assert.equal(doc.runs[1].status, "running")
}))

for (const previous of [false, true]) {
  it(`rejects idle without evidence of a refused arm taking effect (previous pass: ${previous})`, () => pair(async (a, spawn) => {
    const m = await a.callRpc("create", { ...brief, start: previous, schedules: [daily] })
    if (previous) await finish(a, m.sessionID)
    const b = await spawn()
    const initial = a.prompts.length
    Object.assign(a.ctx.session, {
      command: () => Effect.promise(() => idle(b, m.sessionID)).pipe(Effect.andThen(Effect.fail(new Error("refused")))),
    })
    await a.callRpc("control", { missionID: m.id, action: "start" })
    assert.equal((await read(a, m.id)).runs.at(-1).status, "running")
    assert.equal(a.prompts.length - initial, 1)
  }))
}

const commands = ["restart", "event", "start", "tick", "clear", "missing"]
for (const timing of ["before", "after"]) for (const callback of ["idle", "child"]) for (const action of commands) {
  it(`returns ${callback} to the peer ${timing} ${action} takes effect`, () => pair(async (a, spawn, now) => {
    const start = action !== "start" && action !== "tick"
    const p = await a.callRpc("create", { ...brief, start, schedules: [daily] })
    const c = await a.callRpc("create", { ...brief, parentID: p.id })
    const sid = p.sessionID
    const paused = { ...a.goals.get(sid)!, status: "paused" as const, reason: MISSION_GOAL_RESTART_REASON, updatedAt: now() }
    if (action === "restart") a.goals.set(sid, paused)
    if (action === "missing") a.goals.set(sid, null)
    const b = await spawn({ skipStartupReconcile: action !== "restart" && action !== "missing" })
    const command = b.ctx.session.command
    let returned: boolean | undefined
    const reenter = Effect.promise(async () => {
      returned = await beforeReturn(callback === "idle" ? idle(a, sid) : finish(a, c.sessionID))
    })
    Object.assign(b.ctx.session, {
      command: (i: Parameters<typeof command>[0]) => i.sessionID !== sid ? command(i)
        : timing === "before" ? reenter.pipe(Effect.andThen(command(i))) : command(i).pipe(Effect.tap(() => reenter)),
    })
    const initial = a.prompts.length
    if (action === "event") await b.emitGoalChanged(sid, paused)
    if (action === "start") await b.callRpc("control", { missionID: p.id, action: "start" })
    if (action === "tick") await b.callTool("codenomad_mission_tick", { missionID: p.id, scheduleID: daily.id }, sid)
    if (action === "clear") await finish(b, sid)
    await waitUntil(() => returned !== undefined)
    assert.equal(returned, true)
    if (action === "clear") {
      assert.equal(a.goals.get(sid), null)
      assert.equal((await read(b, p.id)).status, "idle")
    } else await waitUntil(() => a.goals.get(sid)?.status === "active")
    if (callback === "child") {
      if (action !== "clear") await waitUntil(() => a.prompts.slice(initial).some(msg => msg.sessionID === sid))
      assert.equal((await read(b, p.id)).nodes[0].status, "completed")
      assert.equal(a.prompts.length - initial, action === "clear" ? 0 : 1)
    }
    assert.equal(b.commands.filter(i => i.sessionID === sid).length, 1)
  }))
}

it("reconciles an idle completion delivered before the start command returns", () => pair(async (a, spawn, now) => {
  const parent = await a.callRpc("create", brief)
  const m = await a.callRpc("create", { ...brief, parentID: parent.id, schedules: [daily] })
  const b = await spawn()
  const initial = a.prompts.length
  const command = a.ctx.session.command
  let returned = false
  Object.assign(a.ctx.session, {
    command: (i: Parameters<typeof command>[0]) => command(i).pipe(Effect.tap(() => Effect.promise(async () => {
      a.goals.set(m.sessionID, { ...a.goals.get(m.sessionID)!, status: "complete", updatedAt: now() })
      returned = await beforeReturn(idle(b, m.sessionID))
    }))),
  })
  await a.callRpc("control", { missionID: m.id, action: "start" })
  assert.equal(returned, true)
  assert.equal((await read(a, m.id)).runs[0].status, "completed")
  assert.equal((await read(a, parent.id)).nodes[0].status, "completed")
  assert.equal(a.prompts.length, initial)
}))

for (const legacy of [false, true]) for (const reload of [false, true, "rename"]) {
  it(`${reload === "rename" ? "guarantees: " : ""}adopts a countdown without its creation receipt (legacy: ${legacy}, reload: ${reload})`, async () => {
    const start = 1_760_000_000_000
    let t = start, offline = true
    const h = await createMockPluginHarness({ skipStartupReconcile: true, now: () => t })
    let b = h
    try {
      const api = h.ctx.experimental.automation
      const { create, list } = api
      Object.assign(api, {
        create: (input: Parameters<typeof create>[0]) => create(input).pipe(Effect.flatMap(row => {
          Object.assign(row, { time: { created: DateTime.makeUnsafe(t) }, nextDueAt: DateTime.makeUnsafe(t + 600_000),
            trigger: { type: "at", at: new Date(t + 600_000).toISOString() } })
          return offline ? Effect.fail(new Error("lost receipt")) : Effect.succeed(row)
        })),
        list: () => offline ? Effect.fail(new Error("unavailable")) : list(),
      })
      const once = { ...daily, trigger: { type: "at", at: "in 10 minutes" } }
      const m = await h.callRpc("create", { ...brief, schedules: [once] })
      assert.equal(m.status, "paused")
      const [old] = h.automations.values()
      assert.ok(old)
      const { args } = old.action as { args: Record<string, unknown> }
      if (legacy) delete args.generation
      t += 300_000
      offline = false
      if (reload === "rename") {
        Object.assign(api, { create })
        const edited = await h.callRpc("update", { missionID: m.id, schedules: [{ ...once, name: "Renamed" }] })
        assert.equal(edited.status, "paused")
        assert.equal(edited.schedules[0].name, "Renamed")
      }
      if (reload) {
        b = await (await peer)({ now: () => t, storageData: h.storageData, goals: h.goals })
        b.sessions.set(m.sessionID, h.sessions.get(m.sessionID)!)
        Object.assign(b.ctx.experimental, { automation: api })
        await setImmediate()
      }
      await b.callRpc("control", { missionID: m.id, action: "resume" })
      if (reload !== "rename") {
        assert.deepEqual([...h.automations.keys()], [old.id])
        assert.deepEqual(h.deletedAutomations, [])
      }
      assert.equal(h.automations.size, 1)
      const [active] = h.automations.values()
      assert.deepEqual(active!.trigger, { type: "at", at: new Date(start + 600_000).toISOString() })
      const input = (active!.action as { args: Record<string, unknown> }).args
      const tick = () => b.callTool("codenomad_mission_tick", input, m.sessionID)
      assert.equal((await tick()).outcome, "skipped")
      t += 300_000
      assert.equal((await tick()).outcome, "fired")
      assert.equal((await tick()).outcome, "skipped")
      assert.equal(b.prompts.length, 1)
    } finally {
      if (b !== h) await b.dispose()
      await h.dispose()
    }
  })
}

it("does not interpret idle during a refused restart command as another request to resume", () => pair(async (a, spawn, now) => {
  const p = await a.callRpc("create", { ...brief, start: true, schedules: [daily] })
  const b = await spawn()
  let attempts = 0
  Object.assign(a.ctx.session, {
    command: () => Effect.promise(async () => {
      if (++attempts === 1) await idle(b, p.sessionID)
    }).pipe(Effect.andThen(Effect.fail(new Error("refused")))),
  })
  await a.emitGoalChanged(p.sessionID, {
    ...a.goals.get(p.sessionID)!, status: "paused", reason: MISSION_GOAL_RESTART_REASON, updatedAt: now(),
  })
  assert.equal((await read(a, p.id)).goal.status, "paused")
  assert.equal(attempts + b.commands.length, 1)
  assert.equal(b.goals.get(p.sessionID)?.status, "paused")
}))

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

it("boundary: an orphaned shell alone cannot keep its parent waiting", async () => {
  let release!: () => void, started = false
  const hold = new Promise<void>(resolve => { release = resolve })
  await pair(async (a, spawn) => {
    const p = await a.callRpc("create", brief)
    const c = await a.callRpc("create", { ...brief, parentID: p.id, schedules: [{ ...daily, kind: "shell", command: "fixture" }] })
    const pending = a.callTool("codenomad_mission_tick", { missionID: c.id, scheduleID: daily.id }, c.sessionID)
    let b: MockHarness
    try {
      await waitUntil(() => started)
      b = await spawn({ autonomous: true, storageData: structuredClone(a.storageData) })
    } finally { release(); await pending }
    // The snapshot still says running, but the command has left the shared registry.
    assert.equal((await read(b, c.id)).runs[0].status, "running")
    await idle(b, p.sessionID)
    assert.deepEqual(b.prompts.map(row => row.sessionID), [p.sessionID])
  }, { autonomous: true, runShell: async () => { started = true; await hold; return { exitCode: 0, output: "Result" } } })
})

for (const exitCode of [0, 1]) for (const mixed of [true, false]) {
  it(`boundary: a live shell owns the result and wakes its autonomous parent once (mixed: ${mixed}, exit: ${exitCode})`, async () => {
    let calls = 0, release!: () => void
    const hold = new Promise<void>(resolve => { release = resolve })
    await pair(async (a, spawn) => {
      const p = await a.callRpc("create", brief)
      const shell = { ...daily, id: "job", kind: "shell", command: "fixture" }
      const c = await a.callRpc("create", { ...brief, parentID: p.id, schedules: mixed ? [shell, daily] : [shell] })
      const b = await spawn({ autonomous: true })
      const tick = a.callTool("codenomad_mission_tick", { missionID: c.id, scheduleID: shell.id, generation: 0 },
        c.sessionID, c.schedules[0].automationID)
      let runID: string
      let result: Awaited<typeof tick>
      try {
        await waitUntil(() => calls === 1)
        const active = await read(b, c.id)
        runID = active.runs[0].id
        assert.equal(active.runs[0].shell, true)
        await idle(b, c.sessionID)
        await b.callTool("mission_report", { outcome: exitCode ? "completed" : "failed", summary: "Late" }, c.sessionID)
        assert.equal((await read(a, c.id)).runs[0].status, "running")
        for (let i = 0; i < 3; i++) await idle(b, p.sessionID)
        const parent = await read(a, p.id)
        assert.deepEqual([parent.autonomy.phase, parent.autonomy.turns, parent.autonomy.stalls], ["children", 0, 0])
        assert.deepEqual(parent.autonomy.waiting, [c.id])
        assert.equal(parent.nodes[0].status, "running")
        assert.equal(a.prompts.length + b.prompts.length, 1)
      } finally { release(); result = await tick }
      await b.emitToolSuccess(c.sessionID)
      await setImmediate()
      const parent = await read(b, p.id), child = await read(b, c.id)
      const outcome = exitCode ? "failed" : "completed"
      assert.deepEqual([calls, child.launches, result.runID, child.runs[0].status, child.runs[0].summary], [1, 1, runID, outcome, "Result"])
      assert.deepEqual([parent.nodes[0].status, parent.autonomy.phase, parent.autonomy.turns, parent.autonomy.stalls],
        [outcome, "working", 1, 0])
      assert.deepEqual([...a.prompts, ...b.prompts].map(row => row.sessionID), [p.sessionID, p.sessionID])
      assert.equal(a.commands.length + b.commands.length, 0)
    }, { autonomous: true, runShell: async () => { calls++; await hold; return { exitCode, output: "Result" } } })
  })
}

for (const mode of ["startup", "resume first", "live peer"]) {
  it(`verified: a paused child publishes its one-shot shell outcome without replay (${mode})`, async () => {
    let release!: () => void, started = false, calls = 0, now = 1_760_000_000_000
    const gate = new Promise<void>(resolve => { release = resolve })
    const options = { autonomous: true, now: () => now, runShell: async () => {
      calls++
      started = true
      await gate
      return { exitCode: 0, output: "Done" }
    } }
    const a = await createMockPluginHarness({ ...options, skipStartupReconcile: true })
    let b: MockHarness | undefined
    try {
      const p = await a.callRpc("create", brief)
      const c = await a.callRpc("create", { ...brief, parentID: p.id, schedules: [
        { ...daily, kind: "shell", command: "fixture", trigger: { type: "at", at: "in 1 minute" } },
      ] })
      const id = c.schedules[0].automationID
      const tick = (h: MockHarness) => h.callTool("codenomad_mission_tick",
        { missionID: c.id, scheduleID: daily.id, generation: 0 }, c.sessionID, id)
      now += 60_000
      a.automations.delete(id)
      const pending = tick(a)
      await waitUntil(() => started)
      await a.callRpc("control", { missionID: c.id, action: "pause", graceful: true })
      const paused = await read(a, c.id)
      assert.equal(paused.runs[0].status, "running")
      // Capture the durable state before the native result. Drain the original
      // process against its own copy so its live reservation is gone on restart.
      const live = mode === "live peer"
      const storageData = live ? a.storageData : structuredClone(a.storageData)
      if (!live) {
        release()
        await pending
        await a.dispose()
      }
      let observed = false
      b = await (await peer)({ ...options, storageData, sessions: a.sessions, skipStartupReconcile: mode === "resume first",
        failStorageGet: key => { if (key.endsWith(`/${c.id}`)) observed = true; return false } })
      if (mode !== "resume first") {
        await waitUntil(() => observed, 600)
        await setImmediate()
        const current = await read(b, c.id)
        assert.equal(current.status, "paused")
        assert.equal(current.runs[0].status, live ? "running" : "failed")
        assert.equal((await read(b, p.id)).nodes[0].status, live ? "blocked" : "failed")
      }
      if (live) { release(); await pending }
      await b.callRpc("control", { missionID: c.id, action: "resume" })
      assert.equal((await tick(b)).outcome, "skipped")
      const child = await read(b, c.id)
      assert.equal(child.runs[0].id, paused.runs[0].id)
      assert.equal(child.runs[0].status, live ? "completed" : "failed")
      assert.equal((await read(b, p.id)).nodes[0].status, live ? "completed" : "failed")
      assert.deepEqual([calls, child.launches, child.runs.length, b.automations.size, b.commands.length], [1, 1, 1, 0, 0])
      assert.ok(!b.prompts.some(row => row.sessionID === c.sessionID))
      await finish(b, p.sessionID)
      assert.equal((await read(b, p.id)).status, "completed")
    } finally { release(); await b?.dispose(); await a.dispose() }
  })
}

for (const exitCode of [0, 1]) for (const action of ["move", "delete"]) {
  it(`links: a shell settled during pause keeps its prerequisite outcome on resume (${exitCode}, ${action})`, async () => {
    let release!: () => void, started = false, calls = 0
    const gate = new Promise<void>(resolve => { release = resolve })
    await pair(async (a, spawn) => {
      const p = await a.callRpc("create", brief)
      const c = await a.callRpc("create", { ...brief, parentID: p.id, schedules: [{ ...daily, kind: "shell", command: "fixture" }] })
      const key = (await read(a, p.id)).nodes[0].key
      await a.callTool("mission_task", { action: "create", key: "after", blockedBy: [key] }, p.sessionID)
      const b = await spawn()
      const pending = a.callTool("codenomad_mission_tick", { missionID: c.id, scheduleID: daily.id }, c.sessionID)
      try {
        await waitUntil(() => started)
        await b.callRpc("control", { missionID: c.id, action: "pause", graceful: true })
      } finally { release() }
      const result = await pending
      const paused = await read(b, c.id)
      assert.equal(paused.status, "paused")
      assert.equal(paused.runs[0].id, result.runID)
      assert.deepEqual((await read(b, p.id)).nodes.map((n: { status: string }) => n.status),
        exitCode ? ["failed", "pending"] : ["completed", "ready"])
      await b.callRpc("control", { missionID: c.id, action: "resume" })
      const parent = await read(b, p.id)
      assert.deepEqual(parent.nodes.map((n: { status: string }) => n.status),
        exitCode ? ["failed", "pending"] : ["completed", "ready"])
      const remove = action === "move" ? b.callRpc("update", { missionID: c.id, parentID: null })
        : b.callRpc("delete", { missionID: c.id, deleteSessions: false })
      if (exitCode) await assert.rejects(remove, /dependency/)
      else {
        await remove
        assert.deepEqual((await read(b, p.id)).nodes[0].blockedBy, [])
      }
      assert.equal(calls, 1)
      assert.ok(![...a.prompts, ...b.prompts].some(row => row.sessionID === c.sessionID))
    }, { runShell: async () => { calls++; started = true; await gate; return { exitCode, output: "result" } } })
  })
}

it("records the admitted shell failure on the same rule after pause and resume", async () => {
  let release!: () => void, started = false
  const gate = new Promise<void>(resolve => { release = resolve })
  await pair(async (a, spawn) => {
    const m = await a.callRpc("create", { ...brief, schedules: [{ ...daily, kind: "shell", command: "fixture" }] })
    const b = await spawn()
    const pending = a.callTool("codenomad_mission_tick", { missionID: m.id, scheduleID: daily.id }, m.sessionID)
    try {
      await waitUntil(() => started)
      await b.callRpc("control", { missionID: m.id, action: "pause", graceful: true })
      const resumed = await b.callRpc("control", { missionID: m.id, action: "resume" })
      assert.equal(resumed.mission.runs[0].status, "running")
    } finally { release() }
    const result = await pending
    const doc = await read(a, m.id)
    assert.deepEqual([result.outcome, doc.runs[0].status, doc.schedules[0].lastOutcome], ["failed", "failed", "failed"])
  }, { runShell: async () => { started = true; await gate; return { exitCode: 1, output: "error" } } })
})

for (const activation of ["manual", "queued"]) {
  it(`releases an obsolete repair interval on ${activation} activation`, async () => {
    let failed = false
    await pair(async (a, spawn, now) => {
      const p = await a.callRpc("create", { ...brief, start: true, schedules: [daily] })
      const c = await a.callRpc("create", { ...brief, parentID: p.id })
      const d = await a.callRpc("create", { ...brief, parentID: p.id })
      await a.callTool("mission_report", wait, p.sessionID)
      const command = a.ctx.session.command
      Object.assign(a.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => i.text === "resume"
          ? Effect.sync(() => { failed = true }).pipe(Effect.andThen(Effect.fail(new Error("refused")))) : command(i),
      })
      await finish(a, c.sessionID)
      const b = await spawn({ skipStartupReconcile: activation === "manual", deferGoalCommand: true })
      if (activation === "queued") await waitUntil(() => b.commands.some(i => i.text === "resume"))
      await b.emitGoalChanged(p.sessionID, { ...a.goals.get(p.sessionID)!, status: "active", reason: undefined, updatedAt: now() })
      await idle(b, p.sessionID)
      assert.equal((await read(b, p.id)).goal.status, "active")
      assert.equal(b.prompts.length, 0)
      assert.equal((await finish(b, d.sessionID)).notifiedParent, true)
      assert.equal(b.prompts.length, 1)
    }, { failGoalRead: () => { const once = failed; failed = false; return once } })
  })
}

for (const delivered of [false, true]) {
  it(`checks delivery after losing the resume readback across reload (delivered: ${delivered})`, async () => {
    let offline = false
    await pair(async (a, spawn) => {
      const p = await a.callRpc("create", { ...brief, start: true, schedules: [daily] })
      const c = await a.callRpc("create", { ...brief, parentID: p.id })
      await a.callTool("mission_report", wait, p.sessionID)
      const command = a.ctx.session.command
      Object.assign(a.ctx.session, {
        command: (i: Parameters<typeof command>[0]) => i.text !== "resume" ? command(i) : command(i).pipe(
          Effect.andThen(Effect.sync(() => { offline = true })), Effect.andThen(Effect.fail(new Error("lost")))),
      })
      await finish(a, c.sessionID)
      offline = false
      const active = a.goals.get(p.sessionID)!
      const b = await spawn({ skipStartupReconcile: false })
      let checked = false
      Object.assign(b.ctx.session, { context: () => Effect.sync(() => {
        checked = true
        return delivered ? [{ type: "synthetic", metadata: { goalID: active.id }, time: { created: DateTime.makeUnsafe(active.updatedAt) } }] : []
      }) })
      await b.emitGoalChanged(p.sessionID, active)
      await idle(b, p.sessionID)
      assert.equal(checked, true)
      assert.equal(b.prompts.length, delivered ? 0 : 1)
      assert.equal(b.commands.some(i => i.text === "resume"), false)
    }, { failGoalRead: () => offline })
  })
}

for (const mode of ["anonymous", "ABA", "legacy", "retired one-shot", "already paused", "reactivated", "missed child idle"]) {
  it(`discards an old native invocation before any pass effects (${mode})`, () => pair(async (h, _spawn, now) => {
    const parent = mode === "missed child idle" && await h.callRpc("create", brief)
    const schedule = mode === "retired one-shot" ? { ...daily, trigger: { type: "at", at: "in 1 minute" } } : daily
    const m = await h.callRpc("create", { ...brief, schedules: [schedule], ...(parent && { parentID: parent.id, start: true }) })
    const rule = (doc: typeof m) => h.automations.get(doc.schedules[0].automationID)!
    const bare = { missionID: m.id, scheduleID: daily.id }
    const tick = (r: ReturnType<typeof rule>) => h.callTool("codenomad_mission_tick",
      parent ? bare : (r.action as { args: Record<string, unknown> }).args, m.sessionID, parent ? r.id : undefined)
    const old = rule(m)
    if (["legacy", "retired one-shot", "already paused"].includes(mode)) {
      old.action = { ...old.action as object, args: bare }
      if (mode !== "legacy") h.automations.clear()
      if (mode === "already paused") await h.callRpc("control", { missionID: m.id, action: "pause" })
    }
    if (parent) await h.callTool("mission_report", wait, parent.sessionID)
    const update = (every: string) => h.callRpc("update", {
      missionID: m.id, schedules: [{ ...daily, trigger: { type: "every", every } }],
    })
    if (mode === "reactivated") {
      await h.callRpc("control", { missionID: m.id, action: "pause" })
      await h.callRpc("control", { missionID: m.id, action: "resume" })
    } else await update("2h")
    if (mode === "already paused") await h.callRpc("control", { missionID: m.id, action: "resume" })
    if (mode === "ABA") await update("1h")
    if (parent) {
      h.goals.set(m.sessionID, { ...h.goals.get(m.sessionID)!, status: "complete", updatedAt: now() })
      h.sessions.get(m.sessionID)!.time = { idle: DateTime.makeUnsafe(now()) }
    }
    const before = await read(h, m.id)
    assert.equal((await tick(old)).outcome, "skipped")
    assert.deepEqual(await read(h, m.id), before)
    if (parent) assert.equal(h.goals.get(parent.sessionID)?.status, "paused")
    else assert.equal((await tick(rule(before))).outcome, "fired")
  }))
}
