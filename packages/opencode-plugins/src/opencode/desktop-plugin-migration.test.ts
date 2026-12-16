import assert from "node:assert/strict"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { test, type TestContext } from "node:test"
import { installDesktopPluginPresence } from "./desktop-plugin-installation"
import { parseManagedDesktopPluginEntry } from "./desktop-plugin-managed"
import { resolveDesktopPluginPaths } from "./desktop-plugin-paths"

function resolveHost(config: string) {
  const connection = { assertCurrent() {}, client: { config: { get: async () => [{ type: "directory", path: config }] } } }
  return resolveDesktopPluginPaths(connection as never, { kind: "host", platform: process.platform, binary: "fixture" })
}

async function migrationFixture(t: TestContext) {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), "cn-plugin-migration-"))
  const stops: Array<() => Promise<void>> = []
  const links: string[] = []
  t.after(async () => {
    for (const link of links) await fs.unlink(link)
    await Promise.all(stops.map(stop => stop()))
    await fs.rm(root, { recursive: true, force: true })
  })
  const link = async (target: string, name: string) => {
    await fs.symlink(target, name, "junction")
    links.push(name)
  }
  // Create the older backend's lease before its storage becomes part of discovery.
  const seed = async (config: string, data: string, nativeData?: string) => {
    const initial = path.join(root, "seed")
    stops.push(await installDesktopPluginPresence("codenomad", Buffer.from("old"), { config: initial, data, nativeData }))
    await fs.rename(path.join(initial, "plugins"), path.join(config, "plugins"))
  }
  return { root, stops, link, seed }
}

test("an explicit destination inside discovery is refused before any writes", async t => {
  const { root, stops } = await migrationFixture(t)
  const config = path.join(root, "opencode")
  const data = path.join(config, "storage")
  await assert.rejects(async () => stops.push(await installDesktopPluginPresence("codenomad", Buffer.from("new"), { config, data })),
    /outside the discovery root/)
  assert.deepEqual(await fs.readdir(root), [])
})

for (const [name, alias] of [["opencode", "OpenCode"], ["CNΣ", "CNσ"], ["ΟΣ", "οσ"]]) {
  test(`missing discovery root ${name} refuses storage under ${alias} before mkdir`, async t => {
    const { root } = await migrationFixture(t)
    const config = path.join(root, name)
    const data = path.join(root, alias, "storage")
    t.mock.method(fs, "mkdir", async () => { throw new Error("unexpected mkdir under discovery") })
    await assert.rejects(installDesktopPluginPresence("codenomad", Buffer.from("new"), { config, data }),
      /outside the discovery root/)
    assert.deepEqual(await fs.readdir(root), [])
  })
}

test("missing paths below physically distinct case variants remain independent", async t => {
  const { root, stops } = await migrationFixture(t)
  const first = path.join(root, "k"), second = path.join(root, process.platform === "win32" ? "\u212a" : "K")
  await fs.mkdir(first)
  if (await fs.stat(second).catch(() => undefined)) return t.skip("requires distinct parent directories")
  await fs.mkdir(second)
  const config = path.join(first, "opencode"), data = path.join(second, "OpenCode", "storage")
  stops.push(await installDesktopPluginPresence("codenomad", Buffer.from("new"), { config, data }))
  assert.equal((await fs.readdir(path.join(data, "codenomad", "presence"))).length, 1)
  assert.deepEqual(await fs.readdir(config), ["plugins"])
})

test("a watched migration destination preserves the old entry and lease", async t => {
  const { root, stops, seed } = await migrationFixture(t)
  const config = path.join(root, "opencode")
  const old = path.join(config, "old")
  await seed(config, old)
  const entry = path.join(config, "plugins", "codenomad.ts")
  const source = await fs.readFile(entry, "utf8")
  const prior = path.join(old, "codenomad", "presence")
  const leases = await fs.readdir(prior)
  const data = path.join(config, "new")
  await assert.rejects(async () => stops.push(await installDesktopPluginPresence("codenomad", Buffer.from("new"), { config, data })),
    /outside the discovery root/)
  assert.deepEqual(await fs.readdir(prior), leases)
  assert.equal(await fs.readFile(entry, "utf8"), source)
  await assert.rejects(fs.stat(data), { code: "ENOENT" })
})

