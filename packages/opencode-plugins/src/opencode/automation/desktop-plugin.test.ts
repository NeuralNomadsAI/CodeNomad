import assert from "node:assert/strict"
import { test } from "node:test"
import { mkdtemp, mkdir, readFile, readdir, rename, rm, utimes, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import type { Plugin } from "@opencode/plugin"
import { desktopPlugin } from "./desktop-plugin"
import { installDesktopPluginPresence } from "../desktop-plugin-installation"
import { PRESENCE_EXPIRY_MS, PRESENCE_INTERVAL_MS } from "../desktop-plugin-presence"
import { followPresence } from "../desktop-plugin-presence"

test("all unified tools follow independent backend leases, expiry, and unload", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-browser-presence-"))
  const paths = { config: path.join(root, "config"), data: path.join(root, "data") }
  const leases = path.join(paths.data, "automation", "presence")
  const bundle = Buffer.from("export const desktopPlugin = () => ({ id: 'fixture' })")
  const tools = new Set<string>()
  const skills = new Set<string>()
  let registrations = 0
  const registry = (values: Set<string>) => {
    const callbacks = new Set<(editor: unknown) => void>()
    const reload = async () => {
      values.clear()
      for (const callback of callbacks) callback({ add: (value: { name: string }) => values.add(value.name) })
    }
    return { reload, transform: async (callback: (editor: unknown) => void) => {
      callbacks.add(callback)
      await reload()
      registrations++
      return { dispose: async () => { callbacks.delete(callback); await reload() } }
    } }
  }
  const request = { sessionID: "ses_fixture", system: [] as { type: "text", text: string }[], messages: [], options: { claudeCodeInstructions: "Existing instructions" } }
  const changes: string[] = []
  const hooks: { context?: (event: typeof request) => Promise<void> } = {}
  const ctx = { tool: registry(tools), skill: registry(skills), session: {
    hook: async (_name: string, callback: NonNullable<typeof hooks.context>) => {
      hooks.context = callback
      return { dispose() { delete hooks.context } }
    },
    instructions: { entry: { put: async ({ value }: { value: string }) => { changes.push(value) } } },
  } } as unknown as Plugin.Context
  let first: (() => Promise<void>) | undefined
  let second: (() => Promise<void>) | undefined
  let stop: Plugin.Cleanup | void = undefined
  const until = async (predicate: () => boolean) => {
    for (let i = 0; i < 100 && !predicate(); i++) await delay(100)
    assert(predicate())
  }
  try {
    stop = await desktopPlugin(leases).setup(ctx)
    assert.equal(tools.size, 0)
    first = await installDesktopPluginPresence("automation", bundle, paths)
    await until(() => tools.size === 3)
    assert.deepEqual([...tools].sort(), ["act", "inspect", "screenshot"])
    assert.equal(skills.size, 0)
    assert(hooks.context)
    await hooks.context(request)
    assert.match(request.options.claudeCodeInstructions, /^Existing instructions\n\n<context key="codenomad\.browser">/)
    const current = request.system[0].text
    const legacyOpen = "tabs.list/open and navigate/back/forward/reload are supported; open and navigate accept credential-free HTTP(S) URLs. Use tabs.open({url}) whether or not the conversation is displayed; omit focus."
    const legacyBlock = (top: string) => current
      .replace(/^Each desktop window.*\ntabs\.list\/open.*$/m, top)
      .replace("tabs.close on the primary preview,", "tabs.close,")
    const published = [
      legacyBlock(`A session exposes at most one visible preview. tabs.focus only returns that tab; it cannot reveal a hidden preview or switch conversations.
tabs.list/open and navigate/back/forward/reload are supported; open and navigate accept credential-free HTTP(S) URLs. Opening a preview in the background (focus: false) is unavailable.`),
      legacyBlock(`A session exposes at most one owned preview, including while its conversation is in the background. tabs.focus only returns that tab; it does not switch conversations.
${legacyOpen}`),
      legacyBlock(`Each desktop window can have at most one native preview per session. Across windows, automation prefers an available page, then an active preview, then the window it used most recently. tabs.focus only returns the selected browser tab; it does not switch conversations.
${legacyOpen}`),
    ]
    for (const [index, previous] of published.entries()) {
      assert.notEqual(previous, current)
      assert(!previous.includes("tabs.close on the primary preview"))
      request.system[0].text = previous
      await hooks.context(request)
      assert.equal(request.system[0].text, current)
      assert.equal(changes.length, index + 2)
    }
    const custom = published[0].replace("visible preview.", "custom preview.")
    request.system[0].text = custom
    await hooks.context(request)
    assert.equal(request.system[0].text, custom)
    assert.equal(changes.length, published.length + 1)
    const nearMatch = published[2].replace("tabs.close,", "tabs.close on the primary preview,")
    request.system[0].text = nearMatch
    await hooks.context(request)
    assert.equal(request.system[0].text, nearMatch)
    assert.equal(changes.length, published.length + 1)
    const source = await readFile(path.join(paths.config, "plugins", "codenomad-automation.ts"), "utf8")
    assert(!source.includes("node_modules"))
    second = await installDesktopPluginPresence("automation", bundle, paths)
    await first(); first = undefined
    await delay(PRESENCE_INTERVAL_MS + 100)
    assert.equal(tools.size, 3)
    assert.equal(registrations, 1)
    await second(); second = undefined
    await until(() => tools.size === 0 && skills.size === 0)
    const stale = path.join(leases, "dead.lease")
    await writeFile(stale, "")
    await until(() => tools.size === 3)
    const expired = new Date(Date.now() - PRESENCE_EXPIRY_MS - 100)
    await utimes(stale, expired, expired)
    await until(() => tools.size === 0 && skills.size === 0)
    first = await installDesktopPluginPresence("automation", bundle, paths)
    await until(() => tools.size === 3)
    await stop?.(); stop = undefined
    assert.equal(tools.size, 0)
    assert.equal(skills.size, 0)
    assert.equal((await readdir(path.join(paths.data, "automation"))).filter(name => name.endsWith(".mjs")).length, 1)
  } finally {
    await stop?.(); await first?.(); await second?.()
    await rm(root, { recursive: true, force: true })
  }
})

