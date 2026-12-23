#!/usr/bin/env node
/**
 * validate-opencode-agent-pins.mjs
 *
 * Deterministic guard for OpenCode agent `model` pins.
 *
 * WHY
 *   TASK-2026-12-23-001/002: `dev_ops` and `infra_sme` were pinned to
 *   `opencode-go/mimo-v2.5`, which OpenCode Go no longer serves
 *   ("Model mimo-v2.5 isn't included in OpenCode Go"). A dead pin fails agent
 *   spawn at model resolution. This guard catches a dead pin BEFORE it blocks a
 *   spawn, so the failure mode cannot recur silently.
 *
 * WHAT IT CHECKS (per config file; default .opencode/opencode.jsonc)
 *   1. STRUCTURAL — every `agent[name].model` (and the top-level `model` default
 *      that un-pinned agents inherit) must resolve to a model declared under
 *      `provider[provider].models` in the same config. Catches typos and
 *      undeclared/renamed models.
 *   2. KNOWN-DEAD — a small, human-maintained registry (below) of pins that ARE
 *      structurally declared but are unreachable in the LIVE provider catalog.
 *      This is the documented interim control for AC-3: a purely static "is it
 *      declared?" check cannot know a model was pulled from a live catalog
 *      (OpenCode Go dropped mimo-v2.5 while the config still declares it), so
 *      the registry records that fact deterministically — no network, no creds.
 *
 * USAGE
 *   node scripts/validate-opencode-agent-pins.mjs                 # repo config
 *   node scripts/validate-opencode-agent-pins.mjs a.jsonc b.json  # any JSONC/JSON
 *
 * EXIT
 *   0  all pins resolve across every config
 *   1  at least one dead pin (printed with reason) OR a config failed to parse
 *
 * No external dependencies (Node core only; runs under `node` or `bun`).
 */

import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url)); // .../scripts
const REPO_ROOT = resolve(SCRIPT_DIR, '..');
const DEFAULT_CONFIG = resolve(REPO_ROOT, '.opencode/opencode.jsonc');

// ---------------------------------------------------------------------------
// KNOWN-DEAD registry — the documented interim control (AC-3).
//
// A pin may be structurally declared in the config yet unreachable in the LIVE
// provider catalog; a static check cannot know that, so we record it here.
// Prune an entry when the model is restored to the live catalog.
// ---------------------------------------------------------------------------
const KNOWN_DEAD = {
  'opencode-go/mimo-v2.5':
    "removed from OpenCode Go live catalog (\"Model mimo-v2.5 isn't included in OpenCode Go\"); OPENCODE_GO_API_KEY unset. Flagged by TASK-2026-12-23-001/002 (2026-12-23).",
};

/**
 * Strip `//` and `/* *\/` comments from JSONC text while respecting string
 * literals (so URLs like https://… and ${env:…} values are left intact).
 */
function stripJsonc(text) {
  let out = '';
  let inStr = false;
  let inLine = false;
  let inBlock = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    const next = text[i + 1];
    if (inLine) {
      if (c === '\n') { inLine = false; out += c; }
      continue;
    }
    if (inBlock) {
      if (c === '*' && next === '/') { inBlock = false; i++; }
      continue;
    }
    if (inStr) {
      out += c;
      if (c === '\\') {
        if (next !== undefined) { out += next; i++; }
      } else if (c === '"') {
        inStr = false;
      }
      continue;
    }
    // outside a string
    if (c === '"') { inStr = true; out += c; continue; }
    if (c === '/' && next === '/') { inLine = true; i++; continue; }
    if (c === '/' && next === '*') { inBlock = true; i++; continue; }
    out += c;
  }
  return out;
}

/** Split a `provider/model` pin on the FIRST slash. */
function splitPin(pin) {
  const idx = pin.indexOf('/');
  if (idx === -1) return { provider: null, model: null };
  return { provider: pin.slice(0, idx), model: pin.slice(idx + 1) };
}

