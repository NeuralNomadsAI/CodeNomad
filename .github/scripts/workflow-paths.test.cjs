const assert = require("node:assert/strict")
const fs = require("node:fs")
const path = require("node:path")
const test = require("node:test")

const REPO_ROOT = path.resolve(__dirname, "../..")
const WORKFLOWS_DIR = path.join(REPO_ROOT, ".github/workflows")

function listFiles(dir, predicate) {
  const out = []
  if (!fs.existsSync(dir)) return out
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name)
    if (entry.isDirectory()) out.push(...listFiles(full, predicate))
    else if (!predicate || predicate(full)) out.push(full)
  }
  return out
}

test("hardcoded repository paths referenced in release and CI workflows exist", () => {
  const workflows = listFiles(WORKFLOWS_DIR, (p) => /\.ya?ml$/i.test(p))
  assert.ok(workflows.length > 0, "expected workflow files")

  const missing = []
  const macosBundleFiles = new Set()

  for (const wfPath of workflows) {
    const relWf = path.relative(REPO_ROOT, wfPath).replace(/\\/g, "/")
    const lines = fs.readFileSync(wfPath, "utf8").split(/\r?\n/)

    for (let i = 0; i < lines.length; i++) {
      const line = lines[i]
      if (/^\s*#/.test(line)) continue

      // 1. Local reusable actions / workflows: uses: ./.github/...
      for (const m of line.matchAll(/\buses:\s+\.\/(\.github\/[^\s"'#]+)/g)) {
        const target = path.join(REPO_ROOT, m[1])
        if (!fs.existsSync(target)) missing.push(`${relWf}:${i + 1} -> ${m[1]}`)
      }

      // 2. fetch_repo_file "<path>" calls in gate checks
      for (const m of line.matchAll(/\bfetch_repo_file\s+"([^"$]+)"/g)) {
        const target = path.join(REPO_ROOT, m[1])
        if (!fs.existsSync(target)) missing.push(`${relWf}:${i + 1} -> ${m[1]}`)
      }

      // 3. Explicit shell loops checking repository source files (e.g. macos_bundle_resources_dir)
      const forMatch = line.match(/\bfor\s+\w+\s+in\s+([^;]+);\s*do\b/)
      if (forMatch) {
        const tokens = forMatch[1].trim().split(/\s+/)
        const nextBlock = lines.slice(i, i + 14).join("\n")
        for (const token of tokens) {
          if (/^(?:packages|crates|scripts|\.github|images)\/[A-Za-z0-9_.\-\/]+\.[A-Za-z0-9]+$/.test(token)) {
            const target = path.join(REPO_ROOT, token)
            if (!fs.existsSync(target)) missing.push(`${relWf}:${i + 1} -> ${token}`)
            if (nextBlock.includes("macos_bundle_resources_dir")) macosBundleFiles.add(token)
          }
        }
      }

      // 4. Direct script invocations: bun/node/bash/pwsh/python3 (./)?(.github/scripts|scripts)/...
      for (const m of line.matchAll(/\b(?:bun|node|bash|pwsh|python3)\s+(?:-[A-Za-z]+\s+)*(?:\.\/)?((?:\.github\/)?scripts\/[A-Za-z0-9_.\-\/]+\.(?:mjs|cjs|js|ts|sh|ps1|py))\b/g)) {
        const target = path.join(REPO_ROOT, m[1])
        if (!fs.existsSync(target)) missing.push(`${relWf}:${i + 1} -> ${m[1]}`)
      }

      // 5. Single-line or multi-line (block scalar) sparse-checkout paths
      const sparseMatch = line.match(/^(\s*)sparse-checkout:\s*(.*)$/)
      if (sparseMatch) {
        const baseIndent = sparseMatch[1].length
        const value = sparseMatch[2].trim()
        if (value === "|" || value === "|-" || value === ">") {
          for (let j = i + 1; j < lines.length; j++) {
            const sub = lines[j]
            if (!sub.trim()) continue
            const subIndent = sub.match(/^(\s*)/)[1].length
            if (subIndent <= baseIndent) break
            const entry = sub.trim()
            if (entry && !entry.startsWith("#") && !entry.includes("*") && !entry.includes("$")) {
              const target = path.join(REPO_ROOT, entry)
              if (!fs.existsSync(target)) missing.push(`${relWf}:${j + 1} -> ${entry}`)
            }
          }
        } else if (value && !value.includes("*") && !value.includes("$")) {
          const target = path.join(REPO_ROOT, value)
          if (!fs.existsSync(target)) missing.push(`${relWf}:${i + 1} -> ${value}`)
        }
      }
    }
  }

  assert.deepEqual(missing, [], `Missing repository paths referenced by workflows:\n${missing.join("\n")}`)
  assert.ok(macosBundleFiles.size >= 2, "expected macos_bundle_resources_dir server-rs file checks")
  for (const rel of macosBundleFiles) {
    const content = fs.readFileSync(path.join(REPO_ROOT, rel), "utf8")
    assert.ok(
      content.includes("macos_bundle_resources_dir"),
      `${rel} is checked by release workflow for macos_bundle_resources_dir but does not contain it`,
    )
  }
})

test("iOS Objective-C sources avoid Clang @available() (incompatible with Rust dist -nodefaultlibs)", () => {
  const objcFiles = ["ios", "apple"].flatMap((dir) =>
    listFiles(path.join(REPO_ROOT, "packages/rune-app", dir), (p) => /\.(?:m|mm)$/.test(p)),
  )
  assert.ok(objcFiles.length > 0, "expected iOS Objective-C sources")

  const offenders = []
  for (const file of objcFiles) {
    const rel = path.relative(REPO_ROOT, file).replace(/\\/g, "/")
    const lines = fs.readFileSync(file, "utf8").split(/\r?\n/)
    lines.forEach((line, idx) => {
      if (/@available\s*\(/.test(line)) offenders.push(`${rel}:${idx + 1}: ${line.trim()}`)
    })
  }
  assert.deepEqual(
    offenders,
    [],
    `Found @available(...) in iOS ObjC sources (use NSProcessInfo.isOperatingSystemAtLeastVersion: instead):\n${offenders.join("\n")}`,
  )
})

test("Android manifest has no duplicate attributes and static res does not collide with staged launcher icons", () => {
  const manifestPath = path.join(REPO_ROOT, "packages/rune-app/android/src/main/AndroidManifest.xml")
  const manifest = fs.readFileSync(manifestPath, "utf8")
  const appTag = manifest.match(/<application\b[^>]*>/)
  assert.ok(appTag, "expected <application> tag in AndroidManifest.xml")

  const seen = new Set()
  const duplicateAttrs = []
  for (const m of appTag[0].matchAll(/\b([A-Za-z0-9_:-]+)\s*=/g)) {
    const attr = m[1]
    if (seen.has(attr)) duplicateAttrs.push(attr)
    seen.add(attr)
  }
  assert.deepEqual(duplicateAttrs, [], `Duplicate <application> attributes in AndroidManifest.xml: ${duplicateAttrs.join(", ")}`)

  // scripts/rune/bundle-android.mjs stages ic_launcher* into target/rune-android/res at bundle time.
  const resDir = path.join(REPO_ROOT, "packages/rune-app/android/src/main/res")
  const colliding = listFiles(resDir, (p) => {
    const rel = path.relative(resDir, p).replace(/\\/g, "/")
    return /(?:^|\/)ic_launcher/.test(rel) || rel === "values/colors.xml"
  }).map((p) => path.relative(REPO_ROOT, p).replace(/\\/g, "/"))
  assert.deepEqual(
    colliding,
    [],
    `Static Android launcher resources collide with bundle-android.mjs staged resources:\n${colliding.join("\n")}`,
  )
})
