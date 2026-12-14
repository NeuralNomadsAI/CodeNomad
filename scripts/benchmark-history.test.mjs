import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import test from "node:test"
import { resolveOpencodeBun } from "../packages/opencode-plugins/scripts/opencode-bun.mjs"

const options = { cwd: import.meta.dirname, windowsHide: true, encoding: "utf8" }

test("a leading --baseline keeps both outline fixture dimensions", t => {
  if (spawnSync("git", ["rev-parse", "--is-shallow-repository"], options).stdout.trim() === "true") {
    return t.skip("The baseline needs Git history")
  }
  const { command, env } = resolveOpencodeBun()
  const result = spawnSync(command, ["profile-outline-responsiveness.mts", "--baseline", "2", "16"],
    { ...options, env: { ...process.env, ...env } })
  assert.equal(result.status, 0, result.stderr)
  const samples = result.stdout.trim().split(/\r?\n/).map(line => JSON.parse(line))
  assert.equal(samples.length, 3)
  for (const sample of samples) {
    assert.equal(sample.baseline, true)
    assert.equal(sample.count, 2)
    assert.equal(sample.bytes, 16)
    assert.equal(sample.entries, 2)
  }
})

test("invalid ranked fixture size cannot produce empty benchmark reports", () => {
  const result = spawnSync(process.execPath, ["benchmark-ranked-history.mjs"],
    { ...options, env: { ...process.env, BUN_BE_BUN: "1", RANKED_BENCHMARK_ROWS: "oops" } })
  assert.equal(result.status, 1)
  assert.match(result.stderr, /RANKED_BENCHMARK_ROWS/)
  assert.equal(result.stdout, "")
})