test("browser installation preserves user-authored and empty entries", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-browser-user-"))
  const plugins = path.join(root, "plugins")
  try {
    await mkdir(plugins)
    const entry = path.join(plugins, "codenomad-automation.ts")
    for (const source of ["// User browser integration", ""]) {
      await writeFile(entry, source)
      await assert.rejects(installDesktopPluginPresence("automation", Buffer.from("fixture"), { config: root, data: path.join(root, "data") }), /not managed/)
      assert.equal(await readFile(entry, "utf8"), source)
    }
  } finally { await rm(root, { recursive: true, force: true }) }
})

test("WSL discovery entry uses native URLs and lease paths, not host UNC paths", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-browser-wsl-"))
  const config = path.join(root, "config")
  let cleanup: (() => Promise<void>) | undefined
  try {
    cleanup = await installDesktopPluginPresence("automation", Buffer.from("fixture"), {
      config, data: path.join(root, "data"), nativeData: "/home/fixture/user data/codenomad",
    })
    const source = await readFile(path.join(config, "plugins", "codenomad-automation.ts"), "utf8")
    assert.match(source, /file:\/\/\/home\/fixture\/user%20data\/codenomad\/automation\/[a-f\d]+\.mjs/)
    assert.match(source, /desktopPlugin\("\/home\/fixture\/user data\/codenomad\/automation\/presence"\)/)
    assert(!source.includes(root))
  } finally { await cleanup?.(); await rm(root, { recursive: true, force: true }) }
})

