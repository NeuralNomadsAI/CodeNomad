#!/usr/bin/env node
/**
 * validate-opencode-prompt-refs.mjs
 *
 * Deterministic guard for OpenCode agent `prompt: "{file:...}"` references.
 *
 * WHY
 *   TASK-2026-12-23-003: a pre-sync flagged the `opencoder` agent as having a
 *   broken prompt-file reference (`{file:../../.opencode/agents/opencoder.md}`).
 *   That was a FALSE POSITIVE. The premise assumed the ref resolved relative to
 *   the repo root (or cwd) — it does NOT. OpenCode resolves `{file:...}` paths
 *   relative to the CONFIG FILE'S OWN DIRECTORY. The repo config lives at
 *   `CodeNomad/.opencode/opencode.jsonc`, so
 *       {file:../../.opencode/agents/opencoder.md}
 *   resolves to `starworld/.opencode/agents/opencoder.md`, which EXISTS.
 *
 *   The defect this guard prevents is the OPPOSITE of a missing file: a silent,
 *   wrong-base resolution that makes a good ref LOOK broken (or a broken ref look
 *   fine). A static "does this file exist under the repo root?" check gives the
 *   wrong answer for exactly the symlinked shared config. This guard resolves
 *   every ref against the correct base and prints the resolved path on failure,
 *   so a wrong-base false alarm is immediately obvious.
 *
 * WHAT IT CHECKS (per config file; default = repo .opencode/opencode.jsonc)
 *   - Walks EVERY `{file:PATH}` reference in the config (all string leaves, any
 *     field — `prompt`, `command`, etc.), not just `agent[*].prompt`.
 *   - Resolves each PATH relative to the CONFIG FILE'S DIRECTORY (NOT cwd, NOT
 *     repo root), following symlinks (so symlinked shared-config dirs resolve).
 *   - Exit non-zero if ANY ref does not resolve, printing the ref, its location
 *     in the config, the base used, and the resolved path it looked for.
 *
 * BASE RESOLUTION (the crux of TASK-003)
 *   1. Default base = the directory of the config file as given.
 *   2. `--base DIR` overrides it (for a symlinked shared config, pass the
 *      symlink's directory, e.g. ~/.config/opencode).
 *   3. Auto-detect: if the config as given is the target of the
 *      `~/.config/opencode/opencode.json` symlink (the shared config's real file
 *      at /Users/Shared/opencode/config/opencode.json), the effective base is
 *      the symlink's directory (`~/.config/opencode/`), because that is where
 *      OpenCode loads the config and where `.opencode/agents` + `.nomadworks`
 *      symlink into starworld. `--no-autodetect` forces the literal dirname.
 *   4. Passing the symlink path directly (`~/.config/opencode/opencode.json`)
 *      already yields the symlink's directory as base — no autodetect needed.
 *
 * USAGE
 *   node scripts/validate-opencode-prompt-refs.mjs                     # repo config
 *   node scripts/validate-opencode-prompt-refs.mjs a.jsonc b.json      # any JSONC/JSON
 *   node scripts/validate-opencode-prompt-refs.mjs <cfg> --base DIR    # override base
 *   node scripts/validate-opencode-prompt-refs.mjs <cfg> --no-autodetect
 *   node scripts/validate-opencode-prompt-refs.mjs <cfg> --list        # show every ref+path
 *
 * EXIT
 *   0  every ref in every config resolves
 *   1  at least one unresolved {file:...} ref (printed with its resolved path)
 *   2  a config could not be read or parsed
 *
 * No external dependencies (Node core only; runs under `node` or `bun`).
 * Companion to validate-opencode-agent-pins.mjs (model pins); this one checks
 * prompt FILE refs. Kept standalone (own copy of stripJsonc) so TASK-002's
 * committed guard stays untouched.
 */

import {
  readFileSync,
  existsSync,
  lstatSync,
  realpathSync,
} from 'node:fs';
import { dirname, resolve, join } from 'node:path';
import { homedir } from 'node:os';
import { fileURLToPath } from 'node:url';

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url)); // .../scripts (physical realpath)
const REPO_ROOT = resolve(SCRIPT_DIR, '..'); // physical repo root, used only for display