test("reopening migrates storage reached through an alias of the discovery parent", async t => {
  const { root, stops, link, seed } = await migrationFixture(t)
  const parent = path.join(root, "real"), alias = path.join(root, "nested", "alias")
  const config = path.join(parent, ".codenomad")
  await fs.mkdir(config, { recursive: true })
  await fs.mkdir(path.dirname(alias))
  await link(parent, alias)
  const paths = await resolveHost(config)
  const data = path.join(alias, ".codenomad", path.basename(paths.data))
  await seed(config, data)
  const prior = path.join(data, "codenomad", "presence")
  const leases = await fs.readdir(prior)
  stops.push(await installDesktopPluginPresence("codenomad", Buffer.from("new"), paths))
  assert.deepEqual(await fs.readdir(prior), leases)
  const current = path.join(paths.data, "codenomad", "presence")
  assert.equal((await fs.readdir(current)).length, 1)
  const source = await fs.readFile(path.join(config, "plugins", "codenomad.ts"), "utf8")
  assert.deepEqual(parseManagedDesktopPluginEntry("codenomad", source, path)!.presenceDirectories, [current, prior])
})

test("a sibling redirected into discovery is refused before creating the missing storage tail", async t => {
  const { root, stops, link } = await migrationFixture(t)
  const config = path.join(root, ".codenomad")
  await fs.mkdir(config)
  const paths = await resolveHost(config)
  await fs.writeFile(path.join(config, "sentinel"), "keep")
  await link(config, path.dirname(paths.data))
  await assert.rejects(async () => stops.push(await installDesktopPluginPresence("codenomad", Buffer.from("new"), paths)),
    /outside the discovery root/)
  await assert.rejects(resolveHost(config), /outside the discovery root/)
  assert.deepEqual(await fs.readdir(config), ["sentinel"])
  assert.equal(await fs.readFile(path.join(config, "sentinel"), "utf8"), "keep")
})

test("a redirected lease directory cannot replace a working entry or add a watched lease", async t => {
  const { root, stops, link } = await migrationFixture(t)
  const config = path.join(root, "opencode")
  const paths = await resolveHost(config)
  stops.push(await installDesktopPluginPresence("codenomad", Buffer.from("old"), paths))
  const entry = path.join(config, "plugins", "codenomad.ts")
  const source = await fs.readFile(entry, "utf8")
  const presence = path.join(paths.data, "codenomad", "presence")
  const watched = path.join(config, "watched")
  await fs.rename(presence, watched)
  await link(watched, presence)
  const leases = await fs.readdir(watched)
  await assert.rejects(async () => stops.push(await installDesktopPluginPresence("codenomad", Buffer.from("new"), paths)),
    /outside the discovery root/)
  assert.deepEqual(await fs.readdir(watched), leases)
  assert.equal(await fs.readFile(entry, "utf8"), source)
})

for (const alias of [true, false]) {
  test(`reopening with POSIX path rules ${alias ? "migrates a case alias" : "retains distinct case-sensitive storage"}`, async t => {
    const { root, stops, link, seed } = await migrationFixture(t)
    // NTFS distinguishes the Kelvin sign from k even though JS lowercases both to k.
    const config = path.join(root, "k", ".CodeNomad")
    const previous = path.join(root, !alias && process.platform === "win32" ? "\u212a" : "k", ".codenomad")
    assert.equal(config.toLowerCase(), previous.toLowerCase())
    await fs.mkdir(config, { recursive: true })
    if (await fs.stat(previous).catch(() => undefined)) {
      if (!alias) return t.skip("requires a case-sensitive directory")
    } else if (alias) await link(config, previous)
    else await fs.mkdir(previous, { recursive: true })
    const watched = await fs.stat(config, { bigint: true }), old = await fs.stat(previous, { bigint: true })
    assert.equal(watched.dev === old.dev && watched.ino === old.ino, alias)
    const paths = await resolveHost(config)
    const data = path.join(previous, path.basename(paths.data))
    const bundle = Buffer.from("fixture")
    await seed(config, data)
    const prior = path.join(data, "codenomad", "presence"), leases = await fs.readdir(prior)
    // Keep real filesystem identities and use POSIX lexical comparison even on Windows.
    if (path.sep === "\\") t.mock.method(path, "relative", (from: string, to: string) =>
      path.posix.relative(from.replaceAll("\\", "/"), to.replaceAll("\\", "/")).replaceAll("/", "\\"))
    assert.ok(path.relative(config, data).startsWith(`..${path.sep}`))
    stops.push(await installDesktopPluginPresence("codenomad", bundle, paths))
    const entry = path.join(config, "plugins", "codenomad.ts")
    const source = await fs.readFile(entry, "utf8")
    const current = path.join(paths.data, "codenomad", "presence")
    assert.deepEqual(parseManagedDesktopPluginEntry("codenomad", source, path)!.presenceDirectories,
      alias ? [current, prior] : [prior])
    assert.equal((await fs.readdir(alias ? current : prior)).length, alias ? 1 : 2)
    await stops.pop()!()
    assert.deepEqual(await fs.readdir(prior), leases)
  })
}

