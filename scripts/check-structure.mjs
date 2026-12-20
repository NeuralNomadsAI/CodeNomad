#!/usr/bin/env bun
/**
 * Structural ratchet for CodeNomad:
 * 1. Prevents new files over the line-count thresholds and stops oversized files from growing.
 * 2. Prevents new bidirectional cross-domain `crate::` cycles in `rune-app` and `server-rs`.
 * 3. Prevents new `Symbol.for(...)` process-global singletons in `missions-v3`.
 *
 * Usage:
 *   bun scripts/check-structure.mjs          # verify against scripts/structure-baseline.json
 *   bun scripts/check-structure.mjs --triangles # also show three-domain cycles and their source files
 *   bun scripts/check-structure.mjs --update # tighten scripts/structure-baseline.json after checking
 */
import { execFileSync } from "node:child_process"
import { existsSync, readFileSync, writeFileSync } from "node:fs"
import path from "node:path"
import { fileURLToPath } from "node:url"
import {
  extractRustCrateDomains,
  isTestOnlyCfgExpr,
  resolveChildModulePaths,
  stripRustNonCode,
} from "./structure/rust-deps.mjs"
import { extractMissionsGlobals } from "./structure/ts-globals.mjs"

export { extractMissionsGlobals, extractRustCrateDomains, isTestOnlyCfgExpr, stripRustNonCode }

export const MAX_SOURCE_LINES = 800
export const MAX_TEST_LINES = 1000

const CODE_EXTENSIONS = /\.(?:rs|ts|tsx|mts|cts|mjs|js|jsx|cjs)$/
const CYCLE_ROOTS = ["packages/rune-app/src", "packages/server-rs/src"]
const ROOT_ENTRY_FILES = new Set(["lib.rs", "main.rs"])
const MISSIONS_DIR = "packages/opencode-plugins/src/missions-v3/"

const compareCodeUnits = (a, b) => (a < b ? -1 : a > b ? 1 : 0)

export function isTestPath(rel) {
  const normalized = rel.replace(/\\/g, "/")
  const parts = normalized.split("/")
  const file = parts.pop() ?? ""
  const isRust = file.toLowerCase().endsWith(".rs")
  for (const dir of parts) {
    const lower = dir.toLowerCase()
    if (
      lower === "tests" ||
      lower === "__tests__" ||
      lower === "fixtures" ||
      lower.startsWith("test_") ||
      lower.startsWith("tests_") ||
      lower.startsWith("test-") ||
      lower.startsWith("tests-") ||
      lower.endsWith("_tests") ||
      (!isRust && lower.endsWith("_test"))
    ) {
      return true
    }
  }
  const stem = file.replace(/\.[^.]+$/, "").toLowerCase()
  return (
    stem === "test" ||
    stem === "tests" ||
    stem === "test-harness" ||
    stem.startsWith("test-") ||
    stem.startsWith("tests-") ||
    stem.startsWith("test_") ||
    stem.startsWith("tests_") ||
    stem.endsWith(".test") ||
    stem.endsWith(".spec") ||
    (!isRust && stem.endsWith("_test")) ||
    stem.endsWith("_tests") ||
    stem.endsWith("-test") ||
    stem.endsWith("-tests")
  )
}

export function countLines(buffer) {
  if (buffer.length === 0) return 0
  let lines = 0
  for (let i = 0; i < buffer.length; i++) {
    if (buffer[i] === 0x0a) lines++
  }
  return buffer[buffer.length - 1] === 0x0a ? lines : lines + 1
}

function listTrackedFiles(rootDir) {
  const raw = execFileSync("git", ["ls-files", "-co", "--exclude-standard", "-z"], {
    cwd: rootDir,
    maxBuffer: 64 * 1024 * 1024,
  })
  return raw
    .toString("utf8")
    .split("\0")
    .filter(Boolean)
    .map((p) => p.replace(/\\/g, "/"))
}

