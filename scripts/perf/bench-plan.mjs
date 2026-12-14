import assert from "node:assert/strict"
import { liveChunk } from "./bench-stream.mjs"

export function benchPlan({ mode, rounds, chunks, levels, trees, rune }) {
  assert(Number.isInteger(rounds) && rounds > 0, "Pass a positive integer for --rounds")
  // Markers arrive every 8 × 15 ms. For five keys allow 30 ms to detect the
  // start and four 100 ms gaps plus 100 ms per preceding paint (830 ms).
  const minimum = mode === "counters" ? 9 : 57
  assert(Number.isInteger(chunks) && chunks >= minimum && chunks <= 9999, `Pass ${minimum}–9999 chunks for --mode ${mode}`)
  if (rune && mode !== "counters") {
    // The paint probe never expands chat/document.rs's initial UTF-16 prose window.
    let units = 0
    for (let i = 0; i < chunks; i++) {
      units += liveChunk(i, "AA", "01").content.length
      assert(units <= 50_000, `Pass at most ${i} chunks for Rune's 50,000-unit prose window`)
    }
  }
  const scenarios = mode === "both" ? ["counters", "latency"] : [mode]
  const plan = scenarios.map(scenario => {
    const countWork = scenario === "counters"
    const samples = levels ?? (countWork ? [8] : [8, 32])
    const entries = trees.map((tree, i) => ({ label: `cn${i}`, tree }))
    if (!countWork && rune) entries.push({ label: "rune-cpu", rune })
    if (!countWork) entries.push({ label: "tui" })
    return { scenario, countWork, samples, entries }
  })
  const passes = plan.reduce((sum, { entries, samples }) => sum + rounds * entries.length * samples.length, 0)
  assert(passes <= 99, `Two-digit markers support at most 99 passes; requested ${passes}`)
  return plan
}
