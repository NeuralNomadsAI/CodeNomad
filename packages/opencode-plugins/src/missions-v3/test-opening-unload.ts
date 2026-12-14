import assert from "node:assert/strict"
import { DateTime, Effect, type Schema } from "effect"
import type { OpeningAck } from "./opening-ack"
import { MissionRuntimeV3 } from "./runtime"
import { hubSlot } from "./runtime-hub"
import { openingReadKey } from "./runtime-locks"
import {
  decodeMissionDoc, missionDocKey, stripUndefined, validateMissionDocInvariants, type MissionDocV3,
} from "./schema"
import { openingDispatches } from "./store"
import { createMockPluginHarness, harnessStore, tickArgs, waitUntil, type MockHarness } from "./test-harness"

const brief = { title: "Review", objective: "Verify" }
const schedules = [{ id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1 day" } }]

export function runtimeFor(h: MockHarness, root: { projectID: string; projectCanonical: string }, now?: () => number, signal?: AbortSignal) {
  return new MissionRuntimeV3(h.ctx, harnessStore(h, root), { now, signal })
}

export function openingAcks() {
  return hubSlot("helpers.openingAcknowledgements", () => new Map<string, OpeningAck>())
}

export async function setupPendingOpening(now: () => number, withBackground: boolean) {
  const setup = await createMockPluginHarness({ autonomous: true, skipStartupReconcile: true, now })
  try {
    const root = await setup.callRpc("create", { ...brief, schedules })
    const m = await setup.callRpc("create", { ...brief, schedules, parentID: root.id })
    const sid: string = m.sessionID
    const autoID: string = m.schedules[0].automationID
    const store = harnessStore(setup, m)
    const key = missionDocKey(store.projectToken, m.id)
    const doc = () => setup.storageData.get(key) as MissionDocV3
    const put = (next: MissionDocV3) => {
      const clean = decodeMissionDoc(stripUndefined(next))
      validateMissionDocInvariants(clean)
      setup.storageData.set(key, clean as unknown as Schema.Json)
      return clean
    }
    const { prompt } = setup.ctx.session
    Object.assign(setup.ctx.session, {
      prompt: (i: Parameters<typeof prompt>[0]) => prompt(i).pipe(Effect.andThen(Effect.never)),
    })
    const tick = setup.callTool("codenomad_mission_tick", tickArgs(setup, autoID), sid, autoID)
    await waitUntil(() => setup.prompts.length === 1)
    const created = now()
    const busy = now()
    if (withBackground) {
      setup.sessions.get(sid)!.time = { busy: DateTime.makeUnsafe(busy) }
      await runtimeFor(setup, m, now).handleSessionIdle(sid, 1)
      assert.ok(doc().autonomy!.backgroundAt! > busy && busy > created)
    }
    await setup.callRpc("update", { missionID: root.id, scheduleEnabled: false })
    const { runID } = await tick
    await waitUntil(() => !!doc().pendingInstruction, 800)
    const saved = doc().pendingInstruction!
    assert.equal(saved.runID, runID)
    assert.equal(doc().status, "running")
    assert.equal(doc().acknowledgedOpeningID, undefined)
    assert.equal(openingDispatches.has(saved.messageID), false)
    return {
      root,
      m,
      sid,
      runID,
      saved,
      created,
      busy,
      key,
      projectToken: store.projectToken,
      readKey: openingReadKey(store.projectToken, m.id, saved),
      sessions: setup.sessions,
      storageData: setup.storageData,
      doc,
      put,
    }
  } finally {
    await setup.dispose()
  }
}