function resolveExternalRustTests(rootList, testList, prodList, validDomains) {
  const prodFiles = new Set()
  const testOnlyFiles = new Set()
  const testOnlyPrefixes = []
  const normalProdFiles = new Set()
  const explicitProdFiles = new Set()
  const normalTestFiles = new Set()
  const explicitTestFiles = new Set()
  const addTarget = (fileSet, modeNormal, modeExplicit, modDecl, files) => {
    for (const f of files) {
      fileSet.add(f)
      if (modDecl.path) modeExplicit.add(f)
      else modeNormal.add(f)
    }
  }
  const modesFor = (rel, modeNormal, modeExplicit) => {
    const modes = []
    if (modeNormal.has(rel) || !modeExplicit.has(rel)) modes.push(false)
    if (modeExplicit.has(rel)) modes.push(true)
    return modes
  }
  const recordMods = (parentRel, externalMods, allTestOnly = false) => {
    const testModes = allTestOnly
      ? modesFor(parentRel, normalTestFiles, explicitTestFiles)
      : modesFor(parentRel, normalProdFiles, explicitProdFiles)
    for (const fromExplicit of testModes) {
      for (const modDecl of externalMods.test) {
        const { files, dirPrefix } = resolveChildModulePaths(parentRel, modDecl, fromExplicit)
        addTarget(testOnlyFiles, normalTestFiles, explicitTestFiles, modDecl, files)
        if (!testOnlyPrefixes.includes(dirPrefix)) testOnlyPrefixes.push(dirPrefix)
      }
      for (const modDecl of externalMods.prod) {
        const { files, dirPrefix } = resolveChildModulePaths(parentRel, modDecl, fromExplicit)
        if (allTestOnly) {
          addTarget(testOnlyFiles, normalTestFiles, explicitTestFiles, modDecl, files)
          if (!testOnlyPrefixes.includes(dirPrefix)) testOnlyPrefixes.push(dirPrefix)
        } else {
          addTarget(prodFiles, normalProdFiles, explicitProdFiles, modDecl, files)
        }
      }
    }
  }

  const innerTestOnlyFiles = new Set()
  for (const { rel, text } of rootList) {
    const externalMods = { test: [], prod: [] }
    extractRustCrateDomains(text, validDomains, externalMods)
    if (externalMods.innerTestOnly) innerTestOnlyFiles.add(rel)
    recordMods(rel, externalMods, Boolean(externalMods.innerTestOnly))
  }

  const testFileMods = []
  for (const { rel, text } of testList) {
    const externalMods = { test: [], prod: [] }
    extractRustCrateDomains(text, validDomains, externalMods)
    testFileMods.push({ rel, externalMods })
    recordMods(rel, externalMods, true)
  }

  const targetsByRel = new Map()
  const fileMods = []
  for (const { rel, text } of prodList) {
    const externalMods = { test: [], prod: [] }
    const targets = extractRustCrateDomains(text, validDomains, externalMods)
    if (externalMods.innerTestOnly) innerTestOnlyFiles.add(rel)
    fileMods.push({ rel, externalMods })
    targetsByRel.set(rel, targets)
  }

  const rootProdFiles = new Set(prodFiles)
  const rootNormalProd = new Set(normalProdFiles)
  const rootExplicitProd = new Set(explicitProdFiles)
  let isExternalTestOnly = (rel) => innerTestOnlyFiles.has(rel)
  let prevKey = ""
  for (;;) {
    for (const { rel, externalMods } of testFileMods) {
      recordMods(rel, externalMods, true)
    }
    const nextProd = new Set(rootProdFiles)
    const nextNormalProd = new Set(rootNormalProd)
    const nextExplicitProd = new Set(rootExplicitProd)
    for (const { rel, externalMods } of fileMods) {
      if (isExternalTestOnly(rel)) continue
      for (const fromExplicit of modesFor(rel, normalProdFiles, explicitProdFiles)) {
        for (const modDecl of externalMods.prod) {
          const { files } = resolveChildModulePaths(rel, modDecl, fromExplicit)
          addTarget(nextProd, nextNormalProd, nextExplicitProd, modDecl, files)
        }
      }
    }
    normalProdFiles.clear()
    for (const f of nextNormalProd) normalProdFiles.add(f)
    explicitProdFiles.clear()
    for (const f of nextExplicitProd) explicitProdFiles.add(f)

    for (const { rel, externalMods } of fileMods) {
      const hasNormal = normalProdFiles.has(rel) || normalTestFiles.has(rel)
      const hasExplicit = explicitProdFiles.has(rel) || explicitTestFiles.has(rel)
      const modes = []
      if (hasNormal || !hasExplicit) modes.push(false)
      if (hasExplicit) modes.push(true)
      for (const fromExplicit of modes) {
        for (const modDecl of externalMods.test) {
          const { files, dirPrefix } = resolveChildModulePaths(rel, modDecl, fromExplicit)
          addTarget(testOnlyFiles, normalTestFiles, explicitTestFiles, modDecl, files)
          if (!testOnlyPrefixes.includes(dirPrefix)) testOnlyPrefixes.push(dirPrefix)
        }
      }
    }
    isExternalTestOnly = (rel) =>
      innerTestOnlyFiles.has(rel) ||
      (!nextProd.has(rel) &&
        (testOnlyFiles.has(rel) || testOnlyPrefixes.some((p) => rel.startsWith(p))))
    for (const { rel, externalMods } of fileMods) {
      const testModes = []
      if (normalTestFiles.has(rel)) testModes.push(false)
      if (explicitTestFiles.has(rel)) testModes.push(true)
      if (testModes.length === 0 && isExternalTestOnly(rel)) testModes.push(false)
      if (testModes.length === 0) continue
      for (const fromExplicit of testModes) {
        for (const modDecl of externalMods.prod) {
          const { files, dirPrefix } = resolveChildModulePaths(rel, modDecl, fromExplicit)
          addTarget(testOnlyFiles, normalTestFiles, explicitTestFiles, modDecl, files)
          if (!testOnlyPrefixes.includes(dirPrefix)) testOnlyPrefixes.push(dirPrefix)
        }
      }
    }
    const keyOf = (set) => [...set].sort(compareCodeUnits).join("\0")
    const nextKey = [
      keyOf(testOnlyFiles),
      [...testOnlyPrefixes].sort(compareCodeUnits).join("\0"),
      keyOf(nextProd),
      keyOf(normalProdFiles),
      keyOf(explicitProdFiles),
      keyOf(normalTestFiles),
      keyOf(explicitTestFiles),
    ].join("\x01")
    if (nextKey === prevKey) break
    prevKey = nextKey
  }

  return { isExternalTestOnly, targetsByRel }
}

