import { fileURLToPath } from "node:url"
import { Effect } from "effect"
import { createMockPluginHarness, type MockHarness, type MockHarnessOptions } from "./test-harness"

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
export const peer = loadPeer()
export const brief = { title: "Check", objective: "Verify" }
export const wait = { outcome: "progress", summary: "Waiting", waitForChildren: true }
export const done = { outcome: "completed", summary: "Done" }
export const daily = { id: "daily", name: "Daily", kind: "mission", enabled: true, trigger: { type: "every", every: "1h" } }
export const read = async (h: MockHarness, missionID: string) => (await h.callRpc("document", { missionID })).mission
export const idle = (h: MockHarness, sessionID: string) => Effect.runPromise(h.idleHooks[0]!({ sessionID, background: [] }))
export const finish = (h: MockHarness, sid: string) => h.callTool("mission_report", done, sid)

// Release the native call even on failure, so an awaited hook cannot hang the suite.
export async function beforeReturn(callback: Promise<unknown>) {
  let timeout!: ReturnType<typeof setTimeout>
  try {
    return await Promise.race([
      callback.then(() => true),
      new Promise<false>(resolve => { timeout = setTimeout(() => resolve(false), 500) }),
    ])
  } finally { clearTimeout(timeout) }
}

export async function pair(
  run: (a: MockHarness, spawn: (options?: MockHarnessOptions) => Promise<MockHarness>, now: () => number) => Promise<void>,
  options: MockHarnessOptions = {},
) {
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