test("installation upgrades only the recognizable generated automation shim in the selected namespace", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-automation-upgrade-"))
  const config = path.join(root, "config")
  let cleanup: (() => Promise<void>) | undefined
  try {
    await mkdir(path.join(config, "plugins"), { recursive: true })
    const entry = path.join(config, "plugins", "codenomad-automation.ts")
    await writeFile(entry, 'export { default } from "file:///C:/CodeNomad/resources/server/dist/opencode/automation-plugin.js"\n')
    cleanup = await installDesktopPluginPresence("automation", Buffer.from("fixture"), { config, data: path.join(root, "data") })
    assert.match(await readFile(entry, "utf8"), /^\/\/ Managed by CodeNomad: automation lifecycle v1/)
  } finally { await cleanup?.(); await rm(root, { recursive: true, force: true }) }
})

test("a new storage default retains existing managed leases for older backends", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-plugin-storage-upgrade-"))
  const disposals: Array<() => Promise<void>> = []
  try {
    for (const feature of ["automation", "session-pruning"] as const) {
      const config = path.join(root, "config")
      const data = path.join(root, "previous-data-root")
      const old = await installDesktopPluginPresence(feature, Buffer.from("old bundle"), { config, data })
      disposals.push(old)
      const latest = await installDesktopPluginPresence(feature, Buffer.from("new bundle"), {
        config, data: path.join(config, ".codenomad"),
      })
      disposals.push(latest)
      const leases = path.join(data, feature, "presence")
      assert.equal((await readdir(leases)).length, 2)
      const source = await readFile(path.join(config, "plugins", `codenomad-${feature}.ts`), "utf8")
      assert(source.includes(JSON.stringify(leases)))
      await latest()
      assert.equal((await readdir(leases)).length, 1, "Closing the new backend retains the old backend's presence")
      await assert.rejects(readdir(path.join(config, ".codenomad", feature)), { code: "ENOENT" })
    }
  } finally {
    await Promise.all(disposals.map(dispose => dispose()))
    await rm(root, { recursive: true, force: true })
  }
})

test("watched-root storage migrates heartbeats without losing a live older backend", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "codenomad-watched-presence-"))
  const config = path.join(root, "config")
  const oldData = path.join(config, ".codenomad")
  const data = path.join(root, "unwatched-data")
  const entry = path.join(config, "plugins", "codenomad-automation.ts")
  const oldLeases = path.join(oldData, "automation", "presence")
  const newLeases = path.join(data, "automation", "presence")
  const disposals: Array<() => Promise<void>> = []
  let stop: (() => Promise<void>) | undefined
  try {
    const seed = path.join(root, "seed")
    const old = await installDesktopPluginPresence("automation", Buffer.from("old bundle"), { config: seed, data: oldData })
    disposals.push(old)
    await rename(path.join(seed, "plugins"), path.join(config, "plugins"))
    const original = await readdir(oldLeases)
    const latest = await installDesktopPluginPresence("automation", Buffer.from("new bundle"), { config, data })
    disposals.push(latest)
    const source = await readFile(entry, "utf8")
    assert(source.includes(JSON.stringify([newLeases, oldLeases])))
    assert.deepEqual(await readdir(oldLeases), original, "The new backend never writes another watched lease")
    assert.equal((await readdir(newLeases)).length, 1)
    const next = await installDesktopPluginPresence("automation", Buffer.from("new bundle"), { config, data })
    disposals.push(next)
    assert.equal(await readFile(entry, "utf8"), source, "Subsequent starts retain migration readers without rewriting the entry")
    await next(); await latest()
    let active = false
    stop = await followPresence([newLeases, oldLeases], async () => { active = true; return () => { active = false } })
    assert(active, "The older backend remains registered after both new backends close")
    await old()
    for (let i = 0; i < 40 && active; i++) await delay(100)
    assert.equal(active, false)
  } finally {
    await stop?.()
    await Promise.all(disposals.map(dispose => dispose()))
    await rm(root, { recursive: true, force: true })
  }
})
