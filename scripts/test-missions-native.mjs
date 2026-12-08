import { admissions } from "./fixtures/missions/admissions.mjs"
import { cleanup } from "./fixtures/missions/cleanup.mjs"
import { history } from "./fixtures/missions/history.mjs"
import { lifecycle } from "./fixtures/missions/lifecycle.mjs"
import { panel } from "./fixtures/missions/panel.mjs"
import { presence } from "./fixtures/missions/presence.mjs"

const cases = { admissions, cleanup, lifecycle, presence, panel, history }
const selected = process.argv[3] ?? "all"
if (selected !== "all" && !Object.hasOwn(cases, selected)) throw new Error(`Unknown Missions case: ${selected}`)
for (const [name, run] of Object.entries(cases)) {
  if (selected !== "all" && name !== selected) continue
  try { await run() }
  catch (error) {
    console.error(`FAIL Missions ${name}`, error)
    process.exitCode = 1
  }
}
