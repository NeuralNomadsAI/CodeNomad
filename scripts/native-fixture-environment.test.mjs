import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import { copyFile, mkdir, mkdtemp, readFile, readdir, realpath, rm, stat, symlink, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { test } from "node:test"
import { assertNoSystemOpenCodeConfig, prepareFixtureDaemonEnvironment, prepareRustFixtureLaunch, systemOpenCodeConfigPaths } from "./native-fixture-environment.mjs"
import { fixtureJobExecutable } from "./native-fixture-job.mjs"
import { fixtureOpenCodeFetch } from "./native-fixture-location.mjs"
import { fixtureEndpoint } from "./native-fixture-proof.mjs"
import { createFixtureRoot } from "./native-fixture-root.mjs"
import { OpenCode } from "@opencode/client"

test("positional launch leaves an existing unmarked directory untouched", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "cn-unmarked-"))
  const endpoint = fixtureEndpoint((_req, res) => res.end())
  try {
    await new Promise(resolve => endpoint.listen(0, "127.0.0.1", resolve))
    const env = { CNRS_FIXTURE_URL: `http://127.0.0.1:${endpoint.address().port}/` }
    assert.throws(() => prepareRustFixtureLaunch(
      [root, path.join(root, "identity.json"), "0", "fixture"], env,
    ), /requires a previously allocated private root/)
    assert.deepEqual(await readdir(root), [])
  } finally {
    await new Promise(resolve => endpoint.close(resolve))
    await rm(root, { recursive: true, force: true })
  }
})

test("positional launch drops ambient credentials and stops Git discovery at the private root", async () => {
  const parent = await mkdtemp(path.join(os.tmpdir(), "cn-parent-repo-"))
  const endpoint = fixtureEndpoint((_req, res) => res.end())
  try {
    const root = createFixtureRoot(path.join(parent, "fixture"))
    await new Promise(resolve => endpoint.listen(0, "127.0.0.1", resolve))
    const supplied = {
      ...process.env,
      HOME: root, USERPROFILE: root,
      APPDATA: undefined, LOCALAPPDATA: undefined, ProgramData: undefined, TEMP: undefined, TMP: undefined, TMPDIR: undefined,
      XDG_CONFIG_HOME: undefined, XDG_DATA_HOME: undefined, XDG_STATE_HOME: undefined, XDG_CACHE_HOME: undefined,
      XDG_RUNTIME_DIR: undefined, CLI_CONFIG: undefined, npm_config_registry: undefined,
      CURSOR_ACCESS_TOKEN: "dummy", GH_TOKEN: "dummy", SSH_AUTH_SOCK: "dummy",
      CLI_REMOTE_CONTROL: "on",
      GIT_CEILING_DIRECTORIES: root,
      CNRS_FIXTURE_URL: `http://127.0.0.1:${endpoint.address().port}/`,
    }
    const { env } = prepareRustFixtureLaunch([root, path.join(root, "identity.json"), "0", "fixture"], supplied)
    for (const key of ["CURSOR_ACCESS_TOKEN", "GH_TOKEN", "SSH_AUTH_SOCK"]) assert.equal(env[key], undefined)
    assert.equal(env.CLI_REMOTE_CONTROL, undefined)
    const git = (cwd, env, ...args) => spawnSync("git", args, { cwd, env, windowsHide: true, encoding: "utf8" })
    const init = git(parent, env, "init", "--quiet")
    assert.equal(init.status, 0, init.stderr)
    const withoutCeiling = { ...env }
    delete withoutCeiling.GIT_CEILING_DIRECTORIES
    assert.equal(git(root, withoutCeiling, "rev-parse", "--show-toplevel").status, 0)
    assert.match(git(root, env, "rev-parse", "--show-toplevel").stderr, /not a git repository/)
  } finally {
    await new Promise(resolve => endpoint.close(resolve))
    await rm(parent, { recursive: true, force: true, maxRetries: 5 })
  }
})

