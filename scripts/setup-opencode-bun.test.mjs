import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { createHash } from "node:crypto"
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs"
import path from "node:path"
import { test } from "node:test"
import { readOpencodeBunManifest, resolveOpencodeBun } from "../packages/opencode-plugins/scripts/opencode-bun.mjs"

const windows = process.platform === "win32"
const bash = windows ? path.join(process.env.ProgramFiles, "Git/bin/bash.exe") : "bash"
const exe = windows ? "opencode.exe" : "opencode"

function fixture(t) {
  const cwd = mkdtempSync(path.resolve(".bun setup-"))
  t.after(() => rmSync(cwd, { recursive: true, force: true }))
  const cache = path.join(cwd, "cache")
  const { version, targets } = readOpencodeBunManifest()
  const manifest = [`version ${version}`]
  for (const [target, { integrity }] of Object.entries(targets)) {
    manifest.push(`${target} fixture:offline ${integrity}`)
    const dir = path.join(cache, version, target)
    mkdirSync(dir, { recursive: true })
    writeFileSync(path.join(dir, ".integrity"), integrity)
    writeFileSync(path.join(dir, exe), '#!/bin/sh\necho "$BUN_BE_BUN:$*"\n', { mode: 0o755 })
  }
  writeFileSync(path.join(cwd, ".opencode-bun"), manifest.join("\n") + "\n")
  mkdirSync(path.join(cwd, "scripts"))
  for (const name of ["setup-opencode-bun.sh", "setup-opencode-bun.ps1"]) {
    copyFileSync(new URL(name, import.meta.url), path.join(cwd, "scripts", name))
  }
  mkdirSync(path.join(cwd, "host"))
  writeFileSync(path.join(cwd, "host", exe), "#!/bin/sh\nexit 1\n", { mode: 0o755 })
  const env = { ...process.env, CODENOMAD_OPENCODE_BUN_CACHE: cache, GITHUB_PATH: "github-path", BUN_BE_BUN: "0" }
  const run = (command, args) => execFileSync(command, args, { cwd, env, encoding: "utf8", windowsHide: true }).trim()
  const sh = script => run(bash, ["--noprofile", "--norc", "-ec", script])
  const ps = script => run("pwsh", ["-NoProfile", "-Command", `$ErrorActionPreference = 'Stop'; ${script}`])
  return { cwd, cache, sh, ps }
}

test("the published Bun PATH leaves the host OpenCode first", t => {
  const { cwd, sh, ps } = fixture(t)
  const output = sh(`
    export PATH="$PWD/host:$PATH"
    host=$(command -v opencode)
    setup() { bash scripts/setup-opencode-bun.sh "$@"; }
    setup --github-path --quiet
    dir=$(setup)
    published=$(cat github-path)
    if command -v cygpath >/dev/null; then published=$(cygpath -u "$published"); fi
    test "$dir" = "$published"
    export PATH="$dir:$PATH"
    test "$(command -v opencode)" = "$host"
    test "$(command -v bun)" = "$dir/bun"
    test "$(command -v bunx)" = "$dir/bunx"
    bun run
    bunx tool
  `)
  assert.deepEqual(output.split(/\r?\n/), ["1:run", "1:x tool"])
  if (windows) {
    // where.exe reports the forwarded arguments, including bunx's extra "x".
    const paths = ps(`
      $env:PATH = "$PWD\\host"
      & ./scripts/setup-opencode-bun.ps1 -AddToPath
      (Get-Command opencode.exe).Source
      $bin = & ./scripts/setup-opencode-bun.ps1 -PrintBin
      if (!$bin.StartsWith("$PWD\\cache\\")) { throw "Unexpected binary: $bin" }
      Copy-Item "$env:SystemRoot\\System32\\where.exe" $bin -Force
      New-Item host/x.cmd | Out-Null
      bun.cmd bun.cmd
      bunx.cmd bunx.cmd
    `)
    const dir = readFileSync(path.join(cwd, "github-path"), "utf8").trim()
    assert.deepEqual(paths.split(/\r?\n/), [
      dir, path.join(cwd, "host", exe), path.join(dir, "bun.cmd"), path.join(cwd, "host/x.cmd"), path.join(dir, "bunx.cmd"),
    ])
  }
})

