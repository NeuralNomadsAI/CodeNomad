# Interim control — PMA preamble vs CodeNomad checkout

Use this until a StarWORLD PMA follow-up adds an explicit repo-root qualifier.

## What is true where

| Surface | StarWORLD (`~/starworld`) | CodeNomad (`~/tokenizin/CodeNomad`, also `~/starworld/CodeNomad`) |
|---|---|---|
| Delegation preflight | `bun scripts/nomadworks-delegation-preflight.ts <agent-id>` | file absent; same command fails |
| Capability router SSOT | `src/lib/nomadworks/capability-router.ts` | absent |
| Task layout | `tasks/todo`, `tasks/done`, `tasks/blocked`, `tasks/current.md`, `tasks/template.md` | flat `tasks/TASK-*.md` |
| Model pins | StarWORLD `opencode.json` + capability-router | `.opencode/opencode.jsonc` + model-sync |

## How not to be misled

1. If the preamble says run preflight, run it from `~/starworld`.
2. If the cwd is CodeNomad, keep using this repo’s flat `tasks/` files.
3. If `{file:../../.nomadworks/agents/product_manager.md}` fails to resolve,
   the session was opened through the physical `tokenizin/CodeNomad` path.
   Open the same checkout as `~/starworld/CodeNomad`, or load the StarWORLD
   PMA file by absolute path.
4. Do not implement a second capability-router in CodeNomad to silence the
   preamble.