test("positional launch accepts a tool directory that also contains OpenCode", async () => {
  const parent = await mkdtemp(path.join(os.tmpdir(), "cn-tool-path-"))
  const endpoint = fixtureEndpoint((_req, res) => res.end())
  const original = process.env.PATH
  try {
    const root = createFixtureRoot(path.join(parent, "fixture"))
    const tools = path.join(root, "tools")
    await mkdir(tools)
    const suffix = process.platform === "win32" ? ".exe" : ""
    for (const name of ["git", "opencode"]) await writeFile(path.join(tools, name + suffix), "", { mode: 0o700 })
    process.env.PATH = tools
    await new Promise(resolve => endpoint.listen(0, "127.0.0.1", resolve))
    const { env } = prepareRustFixtureLaunch([root, path.join(root, "identity.json"), "0", "synthetic"], {
      CNRS_FIXTURE_URL: `http://127.0.0.1:${endpoint.address().port}/`,
    })
    assert(env.CNRS_FIXTURE_TOOL_DIRS.split(path.delimiter).includes(tools))
    const [bin, ...search] = env.PATH.split(path.delimiter)
    assert.equal(path.dirname(bin), env.TEMP)
    assert(search.includes(tools))
    assert((await readdir(bin)).includes(`gh${suffix}`))
  } finally {
    if (original === undefined) delete process.env.PATH
    else process.env.PATH = original
    await new Promise(resolve => endpoint.close(resolve))
    await rm(parent, { recursive: true, force: true, maxRetries: 5 })
  }
})

test("Windows fixture launch reports how to build a missing launcher", { skip: process.platform !== "win32" }, async () => {
  const parent = await mkdtemp(path.join(os.tmpdir(), "cn-fixture-job-missing-"))
  const original = process.env.CODENOMAD_FIXTURE_JOB_EXE
  try {
    const root = createFixtureRoot(path.join(parent, "fixture"))
    process.env.CODENOMAD_FIXTURE_JOB_EXE = path.join(parent, "missing.exe")
    assert.throws(() => prepareRustFixtureLaunch([root, path.join(root, "identity.json"), "0", "synthetic"], {}),
      /cargo \+1\.99\.1 build --locked -p codenomad-host-process --bin codenomad-fixture-job/)
  } finally {
    if (original === undefined) delete process.env.CODENOMAD_FIXTURE_JOB_EXE
    else process.env.CODENOMAD_FIXTURE_JOB_EXE = original
    await rm(parent, { recursive: true, force: true, maxRetries: 5 })
  }
})

test("launchers refuse a private tool path containing the PATH delimiter", async () => {
  const parent = await mkdtemp(path.join(os.tmpdir(), "cn-fixture-path-delimiter-"))
  try {
    const root = createFixtureRoot(path.join(parent, "fixture"))
    const env = { TEMP: path.join(root, `temp${path.delimiter}split`) }
    const denied = /Fixture PATH entry contains the PATH delimiter/
    assert.throws(() => prepareFixtureDaemonEnvironment(process.execPath, root, env, root), denied)
    assert.throws(() => prepareRustFixtureLaunch([root, path.join(root, "identity.json"), "0", "synthetic"], env), denied)
  } finally { await rm(parent, { recursive: true, force: true, maxRetries: 5 }) }
})

test("the fixture SDK rejects foreign create, move, query, and terminal directories before sending", async () => {
  const parent = await mkdtemp(path.join(os.tmpdir(), "cn-fixture-sdk-"))
  try {
    const root = createFixtureRoot(path.join(parent, "fixture"))
    const foreign = await realpath(parent)
    const requests = []
    const endpoint = "http://127.0.0.1:9"
    const fetch = fixtureOpenCodeFetch(root, async request => {
      requests.push(request)
      return Response.json({ id: "ses_fixture" })
    })
    const client = OpenCode.make({ baseUrl: endpoint, fetch })
    const denied = /outside the private fixture root/
    await assert.rejects(client.session.create({ location: { directory: foreign } }), denied)
    await assert.rejects(client.session.move({ sessionID: "ses_fixture", directory: foreign }), denied)
    await assert.rejects(client.location.get({ location: { directory: foreign } }), denied)
    await assert.rejects(client.pty.create({ cwd: foreign }), denied)
    await assert.rejects(fetch(`${endpoint}/api/location`, {
      headers: { "x-opencode-directory": encodeURIComponent(foreign) },
    }), denied)
    const alias = path.join(root, "alias")
    await symlink(foreign, alias, "junction")
    await assert.rejects(client.session.create({ location: { directory: alias } }), denied)
    assert.equal(requests.length, 0)
    await client.session.create({ location: { directory: root } })
    assert.equal(requests.length, 1)
  } finally { await rm(parent, { recursive: true, force: true, maxRetries: 5 }) }
})