export function collectMetrics(rootDir, trackedFiles = listTrackedFiles(rootDir), triangles) {
  const oversizedFiles = {}
  const pendingRustLineCounts = new Map()
  const externalTestPaths = new Set()
  const domainFiles = new Map(CYCLE_ROOTS.map((r) => [r, new Map()]))
  const rootEntries = new Map(CYCLE_ROOTS.map((r) => [r, []]))
  const testEntries = new Map(CYCLE_ROOTS.map((r) => [r, []]))
  const otherRustRoots = []
  const otherRustTests = []
  const otherRustMods = []
  const missionsGlobals = new Set()

  for (const rel of trackedFiles) {
    if (rel.startsWith("vendor/") || !CODE_EXTENSIONS.test(rel)) continue
    const fullPath = path.join(rootDir, rel)
    if (!existsSync(fullPath)) continue

    const buf = readFileSync(fullPath)
    const lines = countLines(buf)
    const testFile = isTestPath(rel)
    let deferredRustLimit = false

    if (rel.endsWith(".rs")) {
      const text = buf.toString("utf8")
      let matchedCycleRoot = false
      for (const root of CYCLE_ROOTS) {
        const prefix = `${root}/`
        if (!rel.startsWith(prefix)) continue
        matchedCycleRoot = true
        if (testFile) {
          testEntries.get(root).push({ rel, text })
          break
        }
        const rest = rel.slice(prefix.length)
        const slash = rest.indexOf("/")
        if (slash === -1 && ROOT_ENTRY_FILES.has(rest)) {
          rootEntries.get(root).push({ rel, text })
          deferredRustLimit = true
          pendingRustLineCounts.set(rel, lines)
          break
        }
        deferredRustLimit = true
        pendingRustLineCounts.set(rel, lines)
        const domain = slash !== -1 ? rest.slice(0, slash) : rest.slice(0, -3)
        const byDomain = domainFiles.get(root)
        if (!byDomain.has(domain)) byDomain.set(domain, [])
        byDomain.get(domain).push({ rel, text })
        break
      }
      if (!matchedCycleRoot) {
        if (testFile) {
          otherRustTests.push({ rel, text })
        } else {
          deferredRustLimit = true
          pendingRustLineCounts.set(rel, lines)
          const base = path.posix.basename(rel)
          if (ROOT_ENTRY_FILES.has(base)) otherRustRoots.push({ rel, text })
          else otherRustMods.push({ rel, text })
        }
      }
    }

    if (!deferredRustLimit) {
      const limit = testFile ? MAX_TEST_LINES : MAX_SOURCE_LINES
      if (lines > limit) {
        oversizedFiles[rel] = lines
      }
    }

    if (!testFile && rel.startsWith(MISSIONS_DIR) && /\.(?:ts|tsx|mts|cts|js|jsx|mjs|cjs)$/.test(rel)) {
      const relName = rel.slice(MISSIONS_DIR.length)
      for (const entry of extractMissionsGlobals(relName, buf.toString("utf8"))) {
        missionsGlobals.add(entry)
      }
    }
  }

  const recordRustLineLimit = (rel, isExternalTest) => {
    const lineCount = pendingRustLineCounts.get(rel)
    if (lineCount === undefined) return
    const limit = isExternalTest ? MAX_TEST_LINES : MAX_SOURCE_LINES
    if (lineCount > limit) oversizedFiles[rel] = lineCount
    if (isExternalTest) externalTestPaths.add(rel)
  }

  const cycles = {}
  for (const [root, byDomain] of domainFiles.entries()) {
    const domains = [...byDomain.keys()].sort(compareCodeUnits)
    const validDomains = new Set(domains)
    const prodList = []
    for (const src of domains) {
      for (const entry of byDomain.get(src)) prodList.push(entry)
    }

    const { isExternalTestOnly, targetsByRel } = resolveExternalRustTests(
      rootEntries.get(root),
      testEntries.get(root),
      prodList,
      validDomains,
    )

    for (const { rel } of rootEntries.get(root)) {
      recordRustLineLimit(rel, isExternalTestOnly(rel))
    }

    const edges = new Map(domains.map(domain => [domain, new Map()]))
    for (const src of domains) {
      const outgoing = edges.get(src)
      for (const { rel } of byDomain.get(src)) {
        const externalTest = isExternalTestOnly(rel)
        recordRustLineLimit(rel, externalTest)
        if (externalTest) continue
        for (const target of targetsByRel.get(rel) ?? []) {
          if (target === src || !validDomains.has(target)) continue
          if (!outgoing.has(target) || rel < outgoing.get(target)) outgoing.set(target, rel)
        }
      }
    }
    const pairs = []
    // Start at the smallest domain so each directed cycle appears once.
    for (const [a, outgoing] of edges) {
      for (const [b, ab] of outgoing) {
        if (b <= a) continue
        if (edges.get(b).has(a)) pairs.push(`${a} <-> ${b}`)
        if (!triangles) continue
        for (const [c, bc] of edges.get(b)) {
          if (c <= a) continue
          const ca = edges.get(c).get(a)
          if (ca) triangles.push(`${root}: ${a} -> ${b} -> ${c} -> ${a}\n  ${ab}\n  ${bc}\n  ${ca}`)
        }
      }
    }
    cycles[root] = pairs.sort(compareCodeUnits)
  }

  if (otherRustRoots.length > 0 || otherRustMods.length > 0) {
    const { isExternalTestOnly } = resolveExternalRustTests(
      otherRustRoots,
      otherRustTests,
      otherRustMods,
      new Set(),
    )
    for (const { rel } of otherRustRoots) {
      recordRustLineLimit(rel, isExternalTestOnly(rel))
    }
    for (const { rel } of otherRustMods) {
      recordRustLineLimit(rel, isExternalTestOnly(rel))
    }
  }

  triangles?.sort(compareCodeUnits)
  const result = {
    thresholds: {
      sourceLines: MAX_SOURCE_LINES,
      testLines: MAX_TEST_LINES,
    },
    oversizedFiles: Object.fromEntries(
      Object.entries(oversizedFiles).sort(([a], [b]) => compareCodeUnits(a, b)),
    ),
    cycles,
    missionsGlobals: [...missionsGlobals].sort(compareCodeUnits),
  }
  Object.defineProperty(result, "externalTestPaths", {
    value: externalTestPaths,
    enumerable: false,
  })
  return result
}