test("repeated setup reuses every launcher, including across Windows shells", t => {
  const { cwd, sh, ps } = fixture(t)
  sh("bash scripts/setup-opencode-bun.sh --github-path --quiet")
  const dir = readFileSync(path.join(cwd, "github-path"), "utf8").trim()
  const files = (windows ? ["bun", "bunx", "bun.cmd", "bunx.cmd"] : ["bun", "bunx"]).map(name => path.join(dir, name))
  for (const file of files) utimesSync(file, 1000000000, 1000000000)
  const modified = () => files.map(file => statSync(file).mtimeMs)
  const before = modified()
  sh("bash scripts/setup-opencode-bun.sh --quiet")
  assert.deepEqual(modified(), before)
  if (windows) {
    assert.equal(ps("& ./scripts/setup-opencode-bun.ps1"), dir)
    assert.deepEqual(modified(), before)
  }
})

for (const source of ["cache stamp", "download"]) {
  test(`PowerShell rejects a case-only mismatch in the ${source}`, { skip: !windows }, t => {
    const { cwd, ps } = fixture(t)
    const target = path.dirname(ps("& ./scripts/setup-opencode-bun.ps1 -PrintBin"))
    const digest = createHash("sha512").update("fixture").digest("base64")
    const altered = digest.replace(/[A-Z]/, letter => letter.toLowerCase())
    const { version } = readOpencodeBunManifest()
    writeFileSync(path.join(cwd, ".opencode-bun"), `version ${version}\n${path.basename(target)} fixture:offline sha512-${altered}\n`)
    const stamp = path.join(target, ".integrity")
    if (source === "cache stamp") writeFileSync(stamp, `sha512-${digest}`)
    else rmSync(stamp)
    const result = ps(`
      function Invoke-WebRequest($Uri, $OutFile, [switch]$UseBasicParsing) {
        [IO.File]::WriteAllText($OutFile, 'fixture')
      }
      try { & ./scripts/setup-opencode-bun.ps1 } catch { $_.Exception.Message }
    `)
    assert.match(result, /^Integrity mismatch for fixture:offline/)
  })
}

const node = globalThis.Bun ? Bun.which("node") : process.execPath
test("a fresh Node process resolves the pinned binary from the shim PATH and rejects a bad stamp", { skip: !node }, t => {
  const { cwd, sh } = fixture(t)
  sh("bash scripts/setup-opencode-bun.sh --github-path --quiet")
  const dir = readFileSync(path.join(cwd, "github-path"), "utf8").trim()
  const resolver = new URL("../packages/opencode-plugins/scripts/opencode-bun.mjs", import.meta.url)
  const resolve = () => execFileSync(node, ["--input-type=module", "-e", `
    import { resolveOpencodeBun } from ${JSON.stringify(resolver.href)}
    console.log(resolveOpencodeBun().command)
  `], { cwd, env: { PATH: dir, HOME: cwd, USERPROFILE: cwd }, encoding: "utf8", windowsHide: true, stdio: "pipe" }).trim()
  const target = path.dirname(dir)
  assert.equal(resolve(), path.join(target, exe))
  writeFileSync(path.join(target, ".integrity"), "sha512-wrong")
  assert.throws(resolve, /Pinned OpenCode Bun .* not found/)
})

if (!globalThis.Bun) test("Node resolves the same binary as --print-bin from the explicit cache", t => {
  const { cwd, cache, sh } = fixture(t)
  const bin = sh(`
    bin=$(bash scripts/setup-opencode-bun.sh --print-bin)
    if command -v cygpath >/dev/null; then cygpath -w "$bin"; else echo "$bin"; fi
  `)
  const host = path.join(cwd, "host")
  copyFileSync(path.join(path.dirname(bin), ".integrity"), path.join(host, ".integrity"))
  const env = { CODENOMAD_OPENCODE_BUN_CACHE: cache, PATH: host }
  assert.equal(resolveOpencodeBun(env).command, bin)
  assert.equal(resolveOpencodeBun({ ...env, CODENOMAD_OPENCODE_BUN: path.join(host, exe) }).command, path.join(host, exe))
  assert.equal(resolveOpencodeBun({ PATH: host, CODENOMAD_OPENCODE_BUN_CACHE: cwd }).command, path.join(host, exe))
})
