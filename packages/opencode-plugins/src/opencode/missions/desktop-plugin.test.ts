import assert from "node:assert/strict"
import test from "node:test"
import { mkdtemp, mkdir, rm, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { MISSION_JOURNAL_STORAGE_PREFIX } from "../../missions/journal"
import { desktopPlugin } from "./desktop-plugin"
import type { NativeJournalRange } from "./native-journal-range"

const RETIRED = "codenomad-missions/authority-"

test("presence-owned setup registers one-time Missions without touching the retired authority namespace", async () => {
  const temporary = path.join(os.tmpdir(), "opencode")
  await mkdir(temporary, { recursive: true })
  const directory = await mkdtemp(path.join(temporary, "missions-retired-authority-"))
  await writeFile(path.join(directory, "abc.lease"), "")
  const tools: string[] = [], touched: string[] = []
  // Old stored bytes, damaged and well-formed alike, must stay unread and unchanged.
  const old = new Map<string, unknown>([[`${RETIRED}v2/namespace`, "damaged"], [`${RETIRED}v2/project/x`, { grants: [] }]])
  const values = new Map<string, unknown>(old)
  const trap = (key: string) => {
    touched.push(key)
    if (key.startsWith(RETIRED)) throw new Error(`Retired authority namespace accessed: ${key}`)
  }
  const registrations = { dispose: async () => {} }
  let snapshot: (() => Promise<unknown>) | undefined
  let rangeReads = 0
  let requestRange: NativeJournalRange | undefined
  const range: NativeJournalRange = {
    listRanges: async () => { rangeReads++; return { missionIDs: [], stray: 0 } },
    readOrdered: async () => assert.fail("no mission ranges"),
    readEvent: async () => assert.fail("no events"),
  }
  try {
    const cleanup = await desktopPlugin(directory, undefined, undefined, () => requestRange).setup({
      location: { directory: directory, project: { id: "owned-project", canonical: directory } },
      storage: {
        get: async (key: string) => { trap(key); return values.get(key) },
        set: async (key: string, value: unknown) => { trap(key); values.set(key, value) },
        remove: async (key: string) => { trap(key); values.delete(key) },
        scan: async () => assert.fail("qualified ordinary RPC must use the range reader"),
      },
      session: { hook: async () => registrations },
      rpc: { register: async (_: unknown, handlers: { snapshot(): Promise<unknown> }) => {
        snapshot = handlers.snapshot
        return { ...registrations, events: { emit: async () => {} } }
      } },
      tool: { transform: async (callback: (draft: { namespace(): void; add(input: { name: string }): void }) => void) => {
        callback({ namespace: () => {}, add: item => { tools.push(item.name) } })
        return registrations
      } },
    } as never)
    assert.equal(typeof cleanup, "function")
    try {
      assert.deepEqual(tools, ["inspect", "delegate", "revise", "report", "briefing", "interrupt", "prepare", "program", "settings", "control", "configure", "delete", "mission_calendar_run"])
      requestRange = range
      assert.deepEqual((await snapshot!() as { missions: unknown[] }).missions, [])
      assert.ok(rangeReads > 0)
    } finally { await cleanup?.() }
    assert.deepEqual(touched.filter(key => key.startsWith(RETIRED)), [], "no retired namespace read, create or repair")
    assert.ok(touched.every(key => key.startsWith(`${MISSION_JOURNAL_STORAGE_PREFIX}/`) || key === MISSION_JOURNAL_STORAGE_PREFIX
      || key.startsWith("codenomad-missions/registered-v1/")), touched.join(", "))
    for (const [key, value] of old) assert.deepEqual(values.get(key), value)
    assert.equal([...values.keys()].filter(key => key.startsWith(RETIRED)).length, old.size, "nothing created under the old namespace")
  } finally { await rm(directory, { recursive: true, force: true }) }
})

test("the calendar tool accepts only an Automation run of a calendar carrier", async () => {
  const directory = await mkdtemp(path.join(os.tmpdir(), "opencode", "missions-calendar-caller-"))
  const tools = new Map<string, any>(), registration = { dispose: async () => {} }, removed: string[] = []
  const metadata = new Map<string, Record<string, unknown>>([["ses_plain", {}], ["ses_carrier", { "codenomad.mission-calendar": { version: 1 } }]])
  const cleanup = await desktopPlugin(directory).setup({ location: { directory, project: { id: "project", canonical: directory } },
    // Registered when the service stopped, but nothing is running: this activation stays unregistered and forgets the key.
    storage: { get: async (key: string) => key.startsWith("codenomad-missions/registered-v1/") ? true : undefined, set: async () => assert.fail("No write"),
      remove: async (key: string) => { removed.push(key) }, scan: async () => ({ entries: [] }) },
    session: { get: async ({ sessionID }: { sessionID: string }) => ({ id: sessionID, projectID: "project", location: { directory }, metadata: metadata.get(sessionID) }),
      hook: async () => registration },
    rpc: { register: async () => assert.fail("No backend and no run: Missions stays unregistered") },
    tool: { transform: async (callback: any) => { callback({ namespace() {}, add: (tool: any) => tools.set(tool.name, tool) }); return registration } },
  } as never)
  try {
    const run = (sessionID: string, messageID: string) => tools.get("mission_calendar_run").execute({ objective: "Review", template: "custom" },
      { sessionID, messageID, id: "call", progress: async () => {} })
    assert.equal(removed.length, 1)
    assert.match(removed[0]!, /^codenomad-missions\/registered-v1\//)
    await assert.rejects(run("ses_plain", "msg_aut_01ABC_1"), /^Error: mission-calendar-caller$/)
    await assert.rejects(run("ses_carrier", "msg_typed_by_a_model"), /^Error: mission-calendar-caller$/)
    await assert.rejects(run("ses_carrier", "msg_aut_01ABC_1_send"), /^Error: mission-calendar-caller$/)
  } finally { await cleanup?.(); await rm(directory, { recursive: true, force: true }) }
})

test("transient snapshot error at boot retains registered-v1 instead of clearing it", async () => {
  const temporary = path.join(os.tmpdir(), "opencode")
  await mkdir(temporary, { recursive: true })
  const directory = await mkdtemp(path.join(temporary, "missions-boot-transient-"))
  const removed: string[] = [], registration = { dispose: async () => {} }
  let registeredRpc = 0
  const cleanup = await desktopPlugin(directory).setup({
    location: { directory, project: { id: "project", canonical: directory } },
    storage: {
      get: async (key: string) => key.startsWith("codenomad-missions/registered-v1/") ? true : undefined,
      set: async () => {},
      remove: async (key: string) => { removed.push(key) },
      scan: async () => { throw new Error("transient storage busy") },
    },
    session: { hook: async () => registration },
    rpc: { register: async () => { registeredRpc++; return { ...registration, events: { emit: async () => {} } } } },
    tool: { transform: async () => registration },
  } as never)
  try {
    assert.equal(removed.filter(key => key.startsWith("codenomad-missions/registered-v1/")).length, 0)
    assert.equal(registeredRpc, 1, "transient boot read error keeps restart registration active")
  } finally { await cleanup?.(); await rm(directory, { recursive: true, force: true }) }
})

test("calendar step entering while mark(false) is in flight restores registered-v1 and prevents disposal", async () => {
  const temporary = path.join(os.tmpdir(), "opencode")
  await mkdir(temporary, { recursive: true })
  const directory = await mkdtemp(path.join(temporary, "missions-calendar-retain-race-"))
  const lease = path.join(directory, "abc.lease")
  await writeFile(lease, "")
  const tools = new Map<string, any>()
  const values = new Map<string, unknown>()
  let registeredKey: string | undefined
  let disposedRpc = 0, blockRemove = false
  let onRemoveHit!: () => void
  const removeHit = new Promise<void>(resolve => { onRemoveHit = resolve })
  let releaseRemove!: () => void
  const removeBarrier = new Promise<void>(resolve => { releaseRemove = resolve })
  let onCalendarSlotRead!: () => void
  const calendarSlotRead = new Promise<void>(resolve => { onCalendarSlotRead = resolve })
  const cleanup = await desktopPlugin(directory).setup({
    location: { directory, project: { id: "project", canonical: directory } },
    storage: {
      get: async (key: string) => {
        if (key.startsWith("codenomad-missions/calendar-v1/")) onCalendarSlotRead()
        return values.get(key)
      },
      set: async (key: string, value: unknown) => {
        if (key.startsWith("codenomad-missions/registered-v1/")) registeredKey = key
        values.set(key, value)
      },
      remove: async (key: string) => {
        if (blockRemove && key.startsWith("codenomad-missions/registered-v1/")) {
          blockRemove = false
          onRemoveHit()
          await removeBarrier
        }
        values.delete(key)
      },
      scan: async () => ({ entries: [] }),
    },
    session: {
      get: async ({ sessionID }: { sessionID: string }) => ({
        id: sessionID, projectID: "project", location: { directory }, metadata: { "codenomad.mission-calendar": { version: 1 } },
      }),
      hook: async () => ({ dispose: async () => {} }),
    },
    rpc: { register: async () => ({ dispose: async () => { disposedRpc++ }, events: { emit: async () => {} } }) },
    tool: { transform: async (callback: any) => { callback({ namespace() {}, add: (tool: any) => tools.set(tool.name, tool) }); return { dispose: async () => {} } } },
  } as never)
  try {
    assert.ok(registeredKey && values.get(registeredKey) === true)
    // Drop the backend lease so retainWithoutPresence enters mark(false) -> storage.remove.
    blockRemove = true
    await rm(lease, { force: true })
    await removeHit
    // A calendar step arrives while storage.remove (mark(false)) is in flight.
    const calendarStep = tools.get("mission_calendar_run").execute(
      { objective: "Review", template: "custom" },
      { sessionID: "ses_carrier", messageID: "msg_aut_01ABC_1", id: "call", progress: async () => {} },
    )
    await calendarSlotRead
    // Drain microtasks so registered(work) increments runs and joins presence.reconcile() before remove resolves.
    await new Promise<void>(resolve => setImmediate(resolve))
    releaseRemove()
    await assert.rejects(calendarStep, /^Error: mission-calendar-service$/)
    assert.equal(values.get(registeredKey!), true,
      "registered-v1 must be restored before the calendar step runs after an in-flight mark(false)")
    assert.equal(disposedRpc, 0, "RPC registration must not be disposed while a calendar step is active")
  } finally {
    releaseRemove?.()
    await cleanup?.()
    await rm(directory, { recursive: true, force: true })
  }
})

test("presence teardown aborts dispose when registerWithoutPresence activates mid-check", async () => {
  const { followPresence } = await import("../desktop-plugin-presence")
  const temporary = path.join(os.tmpdir(), "opencode")
  await mkdir(temporary, { recursive: true })
  const directory = await mkdtemp(path.join(temporary, "missions-presence-race-"))
  let registered = 0, disposed = 0, needWork = true, blockRetain = false
  let releaseRetain!: (value: boolean) => void
  let onRetain!: () => void
  const retainWaiting = new Promise<void>(resolve => { onRetain = resolve })
  const stop = await followPresence(
    directory,
    async () => {
      registered++
      return async () => { disposed++ }
    },
    () => {},
    async () => {
      if (!blockRetain) return true
      onRetain()
      return await new Promise<boolean>(resolve => { releaseRetain = resolve })
    },
    undefined,
    () => needWork,
  )
  try {
    assert.equal(registered, 1)
    assert.equal(disposed, 0)
    needWork = false
    blockRetain = true
    const reconcilePromise = stop.reconcile()
    await retainWaiting
    // A calendar step arrives while retainWithoutPresence is still in flight.
    needWork = true
    releaseRetain(false)
    await reconcilePromise
    assert.equal(disposed, 0, "registerWithoutPresence becoming true aborts dispose")
  } finally {
    needWork = false
    blockRetain = false
    await stop()
    await rm(directory, { recursive: true, force: true })
  }
})