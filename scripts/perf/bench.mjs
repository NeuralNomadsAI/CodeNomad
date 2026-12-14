// Run both CI scenarios, or compare independent builds with --mode counters --levels 8,32.
import assert from "node:assert/strict"
import { mkdir, writeFile } from "node:fs/promises"
import path from "node:path"
import { parseArgs } from "node:util"
import { measure } from "./bench-measure.mjs"
import { benchPlan } from "./bench-plan.mjs"
import { withBrowser } from "./browser.mjs"
import { withDaemon } from "./daemon-host.mjs"
import { privatePath, runDirectory } from "./isolation.mjs"
import { sleep } from "./lib.mjs"
import { seed, withSampleSessions } from "./seed.mjs"
import { withTui } from "./tui.mjs"
import { withRune } from "./rune.mjs"
import { isLocalAbsolutePath } from "../native-fixture-http.mjs"
import { temporaryFixtureRoot } from "../native-fixture-root.mjs"

const { values, positionals: [binary] } = parseArgs({
  allowPositionals: true, options: {
    mode: { type: "string", default: "both" }, rounds: { type: "string", default: "3" },
    levels: { type: "string" }, turns: { type: "string", default: "300" },
    chunks: { type: "string", default: "200" }, tree: { type: "string", multiple: true },
    rune: {type: "string"}, "rune-server": {type: "string"}, "rune-only": {type: "boolean"},
  },
})
const { mode } = values
assert(["counters", "latency", "both"].includes(mode))
const rounds = Number(values.rounds), chunks = Number(values.chunks), turns = Number(values.turns)
const levels = values.levels?.split(",").map(Number)
const trees = values["rune-only"] ? [] : values.tree?.map(tree => path.resolve(tree)) ?? []
// Solid runs need a checkout that still holds the Solid UI (the legacy branch).
assert(values["rune-only"] || trees.length, "Pass --tree <legacy checkout> for Solid runs, or --rune-only")
assert(!values["rune-only"] || values.rune && mode === "latency", "--rune-only requires --rune and --mode latency")
assert(Boolean(values.rune) === Boolean(values["rune-server"]), "Pass both --rune and --rune-server")
assert(!values.rune || mode !== "counters", "Rune adapter requires a latency scenario")
if(values.rune) for(const key of ["rune","rune-server"]) assert(isLocalAbsolutePath(values[key]), `${key} must be an absolute local path`)
assert(Number.isInteger(turns) && turns > 0)
assert(levels === undefined || (new Set(levels).size === levels.length && levels.every(n => Number.isInteger(n) && n >= 1 && n <= 32)))
const plan = benchPlan({ mode, rounds, chunks, levels, trees, rune: values.rune })
assert(isLocalAbsolutePath(binary ?? ""), "Usage: node scripts/perf/bench.mjs /absolute/local/path/to/opencode")
await mkdir(privatePath(runDirectory), { recursive: true })
const root = temporaryFixtureRoot(path.join(privatePath(runDirectory), "perf-"))
const results = path.join(root, "results")
await mkdir(results)
console.log(`Benchmark results: ${results}`)

let pass = 0
await withDaemon(binary, path.join(root, "daemon"), chunks, async daemon => {
  const templates = await seed(daemon, turns, Math.max(32, ...(levels ?? [])))
  const write = async (scenario, kind, label, round, level, result) => {
    const stem = path.join(results, `${scenario}-${label}-r${round}-L${level}`)
    const { coverage, ...data } = result
    if (coverage) await writeFile(`${stem}-coverage.json`, JSON.stringify(coverage))
    await writeFile(`${stem}.json`, JSON.stringify({ scenario, kind, label, round, level, ...data }, null, 2))
    console.log(`${scenario} ${label} r${round} L${level}:`, data)
  }
  for (const { scenario, countWork, samples, entries } of plan) {
    for (let round = 0; round < rounds; round++) {
      for (let i = 0; i < entries.length; i++) {
        const { label, tree, rune } = entries[(i + round) % entries.length]
        for (const level of samples) await withSampleSessions(daemon, templates.slice(0, level), async ids => {
          const run = async driver => {
            await sleep(3000)
            const result = await measure(daemon, ids, driver, countWork, chunks, ++pass)
            await write(scenario, rune ? "rune-cpu-buffer" : tree ? "codenomad" : "tui", label, round, level, result)
          }
          if (tree) await withBrowser(daemon, tree, path.join(root, `${scenario}-${label}-${round}-${level}`), !countWork, run)
          else if(rune) await withRune(rune, values["rune-server"], daemon, ids[0], path.join(root, `${scenario}-${label}-${round}-${level}`), run)
          else await withTui(binary, daemon, ids[0], run)
        })
      }
    }
  }
}, {pruning: Boolean(values.rune)})
