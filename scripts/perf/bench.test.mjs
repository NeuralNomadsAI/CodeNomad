import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import { mkdtempSync, rmSync, writeFileSync } from "node:fs"
import path from "node:path"
import test from "node:test"
import { measure } from "./bench-measure.mjs"
import { benchPlan } from "./bench-plan.mjs"
import { liveChunk } from "./bench-stream.mjs"
import { now } from "./lib.mjs"

const both = { mode: "both", trees: ["a"], rounds: 1, chunks: 200 }

async function sample(mode, chunks, clock) {
  const { countWork } = benchPlan({ ...both, mode, chunks }).at(-1)
  const markers = new Map(), keys = []
  const timestamp = () => clock ? clock.now() : now()
  const daemon = {
    markers,
    send(_, { signal }) {
      return new Response(new ReadableStream({
        start(controller) {
          daemon.emit = event => controller.enqueue(new TextEncoder().encode(`data: ${JSON.stringify(event)}\n\n`))
          signal.addEventListener("abort", () => controller.close())
        },
      }), { headers: { "content-type": "text/event-stream" } })
    },
    arm(run) {
      const start = timestamp()
      for (let i = 0; i < chunks; i += 8) markers.set(liveChunk(i, "AA", run).marker, start + i * 15)
    },
    call(method) {
      if (method === "GET") return { data: {} }
      const finish = () => {
        daemon.emit({ type: "session.text.ended", id: "end", data: { sessionID: "s", text: [...markers.keys()].join(" ") } })
        daemon.emit({ type: "session.execution.succeeded", id: "done", data: { sessionID: "s" } })
      }
      if (clock) clock.finish = finish
      else finish()
    },
  }
  const driver = {
    arm() {}, clear() {}, coverage: () => [],
    typeKey(i) { keys.push(i); return { at: timestamp(), elapsed: i + 1 } },
    collect: () => ({ shown: Object.fromEntries([...markers.keys()].map(key => [key, now()])), pageEvents: ["end", "done"], mutations: 0 }),
  }
  const result = await measure(daemon, ["s"], driver, countWork, chunks, 1, clock)
  return { result, keys }
}

function streamClock(duration) {
  const events = new AbortController()
  return {
    elapsed: 0,
    now() { return this.elapsed },
    timeout(ms) {
      this.eventLimit = ms
      return events.signal
    },
    async sleep(ms) {
      this.elapsed += ms
      if (this.elapsed >= this.eventLimit) events.abort()
      if (this.elapsed < duration || !this.finish) return
      this.finish()
      this.finish = undefined
    },
  }
}

test("only plans using Rune require the last marker inside the initial prose window", () => {
  const text = Array.from({ length: 1528 }, (_, i) => liveChunk(i, "AA", "99").content).join("")
  const next = liveChunk(1528, "AA", "99")
  assert(text.length <= 50_000)
  assert((text + next.content).indexOf(next.marker) >= 50_000)
  for (const plan of [{ ...both, rune: "rune" }, { ...both, mode: "latency", trees: [], rune: "rune" }]) {
    assert.doesNotThrow(() => benchPlan({ ...plan, chunks: 1528 }))
    assert.throws(() => benchPlan({ ...plan, chunks: 1529 }), /chunks.*Rune/)
    assert.throws(() => benchPlan({ ...plan, chunks: 9999 }), /chunks.*Rune/)
  }
  assert.doesNotThrow(() => benchPlan({ ...both, chunks: 9999 }))
})

test("the largest stream can finish after all 9999 provider waits plus scheduling overhead", async () => {
  const chunks = 9999
  for (const mode of ["counters", "latency"]) {
    const clock = streamClock(chunks * 15 + 15_000)
    const { result, keys } = await sample(mode, chunks, clock)
    assert.equal(result.markers, 1250)
    assert.equal(keys.length, mode === "counters" ? 0 : 5)
  }
  await assert.rejects(sample("counters", chunks + 1), /chunks/)
})

test("stalled streams time out before probe inactivity and leave SSE headroom for setup and teardown", async () => {
  for (const chunks of [200, 9999]) {
    const clock = streamClock(Infinity)
    await assert.rejects(sample("latency", chunks, clock), /Timed out waiting for successful native completions/)
    if (chunks === 200) assert.equal(clock.elapsed, 120_000)
    else assert(clock.elapsed > chunks * 15 + 15_000)
    assert(clock.elapsed < 240_000)
    // SSE open, arm, prompt admission, render and idle waits.
    assert(clock.eventLimit > 15_000 + 60_000 + 60_000 + clock.elapsed + 30_000 + 60_000)
  }
})

test("counters need only two distinct markers and no typing", async () => {
  await assert.rejects(sample("counters", 8), /chunks/)
  const { result, keys } = await sample("counters", 9)
  assert.equal(result.markers, 2)
  assert.deepEqual(keys, [])
})

test("latency plans reject short streams before measurement and fit five keys at the minimum", async () => {
  await assert.rejects(sample("both", 9), /chunks/)
  await assert.rejects(sample("latency", 56), /chunks/)
  const { result, keys } = await sample("both", 57)
  assert.deepEqual(keys, [0, 1, 2, 3, 4])
  assert.equal(result.keys.p95, 5)
})

test("both shares the two-digit pass range across counters and latency", () => {
  // One counter and two latency passes per round, including the TUI.
  assert.doesNotThrow(() => benchPlan({ ...both, levels: [8], rounds: 33 }))
  // Two counters and three latency passes per round.
  assert.throws(() => benchPlan({ ...both, trees: ["a", "b"], levels: [8], rounds: 20 }), /99/)
  // Default levels: one counter at L8 and two clients at L8 and L32.
  assert.doesNotThrow(() => benchPlan({ ...both, rounds: 19 }))
  assert.throws(() => benchPlan({ ...both, rounds: 20 }), /99/)
})

test("the latency guard rejects comparing the TUI with itself", () => {
  const dir = mkdtempSync(path.join(import.meta.dirname, "latency-"))
  try {
    for (const level of [8, 32]) for (const round of [0, 1, 2]) for (const label of ["cn0", "tui"]) {
      writeFileSync(path.join(dir, `latency-${label}-r${round}-L${level}.json`), JSON.stringify({
        scenario: "latency", label, level, round, daemonFrames: 1, markers: 2, expectedMarkers: 2,
        stages: { finalMarkerMs: 60 }, keys: { p95: 70 },
      }))
    }
    const check = client => spawnSync(process.execPath, ["perf-check.mjs", dir, "--latency-only", "--client", client],
      { cwd: import.meta.dirname, windowsHide: true, encoding: "utf8", env: { ...process.env, BUN_BE_BUN: "1" } })
    const valid = check("cn0")
    assert.equal(valid.status, 0, valid.stderr)
    const invalid = check("tui")
    assert.equal(invalid.status, 1)
    assert.match(invalid.stderr, /--client.*tui/i)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
})
