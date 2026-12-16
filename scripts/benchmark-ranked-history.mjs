// Synthetic in-memory data only; never opens native service discovery or a user DB.
import { execFileSync } from "node:child_process"
import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import { bundleWithBun } from "../packages/opencode-plugins/scripts/native-plugin-build.mjs"

const root = fileURLToPath(new URL("..", import.meta.url))
const source = "packages/opencode-plugins/src/opencode/session-pruning/history-ranked-store.ts"
const baseline = process.argv[2] ?? "HEAD"
const rows = Number(process.env.RANKED_BENCHMARK_ROWS ?? 40_000)
if (!Number.isSafeInteger(rows) || rows < 1) throw new Error("RANKED_BENCHMARK_ROWS must be a positive integer")
// A revision older than the plugin workspace keeps the file under packages/server.
const showAt = (revision, file) => { try { return execFileSync("git", ["show", `${revision}:${file}`], { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }) } catch { return execFileSync("git", ["show", `${revision}:${file.replace("packages/opencode-plugins/", "packages/server/")}`], { cwd: root, encoding: "utf8" }) } }
const { rankedBenchmarkDatabase, instrumentRankedScan } = await import("../packages/opencode-plugins/src/opencode/session-pruning/history-ranked-benchmark-fixture.ts")
const db = rankedBenchmarkDatabase(rows)
try {
  for (const [name, contents] of [[baseline, showAt(baseline, source)],
    ["working tree", readFileSync(resolve(root, source), "utf8")]]) {
    const built = await bundleWithBun({ stdin: { contents, resolveDir: dirname(resolve(root, source)), loader: "ts" }, write: false, format: "esm", target: "node" })
    const { queryRankedHistory } = await import(`data:text/javascript;base64,${Buffer.from(built.text).toString("base64")}`)
    for (let run = 1; run <= 3; run++) {
      const measurement = instrumentRankedScan(db)
      const started = performance.now(); measurement.start()
      try {
        const result = await queryRankedHistory(db, { directory: "/repo", projectID: "p" },
          { version: 1, query: "worktree", includeTechnical: false, limit: 20 }, new AbortController().signal, async () => "owned")
        const stats = measurement.stats
        console.log(JSON.stringify({ implementation: name, run, scanned: result.scanned, candidates: result.candidates, judged: result.judged,
          caps: result.caps, elapsedMs: Math.round(performance.now() - started), scanMs: Math.round(stats.scanMs), rowsPerSecond: Math.round(1000 * stats.rows / stats.scanMs),
          firstRowMs: +stats.firstRowMs.toFixed(2), maxStepMs: +stats.maxStepMs.toFixed(2), firstPosition: stats.firstPosition, lastPosition: stats.lastPosition,
          projectedParses: stats.projectedParses, chunks: stats.chunks, matchedSessions: result.matchedSessions,
          firstHit: result.hits[0]?.messageID, plan: stats.plan }))
      } finally { measurement.dispose() }
    }
  }
} finally { db.close() }
