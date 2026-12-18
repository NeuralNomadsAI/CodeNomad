import assert from "node:assert/strict"
import { setImmediate } from "node:timers/promises"
import { Effect } from "effect"
import { createMockPluginHarness, waitUntil, type MockHarnessOptions } from "./test-harness"

export const setup = async (options?: MockHarnessOptions) => {
  const h = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, ...options })
  const create = (parentID?: string) => h.callRpc("create", { title: "Test", objective: "Verify", parentID })
  const read = async (id: string) => (await h.callRpc("document", { missionID: id })).mission
  const idle = (sessionID: string) => Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
  return { h, create, read, idle }
}

export const calendarRule = { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }

export async function holdAccounting(h: Awaited<ReturnType<typeof createMockPluginHarness>>) {
  const other = await h.callRpc("create", { title: "Other", objective: "Check" })
  const { get } = h.ctx.session
  let release!: () => void, held = false
  const gate = new Promise<void>(resolve => { release = resolve })
  Object.assign(h.ctx.session, { get: (i: Parameters<typeof get>[0]) => {
    if (i.sessionID !== other.sessionID || held) return get(i)
    held = true
    return Effect.promise(() => gate).pipe(Effect.andThen(get(i)))
  } })
  const charge = (sessionID: string, input = 8) => h.emitSessionEvent("session.step.ended", { sessionID, cost: 0.1,
    tokens: { input, output: 2, reasoning: 0, cache: { read: 0, write: 0 } } })
  await Effect.runPromise(h.contextHooks[0]!({ sessionID: other.sessionID, system: [] }))
  await waitUntil(() => held)
  await charge(other.sessionID)
  return { release, charge, drain: async () => {
    await charge(other.sessionID)
    release()
    await waitUntil(() => [...h.storageData.values()].some(d => (d as any)?.id === other.id && (d as any).autonomy.tokens === 20))
    await setImmediate()
  } }
}

export async function interruptedOpening(tree = false) {
  let now = Date.now(), entered = false, hold = false
  const { h } = await setup({ now: () => ++now, failPrompt: () => {
    if (!hold) return false
    entered = true
    return "hang"
  } })
  const rule = { ...calendarRule, kind: "prompt", prompt: "Check staging logs" }
  const { id, sessionID } = await h.callRpc("create", { title: "Check", objective: "Verify", schedules: [rule] })
  const child = tree && await h.callRpc("create", { parentID: id, title: "Child", objective: "Verify", start: true, schedules: [calendarRule] })
  hold = true
  const tick = h.callTool("codenomad_mission_tick", { missionID: id, scheduleID: rule.id }, sessionID)
  try { await waitUntil(() => entered) } finally { await h.dispose() }
  await tick
  const stored = (target = id) => [...h.storageData.values()].find(d => (d as any)?.id === target) as any
  const receipt = stored().pendingInstruction
  assert.ok(receipt)
  return { id, sessionID, child, stored, receipt, options: {
    autonomous: true, storageData: h.storageData, sessions: h.sessions, now: () => ++now,
  }, advance: (delta: number) => { now += delta } }
}

export function appendCompletedShell(doc: any, marked: boolean, endedAt: number) {
  // dev appends a completed command when it returns, after a manual start.
  const startedAt = doc.runs.at(-1).startedAt - 1
  doc.runs.push({ id: "run_shell", trigger: "schedule", scheduleID: "sh", ...(marked ? { shell: true } : {}),
    status: "completed", startedAt, endedAt, summary: "ok" })
  Object.assign(doc.schedules[1], { lastTickAt: startedAt, lastRunID: "run_shell", lastOutcome: "fired" })
  delete doc.launches
}