export function compareAgainstBaseline(metrics, baseline) {
  const violations = []
  const baseFiles = baseline.oversizedFiles ?? {}
  const externalTests = metrics.externalTestPaths ?? new Set()

  for (const [rel, lines] of Object.entries(metrics.oversizedFiles)) {
    const limit = isTestPath(rel) || externalTests.has(rel) ? MAX_TEST_LINES : MAX_SOURCE_LINES
    if (!(rel in baseFiles)) {
      violations.push(`New oversized file: ${rel} (${lines} lines > ${limit})`)
    } else if (lines > baseFiles[rel]) {
      violations.push(
        `Oversized file grew: ${rel} (${lines} lines > baseline ${baseFiles[rel]})`,
      )
    }
  }

  for (const [root, pairs] of Object.entries(metrics.cycles)) {
    const allowed = new Set(baseline.cycles?.[root] ?? [])
    for (const pair of pairs) {
      if (!allowed.has(pair)) {
        violations.push(`New bidirectional cycle in ${root}: ${pair}`)
      }
    }
  }

  const allowedGlobals = new Set(baseline.missionsGlobals ?? [])
  for (const entry of metrics.missionsGlobals) {
    if (!allowedGlobals.has(entry)) {
      violations.push(`New missions-v3 globalThis singleton: ${entry}`)
    }
  }

  return violations
}

