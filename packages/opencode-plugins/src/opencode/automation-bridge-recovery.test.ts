import assert from "node:assert/strict"
import childProcess from "node:child_process"
import fs, { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { test, type TestContext } from "node:test"
import {
  automationBridgeDirectories, automationBridgeDirectory, createAutomationBridgeRegistration,
  publishAutomationBridge, requestMemoryContext, requestQuotaRetry, sendMemoryInput, setupAutomationPlugin,
} from "./automation-plugin"

const sessionID = "ses_bridge_fixture"
const quota = { model: { providerID: "fixture", id: "fixture" }, attempt: 1,
  error: { type: "provider.quota", message: "fixture" }, proposed: { retry: false } } as const
type Reply = (index: number, body: Record<string, unknown>) => Response | Promise<Response>

async function bridges(t: TestContext, count: number, reply: Reply) {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-probes-"))
  for (const key of ["LOCALAPPDATA", "XDG_RUNTIME_DIR", "WSL_DISTRO_NAME"]) {
    const saved = process.env[key]
    t.after(() => {
      if (saved === undefined) delete process.env[key]
      else process.env[key] = saved
    })
    if (key === "WSL_DISTRO_NAME") delete process.env[key]
    else process.env[key] = root
  }
  t.after(() => rm(root, { recursive: true, force: true }))
  const directory = automationBridgeDirectory()
  assert.equal(path.dirname(path.dirname(directory)), root)
  await mkdir(directory, { recursive: true })
  for (let i = 0; i < count; i++) {
    const record = createAutomationBridgeRegistration(`http://127.0.0.1:${10001 + i}`)
    record.startedAt = 1000 - i
    await writeFile(path.join(directory, `${record.startedAt}-${record.pid}-fixture${i}.json`), JSON.stringify(record))
  }
  t.mock.method(globalThis, "fetch", async (url: string, init: RequestInit) =>
    reply(Number(new URL(url).port) - 10001, JSON.parse(String(init.body))))
}

for (const kind of ["memory", "quota"] as const) {
  test(`${kind} requires a conclusive ownership probe from the second live backend`, async t => {
    const refused = () => kind === "memory" ? Response.json({ code: "invalid", owned: false }, { status: 400 })
      : Response.json({ error: "Session is not owned by this CodeNomad instance", owned: false }, { status: 404 })
    const dispatches: number[] = []
    const owner = () => Response.json({ result: { available: true } })
    let second = refused
    await bridges(t, 2, (index, body) => {
      if (body.mode === `${kind}-probe`) return index === 0 ? owner() : second()
      dispatches.push(index)
      return Response.json({ result: kind === "memory" ? { entries: [] } : { decision: "keep" } })
    })
    const invoke = async (failure?: "conflict" | "unreadable") => {
      if (kind === "memory") {
        const result = sendMemoryInput(sessionID, { action: "list", scope: "global" })
        if (failure) await assert.rejects(result, { code: failure })
        else assert.deepEqual(await result, { entries: [] })
      } else {
        const result = await requestQuotaRetry(sessionID, quota)
        assert.deepEqual(result, failure ? undefined : { decision: "keep" })
      }
      return dispatches.splice(0)
    }
    assert.deepEqual(await invoke(), [0], "the other backend explicitly refused ownership")
    second = owner
    assert.deepEqual(await invoke("conflict"), [], "both backends own the session")
    for (second of [
      () => Response.json({ code: "invalid" }, { status: 400 }),
      () => Response.json({ error: "Session is not owned by this CodeNomad instance" }, { status: 404 }),
      () => Response.json({ code: "unreadable" }, { status: 503 }),
      () => Response.json({ error: "Session not found" }, { status: 404 }),
      () => Response.json({ result: {} }),
      () => { throw new Error("transport lost") },
    ]) assert.deepEqual(await invoke("unreadable"), [], "a failed probe cannot establish a single owner")
  })
}

test("memory context distinguishes unanimous refusals from an unavailable backend", async t => {
  let unavailable = false
  await bridges(t, 2, index => unavailable && index === 1
    ? Response.json({ code: "unreadable" }, { status: 503 })
    : Response.json({ code: "invalid", owned: false }, { status: 400 }))
  assert.deepEqual(await requestMemoryContext(sessionID), { supported: true, value: null })
  unavailable = true
  await assert.rejects(requestMemoryContext(sessionID), { code: "unreadable" })
})

for (const failure of ["denied registration", "malformed registration", "invalid file type", "overflow",
  "WSL discovery", "WSL missing tool", "WSL directory"]) {
  test(`incomplete registry prevents all memory and quota dispatch: ${failure}`, async t => {
    const sent: unknown[] = []
    const wsl = failure.startsWith("WSL")
    await bridges(t, wsl ? 1 : failure === "overflow" ? 65 : 2, (index, body) => {
      if (body.mode === "memory-probe" || body.mode === "quota-probe") {
        if (index === 0) return Response.json({ result: { available: true } })
        return body.mode === "memory-probe" ? Response.json({ code: "invalid", owned: false }, { status: 400 })
          : Response.json({ error: "Session is not owned by this CodeNomad instance", owned: false }, { status: 404 })
      }
      sent.push(body.mode)
      return Response.json({ result: { decision: "keep" } })
    })
    const directory = automationBridgeDirectory()
    const file = path.join(directory, `999-${process.pid}-fixture1.json`)
    const denied = Object.assign(new Error("fixture"), { code: "EACCES" })
    const platform = Object.getOwnPropertyDescriptor(process, "platform")!
    t.after(() => {
      t.mock.restoreAll()
      Object.defineProperty(process, "platform", platform)
    })
    let injected = false
    if (failure === "denied registration") {
      const { open } = fs
      t.mock.method(fs, "open", async (...args: Parameters<typeof open>) => {
        if (args[0] === file) { injected = true; throw denied }
        return open(...args)
      })
    } else if (failure === "malformed registration") {
      await writeFile(file, "{")
    } else if (failure === "invalid file type") {
      await rm(file)
      await mkdir(file)
    } else if (wsl) {
      const { opendir } = fs
      Object.defineProperty(process, "platform", { value: "linux" })
      process.env.WSL_DISTRO_NAME = `fixture-${failure}`
      t.mock.method(childProcess, "execFile", (name: string, _args: unknown, _options: unknown,
        done: (err: Error | null, output: string) => void) => {
        if (failure === "WSL discovery") { injected = true; return done(denied, "") }
        if (failure === "WSL missing tool" && name === "wslpath") {
          injected = true
          return done(Object.assign(new Error("missing wslpath"), { code: "ENOENT" }), "")
        }
        done(null, name === "cmd.exe" ? "LOCALAPPDATA=C:\\Local\r\n" : "/windows/Local\n")
      })
      t.mock.method(fs, "opendir", async (dir: string) => {
        if (dir === automationBridgeDirectory()) return opendir(directory)
        injected = true
        throw denied
      })
    }
    const outcomes = await Promise.allSettled([
      sendMemoryInput(sessionID, { action: "list", scope: "global" }),
      requestMemoryContext(sessionID),
      requestQuotaRetry(sessionID, quota),
    ])
    if (failure === "denied registration" || wsl) assert(injected)
    assert.deepEqual(sent, [])
    assert.deepEqual(outcomes.map(result => result.status === "rejected" ? result.reason.code : result.value),
      ["unreadable", "unreadable", undefined])
  })
}

async function desktopTools() {
  const tools = new Map<string, (input: unknown, ctx: { sessionID: string }) => Promise<unknown>>()
  await setupAutomationPlugin({ tool: { transform: async cb => cb({ add: tool => tools.set(tool.name, tool.execute as never) }) } })
  return { inspect: tools.get("inspect")!, act: tools.get("act")! }
}

test("a restart refused before admission keeps the inspected Settings window", async t => {
  const profile = { nativeIdentity: "rune:fixture", runId: "run" }
  const settings = { windowId: "settings", windowInstance: "s1" }
  const main = { windowId: "main", windowInstance: "m1" }
  const target = "rune:fixture/run/settings/s1"
  const selected: string[] = []
  await bridges(t, 1, (_, body) => {
    if (body.mode === "developer-probe") {
      return Response.json({ result: { ...profile, available: true, ...(body.target === target ? settings : {
        windows: [{ ...main, session: "visible" }, { ...settings, session: "elsewhere" }],
      }) } })
    }
    if (body.mode === "developer-restart") {
      return Response.json({ error: "Select the main Rune window before restarting CodeNomad" }, { status: 409 })
    }
    const window = body.target === target || body.pin === "pin-settings" ? settings : main
    selected.push(window.windowId)
    return Response.json({ result: {
      context: window, pin: `pin-${window.windowId}`, target: { title: window.windowId, url: "about:blank" },
      snapshot: "", collapsed: 0, diagnostics: [],
    } })
  })
  const { inspect, act } = await desktopTools()
  await inspect({ target }, { sessionID })
  await assert.rejects(act({ action: "restart" }, { sessionID }), /Select the main Rune window/)
  await inspect({}, { sessionID })
  assert.deepEqual(selected, ["settings", "settings"])
})

test("remote windows need a choice between computers, and a window of this one comes first", async t => {
  const row = (run: string, session: string, computer?: string) => ({ windowId: "main", focused: false, session,
    target: `rune:fixture/${run}/main`, ...(computer && { remote: true, computer }) })
  let windows = [row("studio", "visible", "Studio"), row("laptop", "visible", "Laptop")]
  await bridges(t, 1, async (_, body) => {
    if (body.mode === "developer-probe") {
      const chosen = windows.find(window => window.target === body.target)
      return Response.json({ result: { available: true, nativeIdentity: "rune:fixture", windowId: "main",
        runId: String((chosen ?? windows[0]).target).split("/")[1], windows } })
    }
    const chosen = windows.find(window => window.target === body.target)!
    return Response.json({ result: { context: { windowId: "main", instanceId: null, sessionId: null }, pin: "pin",
      ...(chosen.computer && { computer: chosen.computer }),
      target: { title: String(chosen.target), url: "about:blank" }, snapshot: "", collapsed: 0, diagnostics: [] } })
  })
  const { inspect } = await desktopTools()
  await assert.rejects(inspect({}, { sessionID }), { code: "ambiguous-target" })
  const listed = JSON.parse(String((await inspect({ targets: true }, { sessionID }) as { content: unknown }).content))
  assert.deepEqual(listed.targets.map((window: { computer: string }) => window.computer), ["Studio", "Laptop"])
  const remote = await inspect({ target: listed.targets[1].target }, { sessionID }) as { content: unknown }
  assert.match(String(remote.content), /on another computer \(Laptop\)/)
  windows = [...windows, row("own", "elsewhere")]
  const own = await inspect({}, { sessionID: "ses_other" }) as { content: unknown }
  assert.match(String(own.content), /rune:fixture\/own\/main/)
  assert.doesNotMatch(String(own.content), /another computer/)
  windows = Array.from({ length: 20 }, (_, index) => row(`pc-${index}`, "elsewhere", `PC ${index}`))
  const many = await inspect({ targets: true }, { sessionID }) as { content: unknown }
  assert.equal(JSON.parse(String(many.content)).targets.length, 20)
})

test("an uncertain restart only reconnects and cannot reuse the old pin", async t => {
  const target = { nativeIdentity: "rune:fixture", runId: "old", windowId: "main", windowInstance: "m1" }
  const calls: unknown[] = []
  await bridges(t, 1, async (_, body) => {
    calls.push(body.mode)
    if (body.mode === "developer-probe") return Response.json({ result: { ...target, available: true } })
    if (body.mode === "developer-execute") return Response.json({ result: { context: target, pin: "old-pin" } })
    if (body.mode === "developer-restart") {
      await publishAutomationBridge(createAutomationBridgeRegistration("http://127.0.0.1:10002"))
      return Response.json({ code: "restart-outcome-unknown" }, { status: 502 })
    }
    return Response.json({ developerTarget: { ...target, runId: "new", windowInstance: "m2" },
      restartId: (body.command as { restartId: string }).restartId, windowState: "missing" })
  })
  const { inspect, act } = await desktopTools()
  await inspect({ target: "rune:fixture/old/main/m1" }, { sessionID })
  await act({ action: "restart" }, { sessionID })
  await assert.rejects(act({ action: "restart" }, { sessionID }), { code: "inspect-required" })
  assert.deepEqual(calls, ["developer-probe", "developer-execute", "developer-restart", "developer-reconnect", "developer-reconnect"])
})

test("ordinary WSL inspection retries a transient discovery failure after its cache deadline", async t => {
  const options = { platform: "linux" as const, env: { WSL_DISTRO_NAME: "fixture-transient", XDG_RUNTIME_DIR: "/linux" } }
  let now = Date.now()
  t.mock.method(Date, "now", () => now)
  let failed = false
  t.mock.method(childProcess, "execFile", (file: string, _args: string[], _options: unknown,
    done: (error: Error | null, output: string) => void) => {
    if (!failed) {
      failed = true
      return done(new Error("interop temporarily unavailable"), "")
    }
    done(null, file === "cmd.exe" ? "LOCALAPPDATA=C:\\Local\r\n" : "/windows/Local\n")
  })
  const linux = "/linux/codenomad/automation-bridges"
  assert.deepEqual(await automationBridgeDirectories(options), [linux])
  assert.deepEqual(await automationBridgeDirectories(options), [linux])
  now += 2_001
  assert.deepEqual(await automationBridgeDirectories(options), [linux, "/windows/Local/CodeNomad/automation-bridges"])
})