// Default config = the project config relative to CWD, mirroring how OpenCode locates
// `.opencode/opencode.jsonc`. NB: for a SYMLINKED checkout (e.g. ~/starworld/CodeNomad
// -> tokenizin/CodeNomad) the base that matters is the symlink LOCATION, which neither
// CWD nor the script's realpath can auto-derive (both resolve to the physical path).
// Pass the config path as you load it, or use --base, to pick the symlink location.
const DEFAULT_CONFIG = join(process.cwd(), '.opencode', 'opencode.jsonc');

// The well-known symlink where OpenCode loads the shared/effective config. When
// the user points us at its real target (a regular file), we auto-detect and use
// the symlink's directory as the effective base.
const SHARED_SYMLINK = join(homedir(), '.config', 'opencode', 'opencode.json');

// ---------------------------------------------------------------------------
// stripJsonc — copied verbatim from validate-opencode-agent-pins.mjs so this
// guard is self-contained and TASK-002's committed file is not rewired.
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// ref extraction
// ---------------------------------------------------------------------------

/**
 * Recursively walk a parsed config and collect every `{file:PATH}` reference from
 * any string leaf, recording the dotted key-path it lives under. A path with `}`
 * would terminate early — agent prompt paths never contain `}`, so this is safe.
 */
function collectRefs(node, keyPath, out) {
  if (typeof node === 'string') {
    const re = /\{file:([^}]*)\}/g;
    let m;
    while ((m = re.exec(node)) !== null) {
      out.push({ ref: m[1].trim(), where: keyPath || '(root)', raw: m[0] });
    }
    return;
  }
  if (Array.isArray(node)) {
    node.forEach((v, i) => collectRefs(v, keyPath ? `${keyPath}[${i}]` : `[${i}]`, out));
    return;
  }
  if (node && typeof node === 'object') {
    for (const [k, v] of Object.entries(node)) {
      collectRefs(v, keyPath ? `${keyPath}.${k}` : k, out);
    }
  }
}

// ---------------------------------------------------------------------------
// base resolution (the crux of TASK-003)
// ---------------------------------------------------------------------------

/**
 * Decide the directory `{file:...}` refs resolve against, for a given config path.
 *
 * @param {string} configArg  path as the user passed it
 * @param {object} opts        { base, autoDetect }
 * @returns {{ base: string, note: string, given: string }}
 */
function resolveBase(configArg, opts) {
  const given = resolve(configArg); // absolute, symlink NOT followed
  const literalDir = dirname(given);

  if (opts.base) {
    return {
      base: resolve(opts.base),
      note: `--base override → ${resolve(opts.base)}`,
      given,
    };
  }

  // If the user handed us the symlink path itself, its directory is already the
  // effective base (no autodetect needed).
  let isSymlink = false;
  try {
    isSymlink = lstatSync(given).isSymbolicLink();
  } catch {
    isSymlink = false;
  }
  if (isSymlink) {
    return {
      base: literalDir,
      note: `symlink → base is its directory ${literalDir} (OpenCode loads from the symlink location)`,
      given,
    };
  }

  // A regular file: use its own directory UNLESS it is the real target of the
  // well-known shared-config symlink, in which case OpenCode's effective base is
  // the symlink's directory (where .opencode/agents + .nomadworks symlink in).
  if (opts.autoDetect !== false) {
    try {
      const linkStat = lstatSync(SHARED_SYMLINK);
      if (linkStat.isSymbolicLink() && realpathSync(given) === realpathSync(SHARED_SYMLINK)) {
        const sharedDir = dirname(SHARED_SYMLINK);
        return {
          base: sharedDir,
          note: `auto-detected shared config: ${given} is the target of symlink ${SHARED_SYMLINK}; effective base ${sharedDir} (use --base to override, --no-autodetect for literal dirname)`,
          given,
        };
      }
    } catch {
      // no such symlink / not resolvable — fall through to literal dirname
    }
  }

  return {
    base: literalDir,
    note: `base = config file's directory ${literalDir}`,
    given,
  };
}

// ---------------------------------------------------------------------------
// per-config validation
// ---------------------------------------------------------------------------

/**
 * Validate one config file.
 * @returns {{ checked: number, refs: Array, base: string, note: string, error?: string }}
 */
