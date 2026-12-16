import assert from "node:assert/strict"
import { MARKER, p95, sleep, sseReader } from "./lib.mjs"
import { waitIdle } from "./seed.mjs"

const sessionCode = i => String.fromCharCode(65 + Math.floor(i / 26), 65 + i % 26)
const realClock = { now: () => Date.now(), sleep, timeout: ms => AbortSignal.timeout(ms) }

export async function measure(daemon, ids, driver, countWork, chunks, pass, clock = realClock) {
  const run = String(pass).padStart(2, "0")
  const daemonAt = new Map(), outcomes = new Set(), finalEvents = new Map()
  const owners = new Map(ids.map((id, i) => [id, sessionCode(i)]))
  const codes = ids.map((_, i) => sessionCode(i))
  const expected = Array.from({ length: Math.ceil(chunks / 8) }, (_, i) => `MKAA${run}${String(i * 8).padStart(4, "0")}K`)
  const last = expected.at(-1)
  const markerFor = (key, code) => key.replace("MKAA", `MK${code}`)
  const daemonEvents = new Set()
  // The provider waits 15 ms per chunk. Keep a minute for tools, scheduling and completion.
  const completionMs = Math.max(120_000, chunks * 15 + 60_000)
  // The SSE reader also spans setup, rendering and cleanup on either side of execution.
  const signal = clock.timeout(completionMs + 240_000)
  let failure
  const stop = await sseReader(daemon.send, (frame, at) => {
    const event = JSON.parse(frame)
    if (event.type === "server.connected" || event.type === "server.heartbeat") return
    if (typeof event.id === "string") daemonEvents.add(event.id)
    const code = owners.get(event.data?.sessionID)
    if (code && (event.type === "session.text.delta" || event.type === "session.text.ended")) {
      const text = event.data.delta ?? event.data.text
      for (const key of text?.match(MARKER) ?? []) if (key.startsWith(`MK${code}${run}`)) {
        if (!daemonAt.has(key)) daemonAt.set(key, at)
        if (key === markerFor(last, code) && event.type === "session.text.ended") finalEvents.set(code, event.id)
      }
    }
    if (code && event.type?.startsWith("session.execution.")) {
      if (event.type === "session.execution.succeeded") outcomes.add(event.data.sessionID)
      if (event.type === "session.execution.failed" || event.type === "session.execution.interrupted") failure = event.type
    }
  }, undefined, { signal })
  try {
    await driver.arm(countWork)
    daemon.arm(run, ids.length)
    await Promise.all(ids.map((id, i) => daemon.call("POST", `/api/session/${id}/prompt`, { text: `BENCH:${sessionCode(i)}:${run} LIVE stream please` })))
    const keys = []
    const started = clock.now()
    const deadline = started + completionMs
    const typing = countWork ? Promise.resolve() : (async () => {
      while (!failure && !codes.every(code => daemon.markers.has(markerFor(expected[0], code)))) {
        if (clock.now() >= started + 120_000) throw Error("Not all provider streams started")
        await clock.sleep(30)
      }
      for (let i = 0; i < 5; i++) {
        if (failure) return
        keys.push(await driver.typeKey(i))
        await clock.sleep(100)
      }
    })().catch(error => { failure = error })
    while (!failure && outcomes.size < ids.length && clock.now() < deadline) await clock.sleep(100)
    await typing
    if (failure) throw Error(`Execution failed during measurement: ${failure}`)
    assert.equal(outcomes.size, ids.length, "Timed out waiting for successful native completions")
    for (const code of codes) {
      assert(expected.every(key => daemon.markers.has(markerFor(key, code))), `Missing synthetic provider marker for ${code}`)
      assert(daemonAt.has(markerFor(last, code)), `The daemon stream never published the final marker for ${code}`)
    }
    const start = Math.max(...codes.map(code => daemon.markers.get(markerFor(expected[0], code))))
    const end = Math.min(...codes.map(code => daemon.markers.get(markerFor(last, code))))
    assert(start < end, `The ${ids.length} provider streams did not overlap`)
    assert(keys.every(key => key.at >= start && key.at < end), "A key sample started outside concurrent streaming")
    const rendered = clock.now() + 30_000
    let observation = await driver.collect()
    while (observation.shown[last] === undefined && clock.now() < rendered) {
      await clock.sleep(100)
      observation = await driver.collect()
    }
    // Let work triggered by the final native events settle before ending coverage.
    await clock.sleep(800)
    const coverage = countWork ? await driver.coverage() : undefined
    const { shown, mutations, pageEvents } = await driver.collect(countWork)
    const sourceFrames = daemonEvents.size
    const delivered = new Set(pageEvents)
    const pageFrames = [...delivered].filter(id => daemonEvents.has(id)).length
    const seen = expected.filter(key => shown[key] !== undefined && daemonAt.has(key))
    assert(seen.includes(last), "The final foreground marker never appeared")
    const stages = {
      // The final marker stays in the viewport; earlier markers can scroll out between paints.
      finalMarkerMs: shown[last] - daemonAt.get(last),
      visibleMarkerP95: p95(seen.map(key => shown[key] - daemonAt.get(key))),
    }
    assert(Object.values(stages).every(value => Number.isFinite(value) && value >= 0), "Missing or negative displayed-marker latency")
    if (coverage) {
      assert(pageFrames >= sourceFrames * .95, `Only ${pageFrames}/${sourceFrames} SSE frames reached the renderer`)
      for (const code of codes) assert(delivered.has(finalEvents.get(code)), `Renderer missed the final native text event for ${code}`)
    }
    const counters = coverage && {
      callsPerDaemonEvent: coverage.reduce((sum, script) => sum + script.fns.reduce((total, fn) => total + fn[2], 0), 0) / sourceFrames,
      mutationsPerDaemonEvent: mutations / sourceFrames,
      pageFramesPerDaemonEvent: pageFrames / sourceFrames,
    }
    await driver.clear()
    await waitIdle(daemon)
    signal.throwIfAborted()
    return { daemonFrames: sourceFrames, markers: seen.length, expectedMarkers: expected.length, stages, keys: { p95: p95(keys.map(key => key.elapsed)) }, counters, coverage,
      ...(driver.metadata ? {measurement: driver.metadata()} : {}) }
  } finally { await stop() }
}
