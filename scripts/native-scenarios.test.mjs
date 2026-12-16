import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { existsSync } from "node:fs"
import { mkdir, readFile, readdir, rm } from "node:fs/promises"
import path from "node:path"
import { test } from "node:test"
import { temporaryFixtureRoot } from "./native-fixture-root.mjs"
import { fixtureToolEnvironment } from "./native-product-fixture.mjs"
import { initScenarioRepository } from "./fixtures/scenario-repository.mjs"
import { probeCommand, writeProbe } from "./fixtures/session-environment-probe.mjs"

async function projectFixture(t) {
  const root = temporaryFixtureRoot(path.resolve(".scenario-"))
  t.after(() => rm(root, { recursive: true, force: true, maxRetries: 5 }))
  const project = path.join(root, "project")
  await mkdir(project)
  return { root, project }
}

test("migration and pending snapshots initialize only their own Git directory", async t => {
  const { root, project } = await projectFixture(t)
  const caller = path.join(root, "caller")
  await mkdir(caller)
  const previous = process.env.GIT_DIR
  process.env.GIT_DIR = path.join(caller, ".git")
  try {
    await initScenarioRepository(root, project)
    assert.deepEqual(await readdir(caller), [])
    assert.ok(existsSync(path.join(project, ".git", "HEAD")))
  } finally {
    if (previous === undefined) delete process.env.GIT_DIR
    else process.env.GIT_DIR = previous
  }
})

test("session probe reads the private environment without Node on PATH", async t => {
  const { root, project } = await projectFixture(t)
  const env = await fixtureToolEnvironment(root)
  const windows = process.platform === "win32"
  const bash = windows && env.PATH.split(path.delimiter).map(dir => path.resolve(dir, "../bin/bash.exe")).find(existsSync)
  env.PATH = env.TEMP
  env.CN_MIGRATION_TEST = "private"
  await writeProbe(project, "CN_MIGRATION_TEST")
  for (const label of bash ? ["default", "bash"] : ["default"]) {
    const command = probeCommand(label, label === "bash" && bash)
    const args = windows ? ["-NoProfile", "-NonInteractive", "-Command", command] : ["-c", command]
    execFileSync(env.SHELL, args, { env, cwd: project, windowsHide: true, timeout: 10_000, stdio: "pipe", encoding: "utf8" })
    assert.deepEqual(JSON.parse(await readFile(path.join(project, `${label}.json`), "utf8")),
      { value: "private", tmpdir: env.TEMP, path: true })
  }
})