function validateConfig(configArg, opts) {
  let text;
  try {
    text = readFileSync(configArg, 'utf8');
  } catch (e) {
    return { checked: 0, refs: [], base: '', note: '', error: `cannot read ${configArg}: ${e.message}` };
  }

  let cfg;
  try {
    cfg = JSON.parse(stripJsonc(text));
  } catch (e) {
    return { checked: 0, refs: [], base: '', note: '', error: `cannot parse ${configArg} as JSONC: ${e.message}` };
  }

  const { base, note } = resolveBase(configArg, opts);

  const found = [];
  collectRefs(cfg, '', found);

  // De-duplicate identical (where, ref) pairs but keep first-seen order, and keep
  // a total occurrence count for the "N/N resolve" framing.
  const seen = new Map();
  for (const r of found) {
    const key = `${r.where}::${r.ref}`;
    if (!seen.has(key)) seen.set(key, r);
  }
  const unique = [...seen.values()];

  const refs = unique.map((r) => {
    const resolved = resolve(base, r.ref);
    const ok = existsSync(resolved); // follows symlinks
    return { ...r, base, resolved, ok };
  });

  return { checked: found.length, uniqueCount: unique.length, refs, base, note };
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

function parseArgs(argv) {
  const opts = { configs: [], base: null, autoDetect: true, list: false };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--base') {
      const v = argv[++i];
      if (v === undefined) throw new Error('--base requires a directory argument');
      opts.base = v;
    } else if (a === '--no-autodetect') {
      opts.autoDetect = false;
    } else if (a === '--list') {
      opts.list = true;
    } else if (a === '--help' || a === '-h') {
      opts.help = true;
    } else {
      opts.configs.push(a);
    }
  }
  return opts;
}

function relPath(p) {
  return p.startsWith(REPO_ROOT + '/') ? p.slice(REPO_ROOT.length + 1) : p;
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
    console.log(
[
      'validate-opencode-prompt-refs.mjs — check every {file:...} prompt ref in an opencode config',
      '',
      'USAGE',
      '  node scripts/validate-opencode-prompt-refs.mjs [config...] [--base DIR] [--no-autodetect] [--list] [--help]',
      '',
      'Each ref resolves relative to the config file\'s directory (not cwd/repo root).',
      'Exit: 0 all resolve · 1 unresolved ref · 2 read/parse error.',
    ].join('\n'),
    );
    process.exit(0);
  }

  const configs = opts.configs.length > 0 ? opts.configs.map((c) => resolve(c)) : [DEFAULT_CONFIG];

  let anyUnresolved = false;
  let anyParseError = false;
  const summary = [];

  for (const path of configs) {
    const rel = relPath(path);
    const result = validateConfig(path, {
      base: opts.base,
      autoDetect: opts.autoDetect,
    });

    if (result.error) {
      anyParseError = true;
      console.error(`[ERROR] ${rel}: ${result.error}`);
      summary.push(`${rel}: PARSE ERROR`);
      continue;
    }

    console.log(`── ${rel}`);
    console.log(`   ${result.note}`);
    if (opts.list) {
      for (const r of result.refs) {
        console.log(`     ${r.ok ? 'OK  ' : 'MISS'}  ${r.where}: ${r.raw}  →  ${r.resolved}`);
      }
    }

    const unresolved = result.refs.filter((r) => !r.ok);
    if (unresolved.length === 0) {
      console.log(`[PASS] ${rel} — ${result.checked} ref(s) (${result.uniqueCount} unique), 0 unresolved, base ${relPath(result.base)}`);
      summary.push(`${rel}: PASS (${result.checked}/${result.checked} resolve)`);
      continue;
    }

    anyUnresolved = true;
    console.log(`[FAIL] ${rel} — ${unresolved.length} of ${result.checked} ref(s) unresolved, base ${relPath(result.base)}:`);
    for (const r of unresolved) {
      console.log(`   - ${r.where}: ${r.raw}`);
      console.log(`       resolved → ${r.resolved}  (does not exist)`);
    }
    summary.push(`${rel}: FAIL (${unresolved.length} unresolved of ${result.checked})`);
    console.log('');
  }

  console.log('');
  console.log(`Checked ${configs.length} config(s):`);
  for (const s of summary) console.log(`   - ${s}`);
  console.log('');

  if (anyParseError) {
    console.log('Result: ERROR — one or more configs could not be read/parsed.');
    process.exit(2);
  }
  if (anyUnresolved) {
    console.log('Result: FAIL — unresolved {file:...} prompt ref(s). Fix before relying on the affected agent(s).');
    process.exit(1);
  }
  console.log('Result: PASS — every {file:...} prompt ref resolves against its config base.');
  process.exit(0);
}

main();
