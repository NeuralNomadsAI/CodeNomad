#!/usr/bin/env node
/**
 * sync-opencode-agent-prompts.mjs
 *
 * Vendors the 38 StarWorld agent prompt files referenced by
 * `.opencode/opencode.jsonc` into this repo, so every `{file:...}` ref
 * resolves INSIDE the CodeNomad checkout — workspace-independent, no
 * `../../` escapes to a sibling checkout, no absolute host paths.
 *
 * WHY (TASK-2026-12-25-001)
 *   The config originally referenced `{file:../../.opencode/agents/<x>.md}`
 *   and `{file:../../.nomadworks/agents/<x>.md}`. That worked only while
 *   CodeNomad was nested inside StarWorld (`starworld/CodeNomad/...`).
 *   After the 2026-12-16 external-sibling migration (CodeNomad moved to
 *   `~/tokenizin/CodeNomad`), `../../` lands at `~/tokenizin/`, where
 *   neither directory exists → OpenCode `ConfigInvalidError: bad file
 *   reference` → every instance endpoint returned 400. A standalone
 *   CodeNomad clone (Prestix / per-user silos) could never satisfy `../../`
 *   either. Fix: vendor byte-identical copies here and point refs at them:
 *     {file:../../.opencode/agents/<x>.md}    → {file:agent/opencode-agents/<x>.md}
 *     {file:../../.nomadworks/agents/<x>.md}  → {file:agent/nomadworks-agents/<x>.md}
 *   (refs are relative to the config file's directory, `.opencode/`).
 *
 * COLLISION HANDLING
 *   The two StarWorld sources (`.opencode/agents/`, `.nomadworks/agents/`)
 *   are vendored into provenance subdirectories (`agent/opencode-agents/`,
 *   `agent/nomadworks-agents/`), so a basename present in BOTH sources can
 *   never collide — destinations differ by construction. At vendoring time
 *   (2026-12-25) there were zero basename collisions among the 38 files,
 *   and none against the two CodeNomad-native prompts in `agent/`
 *   (`codenomad_agent_runner.md`, `web_developer.md`). This script asserts
 *   manifest destinations are unique before writing anything.
 *
 * SSOT OWNERSHIP
 *   StarWorld is the prompt source of truth:
 *     <starworld>/.opencode/agents/<x>.md
 *     <starworld>/.nomadworks/agents/<x>.md
 *   Do NOT hand-edit the vendored copies — edit StarWorld, then re-run
 *   this script and commit the refreshed copies. `--check` fails on drift.
 *
 * USAGE
 *   node scripts/sync-opencode-agent-prompts.mjs                 # copy SSOT → vendored, verify bytes
 *   node scripts/sync-opencode-agent-prompts.mjs --check         # drift check only (CI/pre-flight), no writes
 *   node scripts/sync-opencode-agent-prompts.mjs --starworld DIR # explicit StarWorld checkout
 *   STARWORLD_ROOT=/path node scripts/sync-opencode-agent-prompts.mjs
 *   npm run sync:agent-prompts                                   # same, via package.json
 *
 *   Default StarWorld location: `../../starworld` relative to this repo
 *   (correct for the ~/tokenizin/CodeNomad + ~/starworld sibling layout).
 *
 * ADDING A NEW AGENT PROMPT
 *   1. Add a manifest entry below (source relpath → vendored dest relpath).
 *   2. Add/point the `{file:agent/...}` ref in `.opencode/opencode.jsonc`.
 *   3. Run this script, then `node scripts/validate-opencode-prompt-refs.mjs`.
 *
 * EXIT
 *   0  every vendored copy is byte-identical to its SSOT source
 *   1  `--check` drift/missing, or a source file is missing
 *   2  bad usage / StarWorld checkout not found
 *
 * No external dependencies (Node core only; runs under `node` or `bun`).
 */

