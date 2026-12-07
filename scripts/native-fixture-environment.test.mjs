import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import { mkdir, mkdtemp, readdir, rm, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { test } from "node:test"
import { prepareRustFixtureLaunch } from "./native-fixture-environment.mjs"
import { fixtureEndpoint } from "./native-fixture-proof.mjs"
import { createFixtureRoot } from "./native-fixture-root.mjs"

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
      XDG_RUNTIME_DIR: undefined, CLI_CONFIG: undefined,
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
    assert(env.PATH.split(path.delimiter).includes(tools))
  } finally {
    if (original === undefined) delete process.env.PATH
    else process.env.PATH = original
    await new Promise(resolve => endpoint.close(resolve))
    await rm(parent, { recursive: true, force: true, maxRetries: 5 })
  }
})