function main() {
  const scriptDir = path.dirname(fileURLToPath(import.meta.url))
  const rootDir = path.resolve(scriptDir, "..")
  const baselinePath = path.join(scriptDir, "structure-baseline.json")
  const update = process.argv.includes("--update")

  if (!existsSync(baselinePath)) {
    console.error(`Missing baseline file: ${baselinePath}`)
    process.exit(1)
  }

  const baseline = JSON.parse(readFileSync(baselinePath, "utf8"))
  const triangles = process.argv.includes("--triangles") ? [] : undefined
  const metrics = collectMetrics(rootDir, undefined, triangles)
  if (triangles) {
    for (const cycle of triangles) console.log(cycle)
    console.log(`${triangles.length} three-domain cycles (informational).`)
  }
  const violations = compareAgainstBaseline(metrics, baseline)

  if (violations.length > 0) {
    console.error(`Structural ratchet failed (${violations.length} violation(s)):`)
    for (const v of violations) console.error(`  - ${v}`)
    console.error(
      "Split oversized code or break new cycles instead of raising limits.",
    )
    process.exit(1)
  }

  // Tightening one limit must never approve an unrelated regression in the checkout.
  if (update) {
    writeFileSync(baselinePath, `${JSON.stringify(metrics, null, 2)}\n`, "utf8")
    console.log(`Updated ${path.relative(rootDir, baselinePath)}`)
  }
  const cycleCount = Object.values(metrics.cycles).reduce((n, arr) => n + arr.length, 0)
  console.log(
    `Structure check OK (${Object.keys(metrics.oversizedFiles).length} oversized tracked, ` +
      `${cycleCount} bidirectional pairs, ${metrics.missionsGlobals.length} missions-v3 globals).`,
  )
}

if (import.meta.main || process.argv[1] === fileURLToPath(import.meta.url)) {
  main()
}