import {
  readFileSync,
  writeFileSync,
  existsSync,
  mkdirSync,
} from 'node:fs';
import { createHash } from 'node:crypto';
import { dirname, resolve, join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url)); // .../CodeNomad/scripts
const REPO_ROOT = resolve(SCRIPT_DIR, '..'); // .../CodeNomad

// ---------------------------------------------------------------------------
// Manifest — [StarWorld-relative source, CodeNomad-relative destination].
// Destination subdirectories encode provenance (see COLLISION HANDLING).
// Order mirrors `.opencode/opencode.jsonc` agent blocks.
// ---------------------------------------------------------------------------
const OUT_OPENCODE = '.opencode/agent/opencode-agents';
const OUT_NOMADWORKS = '.opencode/agent/nomadworks-agents';

const MANIFEST = [
  // StarWorld `.opencode/agents/` → `.opencode/agent/opencode-agents/`
  ...[
    'opencoder.md',
    'openagent.md',
    'eval-runner.md',
    'copywriter.md',
    'technical-writer.md',
    'data-analyst.md',
    'contextscout.md',
    'externalscout.md',
    'task-manager.md',
    'coder-agent.md',
    'batch-executor.md',
    'build-agent.md',
    'test-engineer.md',
    'reviewer.md',
    'frontend-specialist.md',
    'devops-specialist.md',
  ].map((name) => [`.opencode/agents/${name}`, `${OUT_OPENCODE}/${name}`]),

  // StarWorld `.nomadworks/agents/` → `.opencode/agent/nomadworks-agents/`
  ...[
    'solidity-architect.md',
    'ceo.md',
    'cto.md',
    'cmo.md',
    'cso.md',
    'cfo.md',
    'cao.md',
    'coo.md',
    'product_manager.md',
    'business_analyst.md',
    'tech_lead.md',
    'technical_architect.md',
    'developer.md',
    'qa_engineer.md',
    'ui_ux_designer.md',
    'mui_engineer.md',
    'workflow_runner.md',
    'infra_sme.md',
    'dev_ops.md',
    'contract_security_auditor.md',
    'evm_optimization_engineer.md',
    'upgrade_specialist.md',
  ].map((name) => [`.nomadworks/agents/${name}`, `${OUT_NOMADWORKS}/${name}`]),
];

// CodeNomad-native prompts that live directly under `.opencode/agent/`.
// Vendored destinations must never shadow these.
const NATIVE_PROMPTS = new Set([
  '.opencode/agent/codenomad_agent_runner.md',
  '.opencode/agent/web_developer.md',
  '.opencode/agent/deep_research.md',
]);

function sha256(buf) {
  return createHash('sha256').update(buf).digest('hex');
}

function parseArgs(argv) {
  const opts = { check: false, starworld: null };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--check') opts.check = true;
    else if (a === '--starworld') {
      const v = argv[++i];
      if (v === undefined) throw new Error('--starworld requires a directory argument');
      opts.starworld = v;
    } else if (a === '--help' || a === '-h') {
      opts.help = true;
    } else {
      throw new Error(`unknown argument: ${a}`);
    }
  }
  return opts;
}

function resolveStarworldRoot(arg) {
  const candidates = [];
  if (arg) candidates.push({ value: resolve(arg), note: '--starworld' });
  if (process.env.STARWORLD_ROOT) {
    candidates.push({ value: resolve(process.env.STARWORLD_ROOT), note: 'STARWORLD_ROOT env' });
  }
  candidates.push({
    value: resolve(REPO_ROOT, '..', '..', 'starworld'),
    note: 'default ../../starworld from repo root',
  });
  for (const c of candidates) {
    const need = [join(c.value, '.opencode', 'agents'), join(c.value, '.nomadworks', 'agents')];
    if (need.every((p) => existsSync(p))) return { root: c.value, note: c.note };
  }
  return null;
}