test("daemon launch drops ambient credentials and shadows OpenCode even beside an approved tool", async () => {
  const parent = await mkdtemp(path.join(os.tmpdir(), "cn-fixture-daemon-env-"))
  const original = process.env.PATH
  try {
    const root = createFixtureRoot(path.join(parent, "fixture"))
    const tools = path.join(root, "tools")
    const host = path.join(parent, "host-bin")
    await mkdir(tools)
    await mkdir(host)
    const suffix = process.platform === "win32" ? ".exe" : ""
    for (const name of ["git", "opencode"]) await writeFile(path.join(tools, name + suffix), "ambient", { mode: 0o700 })
    const cli = path.join(root, `native${suffix}`)
    await writeFile(cli, "private executable", { mode: 0o700 })
    process.env.PATH = [tools, host].join(path.delimiter)
    assert.throws(() => prepareFixtureDaemonEnvironment("opencode", root, {}, root), /absolute local OpenCode/)
    const env = prepareFixtureDaemonEnvironment(cli, root, {
      ...process.env, HOME: root, USERPROFILE: root, OPENCODE_TEST_HOME: root,
      OPENCODE_CONFIG_DIR: undefined, OPENCODE_CONFIG: undefined, OPENCODE_DB: undefined,
      npm_config_registry: undefined,
      npm_config_prefix: host, npm_config_cache: host,
      CURSOR_ACCESS_TOKEN: "dummy", GIT_SSL_KEY: "dummy", HTTPS_PROXY: "dummy",
    }, root)
    for (const key of ["CURSOR_ACCESS_TOKEN", "GIT_SSL_KEY", "HTTPS_PROXY"]) assert.equal(env[key], undefined)
    assert.equal(env.npm_config_prefix, path.join(root, "npm-prefix"))
    assert.equal(env.npm_config_cache, path.join(root, "npm-cache"))
    assert.throws(() => prepareFixtureDaemonEnvironment(cli, root, { OPENCODE_CONFIG_DIR: host }, root), /outside the private fixture root/)
    const [, bin, ...search] = env.PATH.split(path.delimiter)
    assert(search.includes(tools))
    assert(!search.includes(host))
    const alias = path.join(bin, `opencode${suffix}`)
    assert.equal(await readFile(alias, "utf8"), suffix ? "private executable" : "#!/bin/sh\nexit 127\n")
    for (const name of ["opencode", "opencode2"]) assert.equal((await stat(path.join(bin, name + suffix))).nlink, 1)
  } finally {
    if (original === undefined) delete process.env.PATH
    else process.env.PATH = original
    await rm(parent, { recursive: true, force: true, maxRetries: 5 })
  }
})