/** Classify a pin against a config's declared providers + the KNOWN_DEAD registry. */
function classifyPin(pin, providers, knownDead) {
  const { provider, model } = splitPin(pin);
  if (provider === null || model === null || model === '') {
    return { dead: true, reason: `malformed pin (expected "provider/model", got "${pin}")` };
  }
  const prov = providers[provider];
  if (!prov) {
    return { dead: true, reason: `undeclared provider "${provider}" (not in config "provider" block)` };
  }
  const models = prov.models || {};
  if (!(model in models)) {
    return { dead: true, reason: `model "${model}" not declared under "${provider}.models"` };
  }
  if (Object.prototype.hasOwnProperty.call(knownDead, pin)) {
    return { dead: true, reason: `known-dead: ${knownDead[pin]}` };
  }
  return { dead: false };
}

/** Validate one config file; returns { checked, dead: [...] }. */
function validateConfig(path) {
  let text;
  try {
    text = readFileSync(path, 'utf8');
  } catch (e) {
    return { checked: 0, dead: [], error: `cannot read ${path}: ${e.message}` };
  }
  let cfg;
  try {
    cfg = JSON.parse(stripJsonc(text));
  } catch (e) {
    return { checked: 0, dead: [], error: `cannot parse ${path} as JSONC: ${e.message}` };
  }

  const providers = (cfg && cfg.provider) || {};
  const pins = [];

  // Top-level `model` default — every un-pinned agent inherits it, so a dead
  // global pin silently breaks all of them.
  if (cfg && typeof cfg.model === 'string') {
    pins.push({ where: 'top-level model (inherited default)', pin: cfg.model });
  }

  // Per-agent explicit pins.
  const agents = (cfg && cfg.agent) || {};
  for (const [name, def] of Object.entries(agents)) {
    if (def && typeof def === 'object' && typeof def.model === 'string') {
      pins.push({ where: `agent "${name}"`, pin: def.model });
    }
  }

  const dead = [];
  for (const p of pins) {
    const res = classifyPin(p.pin, providers, KNOWN_DEAD);
    if (res.dead) dead.push({ where: p.where, pin: p.pin, reason: res.reason });
  }

  return { checked: pins.length, dead };
}

function main() {
  const args = process.argv.slice(2);
  const configs = args.length > 0 ? args.map((a) => resolve(a)) : [DEFAULT_CONFIG];

  let anyDead = false;
  let anyParseError = false;
  const summary = [];

  for (const path of configs) {
    const rel = path.startsWith(REPO_ROOT + '/') ? path.slice(REPO_ROOT.length + 1) : path;
    const result = validateConfig(path);

    if (result.error) {
      anyParseError = true;
      console.error(`[ERROR] ${rel}: ${result.error}`);
      summary.push(`${rel}: parse error`);
      continue;
    }

    if (result.dead.length === 0) {
      console.log(`[PASS] ${rel} — ${result.checked} pin(s) checked, 0 dead`);
      summary.push(`${rel}: PASS (${result.checked} checked)`);
      continue;
    }

    anyDead = true;
    console.log(`[FAIL] ${rel} — ${result.dead.length} dead pin(s):`);
    for (const d of result.dead) {
      console.log(`   - ${d.where}: "${d.pin}" — ${d.reason}`);
    }
    summary.push(`${rel}: FAIL (${result.dead.length} dead)`);
  }

  console.log('');
  console.log(`Checked ${configs.length} config(s):`);
  for (const s of summary) console.log(`   - ${s}`);
  console.log('');

  if (anyParseError) {
    console.log('Result: ERROR — one or more configs could not be read/parsed.');
    process.exit(2);
  }
  if (anyDead) {
    console.log('Result: FAIL — dead agent model pin(s) detected. Fix before spawning the affected agent(s).');
    process.exit(1);
  }
  console.log('Result: PASS — all agent model pins resolve to a declared, reachable model.');
  process.exit(0);
}

main();