function assertManifestSanity() {
  const dests = MANIFEST.map(([, dest]) => dest);
  const dupes = dests.filter((d, i) => dests.indexOf(d) !== i);
  if (dupes.length > 0) {
    throw new Error(`manifest destinations are not unique (collision): ${[...new Set(dupes)].join(', ')}`);
  }
  for (const d of dests) {
    if (NATIVE_PROMPTS.has(d)) {
      throw new Error(`manifest destination shadows a CodeNomad-native prompt: ${d}`);
    }
  }
}

function main() {
  let opts;
  try {
    opts = parseArgs(process.argv.slice(2));
  } catch (e) {
    console.error(`[ERROR] ${e.message}`);
    process.exit(2);
  }
  if (opts.help) {
    console.log('sync-opencode-agent-prompts.mjs — vendor StarWorld agent prompts into CodeNomad');
    console.log('Usage: node scripts/sync-opencode-agent-prompts.mjs [--check] [--starworld DIR]');
    console.log('See the header of this file for the full contract (TASK-2026-12-25-001).');
    process.exit(0);
  }

  try {
    assertManifestSanity();
  } catch (e) {
    console.error(`[ERROR] ${e.message}`);
    process.exit(2);
  }

  const sw = resolveStarworldRoot(opts.starworld);
  if (!sw) {
    console.error('[ERROR] StarWorld checkout not found (looked at --starworld, $STARWORLD_ROOT, ../../starworld).');
    console.error('Pass --starworld DIR or set STARWORLD_ROOT to the StarWorld repo root.');
    process.exit(2);
  }

  console.log(`StarWorld SSOT: ${sw.root} (${sw.note})`);
  console.log(`CodeNomad repo: ${REPO_ROOT}`);
  console.log(opts.check ? 'Mode: --check (no writes)' : 'Mode: sync (copy SSOT → vendored)');
  console.log('');

  let failures = 0;
  for (const [srcRel, destRel] of MANIFEST) {
    const src = join(sw.root, srcRel);
    const dest = join(REPO_ROOT, destRel);
    if (!existsSync(src)) {
      failures++;
      console.log(`MISS  ${srcRel}  (SSOT source does not exist: ${src})`);
      continue;
    }
    const srcBytes = readFileSync(src);
    const srcHash = sha256(srcBytes);

    if (opts.check) {
      if (!existsSync(dest)) {
        failures++;
        console.log(`MISS  ${destRel}  (vendored copy missing; run without --check)`);
        continue;
      }
      const destHash = sha256(readFileSync(dest));
      if (destHash !== srcHash) {
        failures++;
        console.log(`DRIFT ${destRel}  (vendored sha256 ${destHash.slice(0, 12)}… ≠ SSOT ${srcHash.slice(0, 12)}…; re-sync)`);
      } else {
        console.log(`OK    ${destRel}  (sha256 ${srcHash.slice(0, 12)}…, ${srcBytes.length} bytes)`);
      }
      continue;
    }

    mkdirSync(dirname(dest), { recursive: true });
    writeFileSync(dest, srcBytes);
    const destHash = sha256(readFileSync(dest));
    if (destHash !== srcHash) {
      failures++;
      console.log(`FAIL  ${destRel}  (post-copy hash mismatch!)`);
    } else {
      console.log(`SYNC  ${srcRel} → ${destRel}  (sha256 ${srcHash.slice(0, 12)}…, ${srcBytes.length} bytes)`);
    }
  }

  console.log('');
  const relStar = relative(process.cwd(), sw.root) || sw.root;
  if (failures === 0) {
    console.log(
      `Result: PASS — ${MANIFEST.length}/${MANIFEST.length} vendored prompts byte-identical to StarWorld SSOT (${relStar}).`,
    );
    process.exit(0);
  }
  console.log(
    `Result: FAIL — ${failures} of ${MANIFEST.length} prompt(s) ${opts.check ? 'drifted/missing' : 'failed to sync'}.`,
  );
  process.exit(1);
}

main();