test("daemon launch shadows forge CLIs and keeps co-located tools", async () => {
  const parent = await mkdtemp(path.join(os.tmpdir(), "cn-daemon-forge-"))
  const original = process.env.PATH
  const originalJob = process.env.CODENOMAD_FIXTURE_JOB_EXE
  try {
    const root = createFixtureRoot(path.join(parent, "fixture"))
    const tools = path.join(parent, "tools")
    await mkdir(tools)
    const suffix = process.platform === "win32" ? ".exe" : ""
    const forges = ["gh", "glab", "tea"]
    for (const name of ["git", "GH", "glab", "tea"]) {
      await writeFile(path.join(tools, name + suffix), "#!/bin/sh\nexit 42\n", { mode: 0o700 })
    }
    if (suffix) {
      const localJob = path.join(parent, "codenomad-fixture-job.exe")
      await copyFile(fixtureJobExecutable(), localJob)
      process.env.CODENOMAD_FIXTURE_JOB_EXE = localJob
    }
    process.env.PATH = tools
    const temp = path.join(root, "runtime", "tmp")
    const env = prepareFixtureDaemonEnvironment(process.execPath, root, { TEMP: temp }, root)
    const [bin, ...search] = env.PATH.split(path.delimiter)
    assert.equal(path.dirname(bin), temp)
    assert(search.includes(await realpath(tools)))
    for (const name of forges) assert.equal((await stat(path.join(bin, name + suffix))).nlink, 1)
    const transport = new URL("../packages/opencode-plugins/src/forge/transport.ts", import.meta.url)
    const evalArgs = typeof globalThis.Bun !== "undefined" ? ["-e"] : ["--input-type=module", "-e"]
    const evalEnv = typeof globalThis.Bun !== "undefined" ? { ...env, BUN_BE_BUN: "1" } : env
    const child = spawnSync(process.execPath, [...evalArgs, `
      import { runProcess } from ${JSON.stringify(transport.href)};
      const results = await Promise.all(${JSON.stringify(forges)}.map(name => runProcess(name, ["api"])));
      console.log(JSON.stringify(results.map(({ code, stderr }) => [code, stderr.trim()])));
    `], { cwd: root, env: evalEnv, windowsHide: true, encoding: "utf8", timeout: 5_000 })
    assert.equal(child.status, 0, child.error?.message ?? child.stderr)
    assert.deepEqual(JSON.parse(child.stdout), forges.map(() => [1, "Forge CLI access is unavailable in private fixtures"]))
    if (suffix) {
      const shell = spawnSync(env.COMSPEC, ["/d", "/c", "GH.cmd"], {
        cwd: root, env, windowsHide: true, encoding: "utf8", timeout: 5_000,
      })
      assert.equal(shell.status, 1)
      assert.equal(shell.stderr.trim(), "Forge CLI access is unavailable in private fixtures")
    }
  } finally {
    if (original === undefined) delete process.env.PATH
    else process.env.PATH = original
    if (originalJob === undefined) delete process.env.CODENOMAD_FIXTURE_JOB_EXE
    else process.env.CODENOMAD_FIXTURE_JOB_EXE = originalJob
    await rm(parent, { recursive: true, force: true, maxRetries: 5 })
  }
})

test("daemon Git permits local repositories and refuses network transports", async () => {
  const parent = await mkdtemp(path.join(os.tmpdir(), "cn-daemon-git-"))
  try {
    const root = createFixtureRoot(path.join(parent, "fixture"))
    const env = prepareFixtureDaemonEnvironment(process.execPath, root, {}, root)
    const git = (...args) => spawnSync("git", args, { cwd: root, env, windowsHide: true, encoding: "utf8", timeout: 5_000 })
    const init = git("init", "--quiet", "--bare", "local.git")
    assert.equal(init.status, 0, init.stderr)
    const local = git("ls-remote", path.join(root, "local.git"))
    assert.equal(local.status, 0, local.stderr)
    for (const protocol of ["https", "http", "git", "ssh"]) {
      const remote = git("ls-remote", `${protocol}://127.0.0.1:9/repository`)
      assert.notEqual(remote.status, 0)
      assert.match(remote.stderr, new RegExp(`transport '${protocol}' not allowed`))
    }
  } finally { await rm(parent, { recursive: true, force: true, maxRetries: 5 }) }
})

test("daemon launch refuses a noexec directory for forge stubs", { skip: process.platform !== "linux" }, async t => {
  const parent = await mkdtemp("/dev/shm/cn-fixture-noexec-").catch(error => {
    if (!["ENOENT", "EACCES", "EROFS"].includes(error.code)) throw error
  })
  if (!parent) return t.skip("No writable /dev/shm")
  try {
    const probe = path.join(parent, "probe")
    await writeFile(probe, "#!/bin/sh\nexit 0\n", { mode: 0o700 })
    if (spawnSync(probe, []).error?.code !== "EACCES") return t.skip("/dev/shm permits execution")
    const root = createFixtureRoot(path.join(parent, "fixture"))
    assert.throws(() => prepareFixtureDaemonEnvironment(process.execPath, root, {}, root),
      /temporary directory must allow execution of private forge CLI stubs/)
  } finally { await rm(parent, { recursive: true, force: true, maxRetries: 5 }) }
})

