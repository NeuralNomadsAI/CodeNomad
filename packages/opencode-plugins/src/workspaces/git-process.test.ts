import assert from "node:assert/strict"
import test from "node:test"
import { execFileSync } from "node:child_process"
import { mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"
import { bundleWithBun } from "../../scripts/native-plugin-build.mjs"
import { runGitProcess } from "./git-process"

function initRepository(directory: string) {
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !/^GIT_/i.test(key)))
  execFileSync("git", ["init", "-q", "-b", "main", directory], {
    windowsHide: true,
    env: { ...env, GIT_DEFAULT_REF_FORMAT: "files", GIT_DEFAULT_HASH: "sha1" },
  })
}

test("branch observations read the selected checkout despite an inherited GIT_DIR", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "git-branch-observation-"))
  const previous = process.env.GIT_DIR
  try {
    const checkout = async (name: string, head: string) => {
      const directory = path.join(root, name)
      initRepository(directory)
      await writeFile(path.join(directory, ".git/refs/heads/main"), `${head}\n`)
      return directory
    }
    const selected = await checkout("selected", "a".repeat(40))
    const other = await checkout("other", "b".repeat(40))
    process.env.GIT_DIR = path.join(other, ".git")
    const oid = await runGitProcess(selected, ["rev-parse", "--verify", "--end-of-options", "refs/heads/main"], { timeout: 15_000 })
    assert.equal(oid.trim(), "a".repeat(40))
  } finally {
    if (previous === undefined) delete process.env.GIT_DIR
    else process.env.GIT_DIR = previous
    await rm(root, { recursive: true, force: true })
  }
})

// The native Missions plugin ships this module through a bundled ESM module
// (scripts/build-missions-plugin.mjs). Free `require` inside the eval worker
// source can be rewritten by bundlers, so every Git call would fail.
test("bundled Git worker still runs Git after ESM bundling", async () => {
  const root = await realpath(await mkdtemp(path.join(os.tmpdir(), "git-process-bundle-")))
  try {
    const repo = path.join(root, "repo")
    initRepository(repo)
    const output = await bundleWithBun({ entryPoint: fileURLToPath(new URL("./git-process.ts", import.meta.url)),
      write: false, target: "node", format: "esm" })
    const bundle = path.join(root, "git-process.mjs")
    await writeFile(bundle, output.text!)
    const { runWorktreeGit } = await import(pathToFileURL(bundle).href) as typeof import("./git-process")
    const top = await runWorktreeGit(repo, ["rev-parse", "--show-toplevel"])
    assert.equal(await realpath(top), repo)
  } finally { await rm(root, { recursive: true, force: true }) }
})

test("queued inventory probes make progress through a sustained foreground batch", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "git-process-fairness-"))
  try {
    const trace = path.join(root, "trace.jsonl")
    const env = { GIT_TRACE2_EVENT: trace }
    const blockers = Array.from({ length: 2 }, () =>
      runGitProcess(root, ["-c", "alias.pause=!sleep 0.2", "pause"], { env }))
    const inventory = runGitProcess(root, ["-c", "test.queue=inventory", "--version"], { env })
    const foreground = Array.from({ length: 16 }, () =>
      runGitProcess(root, ["-c", "test.queue=foreground", "--version"], { env, priority: "foreground" }))
    await Promise.all([...blockers, ...foreground, inventory])
    const starts = (await readFile(trace, "utf8")).trim().split("\n")
      .map(line => JSON.parse(line)).filter(event => event.event === "start")
    const first = starts.findIndex(event => event.argv.includes("test.queue=foreground"))
    const last = starts.map(event => event.argv.includes("test.queue=foreground")).lastIndexOf(true)
    const bulk = starts.findIndex(event => event.argv.includes("test.queue=inventory"))
    assert.ok(first !== -1 && first < bulk && bulk < last, `foreground range ${first}–${last}; inventory ${bulk}`)
  } finally { await rm(root, { recursive: true, force: true }) }
})
