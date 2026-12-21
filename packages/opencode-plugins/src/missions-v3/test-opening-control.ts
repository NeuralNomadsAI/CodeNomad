import assert from "node:assert/strict"
import { setImmediate as nextTurn } from "node:timers/promises"
import { DateTime, Effect } from "effect"
import { MissionRuntimeV3 } from "./runtime"
import { missionDocKey } from "./schema"
import { MissionStoreV3 } from "./store"
import { readSnapshots } from "./store-ownership"
import { suspendCalendar, tickArgs, waitUntil, type MockHarness } from "./test-harness"

export const brief = { title: "Review", objective: "Verify" }

export const conflict = { data: { code: "conflict" } }

export const schedules = [{ id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }]

export function holdOpening(h: MockHarness) {
  let entered!: () => void, release!: () => void
  let attempts = 0
  const waiting = new Promise<void>(resolve => { entered = resolve })
  const hold = new Promise<void>(resolve => { release = resolve })
  const prompt = h.ctx.session.prompt
  Object.assign(h.ctx.session, {
    prompt: (i: Parameters<typeof prompt>[0]) => Effect.promise(() => { attempts++; entered(); return hold }).pipe(Effect.andThen(prompt(i))),
  })
  return { waiting, release, get attempts() { return attempts } }
}

export function runtimeFor(h: MockHarness, root: { projectID: string; projectCanonical: string }, now?: () => number, signal?: AbortSignal) {
  const kv = h.ctx.storage
  const store = new MissionStoreV3({
    get: key => Effect.runPromise(kv.get(key)), set: (key, value) => Effect.runPromise(kv.set(key, value)),
    remove: key => Effect.runPromise(kv.remove(key)), scan: input => Effect.runPromise(kv.scan(input)),
  }, root.projectID, root.projectCanonical)
  return new MissionRuntimeV3(h.ctx, store, { now, signal })
}

export async function suspendedOpening(h: MockHarness, now: () => number, workBeforePause = false, beforePause?: () => void) {
  const root = await h.callRpc("create", { ...brief, schedules })
  const m = await h.callRpc("create", { ...brief, schedules, parentID: root.id })
  const sid = m.sessionID, id = m.schedules[0].automationID
  const peer = runtimeFor(h, m, now)
  const current = () => h.storageData.get(missionDocKey(peer.store.projectToken, m.id)) as any
  const { prompt } = h.ctx.session
  Object.assign(h.ctx.session, { prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(Effect.andThen(Effect.never)) })
  const tick = h.callTool("codenomad_mission_tick", tickArgs(h, id), sid, id)
  await waitUntil(() => h.prompts.length === 1)
  // Receive work before revocation, while no receipt needs recognition.
  const created = now()
  if (workBeforePause) {
    const busy = now()
    h.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(busy) }
    await peer.handleSessionIdle(sid, 1)
    assert.ok(created < busy && busy < current().autonomy.backgroundAt)
  }
  beforePause?.()
  await suspendCalendar(h, root.id)
  const { runID } = await tick
  const saved = current().pendingInstruction
  const visible = Effect.succeed([{ type: "user", id: saved.messageID,
    time: workBeforePause ? { created: DateTime.makeUnsafe(created) } : undefined }])
  Object.assign(h.ctx.session, { prompt, context: () => visible })
  const resume = () => h.callRpc("control", { missionID: root.id, action: "resume" })
  return { peer, sid, runID, saved, current, visible, resume, created }
}

export function delayOwnerScan(h: MockHarness) {
  readSnapshots.clear()
  const { scan } = h.ctx.storage
  Object.assign(h.ctx.storage, { scan: (...args: Parameters<typeof scan>) => {
    Object.assign(h.ctx.storage, { scan })
    return Effect.promise(() => nextTurn()).pipe(Effect.andThen(scan(...args)))
  } })
}