for (const [count, includesDestination] of [[7, false], [8, false], [8, true]] as const) {
  test(`migrating ${count} presence paths ${includesDestination ? "including" : "excluding"} the destination preserves leases`, async t => {
    const { root, stops, seed } = await migrationFixture(t)
    const config = path.join(root, "opencode")
    const data = path.join(root, "outside")
    const entry = path.join(config, "plugins", "codenomad.ts")
    const bundle = Buffer.from("export const desktopPlugin = () => ({})")
    await seed(config, path.join(config, "0"))
    const dirs = Array.from({ length: count }, (_, i) => path.join(config, String(i), "codenomad", "presence"))
    const destination = path.join(data, "codenomad", "presence")
    if (includesDestination) dirs[count - 1] = destination
    const leases = await fs.readdir(dirs[0])
    const old = (await fs.readFile(entry, "utf8")).split(JSON.stringify(dirs[0])).join(JSON.stringify(dirs))
    assert.deepEqual(parseManagedDesktopPluginEntry("codenomad", old, path)!.presenceDirectories, dirs)
    await fs.writeFile(entry, old)
    const migrate = async () => stops.push(await installDesktopPluginPresence("codenomad", bundle, { config, data }))
    if (count === 8 && !includesDestination) {
      await assert.rejects(migrate, /presence/)
      assert.equal(await fs.readFile(entry, "utf8"), old, "a refused migration must preserve its input")
      await assert.rejects(fs.stat(data), { code: "ENOENT" })
    } else {
      await migrate()
      const source = await fs.readFile(entry, "utf8")
      assert.deepEqual(parseManagedDesktopPluginEntry("codenomad", source, path)!.presenceDirectories,
        [destination, ...dirs.filter(dir => dir !== destination)])
      await migrate()
      assert.equal(await fs.readFile(entry, "utf8"), source)
      assert.equal((await fs.readdir(destination)).length, 2)
    }
    assert.deepEqual(await fs.readdir(dirs[0]), leases)
  })
}

test("a native path that would overflow the discovery reader leaves the existing entry intact", async t => {
  const { root, stops, seed } = await migrationFixture(t)
  const config = path.join(root, "opencode")
  const entry = path.join(config, "plugins", "codenomad.ts")
  const bundle = Buffer.from("fixture")
  const data = path.join(config, "watched")
  await seed(config, data, "/watched")
  const old = await fs.readFile(entry, "utf8")
  await assert.rejects(async () => stops.push(await installDesktopPluginPresence("codenomad", bundle, {
    config, data: path.join(root, "outside"), nativeData: `/${"é".repeat(9000)}`,
    resolveNativePath: async native => ({ native, host: path.join(data, "codenomad") }),
  })), /size limit/)
  assert.equal(await fs.readFile(entry, "utf8"), old)
})

for (const name of ["opencode", ".codenomad", ".CodeNomad"]) {
  test(`host keeps lease heartbeats outside a discovery root named ${name}`, async t => {
    const { root } = await migrationFixture(t)
    const directory = path.join(root, name) + path.sep
    const paths = await resolveHost(directory)
    assert.equal(path.dirname(paths.data), path.join(path.dirname(directory), name === "opencode" ? ".codenomad" : ".codenomad-plugins"))
  })
}
