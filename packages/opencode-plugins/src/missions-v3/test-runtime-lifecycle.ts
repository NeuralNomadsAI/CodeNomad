import assert from "node:assert/strict"
import { Effect } from "effect"
import { MissionRuntimeV3 } from "./runtime"
import { missionDocKey, type MissionDocV3 } from "./schema"
import { MissionStoreV3 } from "./store"
import { createMockPluginHarness, type MockHarness } from "./test-harness"

export const brief = { title: "Review", objective: "Check the result" }
export const final = { outcome: "completed", summary: "Done" }
export const schedules = [{ id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }]
export const delayed = { ...schedules[0], trigger: { type: "at", at: "in 10 minutes" } }

// Hold one native call for a turn so a competing request can proceed or queue behind it.
export function holdCall(h: MockHarness, name: "get" | "interrupt" | "prompt", matches: (id: string) => boolean) {
  const original = h.ctx.session[name]
  let entered!: () => void
  const waiting = new Promise<void>(resolve => { entered = resolve })
  let held = false
  Object.assign(h.ctx.session, {
    [name]: (input: Parameters<MockHarness["ctx"]["session"]["prompt"]>[0]) => {
      const effect: Effect.Effect<unknown, unknown> = original(input)
      if (held || !matches(input.sessionID)) return effect
      held = true
      return Effect.promise(() => new Promise<void>(resolve => {
        entered()
        setImmediate(resolve)
      })).pipe(Effect.andThen(effect))
    },
  })
  return waiting
}

export function createLifecycleHarness(
  now: () => number,
  failPrompt: () => boolean = () => false,
  failGoalCommand: () => boolean = () => false,
) {
  return createMockPluginHarness({
    now,
    skipStartupReconcile: true,
    failPrompt,
    failGoalCommand,
  })
}

export function storeForHarness(h: MockHarness, m: MissionDocV3) {
  return new MissionStoreV3({
    get: key => Effect.runPromise(h.ctx.storage.get(key)),
    set: (key, value) => Effect.runPromise(h.ctx.storage.set(key, value)),
    remove: key => Effect.runPromise(h.ctx.storage.remove(key)),
    scan: options => Effect.runPromise(h.ctx.storage.scan(options)),
  }, m.projectID, m.projectCanonical)
}

export function restartHarness(h: MockHarness, m: MissionDocV3, now: () => number) {
  return new MissionRuntimeV3(h.ctx, storeForHarness(h, m), { now }).reconcileStartup()
}

export function failHarnessWrite(h: MockHarness, index: number, committed = false, target?: MissionDocV3) {
  const set = h.ctx.storage.set
  const key = target && missionDocKey(storeForHarness(h, target).projectToken, target.id)
  Object.assign(h.ctx.storage, {
    set: (...args: Parameters<typeof set>) => {
      if (args[0].endsWith("/_epoch")) return set(...args)
      if (key && args[0] !== key) return set(...args)
      if (--index !== 0) return set(...args)
      Object.assign(h.ctx.storage, { set })
      return (committed ? set(...args) : Effect.void).pipe(Effect.andThen(Effect.fail(new Error("lost write"))))
    },
  })
}

// Simulate a journal missing its registration ID while keeping the
// deadline and generation. The edit itself writes them all together.
export function loseHarnessRegistration(h: MockHarness, m: MissionDocV3, index: number) {
  const key = missionDocKey(storeForHarness(h, m).projectToken, m.id)
  const stored = h.storageData.get(key) as MissionDocV3
  assert.ok(stored.schedules[index]?.automationID)
  const next = stored.schedules.map((s, i) => i === index ? { ...s, automationID: undefined } : s)
  h.storageData.set(key, JSON.parse(JSON.stringify({ ...stored, schedules: next })))
}