test("daemon launch defaults to offline npm and accepts only a loopback registry in a marked root", async () => {
  const parent = await mkdtemp(path.join(os.tmpdir(), "cn-daemon-root-"))
  try {
    const env = { HOME: parent }
    const cli = process.execPath
    assert.throws(() => prepareFixtureDaemonEnvironment(cli, parent, env), /absolute private root/)
    assert.throws(() => prepareFixtureDaemonEnvironment(cli, parent, env, parent), /previously allocated private root/)
    assert.deepEqual(await readdir(parent), [])
    const root = createFixtureRoot(path.join(parent, "fixture"))
    const prepare = registry => prepareFixtureDaemonEnvironment(cli, root, { npm_config_registry: registry }, root)
    for (const registry of ["https://registry.npmjs.org/", "http://127.0.0.1:0/", "http://127.0.0.1:1234/packages", "http://127.0.0.1:1234@elsewhere/"]) {
      assert.throws(() => prepare(registry), /registry must be loopback/)
    }
    const offline = prepare()
    assert.equal(offline.npm_config_registry, "http://127.0.0.1:0/")
    assert.equal(offline.npm_config_offline, "true")
    assert.equal(prepareFixtureDaemonEnvironment(cli, root, offline, root).npm_config_offline, "true")
    for (const key of ["prefix", "cache", "userconfig", "globalconfig"]) {
      assert.equal(path.dirname(offline[`npm_config_${key}`]), root)
    }
    const online = prepare("http://127.0.0.1:1234/")
    assert.equal(online.npm_config_registry, "http://127.0.0.1:1234/")
    assert.equal(online.npm_config_offline, "false")
    for (const defaultPort of ["http://127.0.0.1:80/", "http://127.0.0.1/"]) {
      const env = prepare(defaultPort)
      assert.equal(env.npm_config_registry, defaultPort)
      assert.equal(env.npm_config_offline, "false")
    }
  } finally { await rm(parent, { recursive: true, force: true, maxRetries: 5 }) }
})

test("daemon environment strips BUN_BE_BUN even when supplied or inherited", async () => {
  const parent = await mkdtemp(path.join(os.tmpdir(), "cn-daemon-bun-"))
  try {
    const root = createFixtureRoot(path.join(parent, "fixture"))
    const env = prepareFixtureDaemonEnvironment(process.execPath, root, { BUN_BE_BUN: "1" }, root)
    assert.equal(env.BUN_BE_BUN, undefined)
  } finally { await rm(parent, { recursive: true, force: true, maxRetries: 5 }) }
})

test("system OpenCode config guard covers Windows OS-drive ProgramData and rejects non-empty folders", async () => {
  assert.deepEqual(systemOpenCodeConfigPaths("win32", { SystemRoot: "D:\\Windows", ProgramData: "E:\\FakeData" }), ["D:\\ProgramData\\opencode"])
  assert.deepEqual(systemOpenCodeConfigPaths("linux", {}), ["/etc/opencode"])
  const parent = await mkdtemp(path.join(os.tmpdir(), "cn-sys-cfg-"))
  try {
    const dir = path.join(parent, "opencode")
    assert.doesNotThrow(() => assertNoSystemOpenCodeConfig([dir]))
    await mkdir(dir)
    assert.doesNotThrow(() => assertNoSystemOpenCodeConfig([dir]))
    await writeFile(path.join(dir, "opencode.json"), "{}")
    assert.throws(() => assertNoSystemOpenCodeConfig([dir]), /Host system OpenCode config must be empty/)
  } finally { await rm(parent, { recursive: true, force: true, maxRetries: 5 }) }
})
