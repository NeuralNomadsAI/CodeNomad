import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import path from "node:path"
import test from "node:test"

const windows = process.platform === "win32"
const bash = windows ? path.join(process.env.ProgramFiles, "Git/bin/bash.exe") : "sh"
const plugin = "plugins/codenomad/plugin.mjs"
const release = (tag_name, day, prerelease = false) => ({
  tag_name, draft: false, prerelease, published_at: `2026-10-${day}T12:00:00Z`, assets: [{ name: "latest-rune.json" }],
})

const shell = `
set -eu
export TMPDIR="$PWD" HOME="$PWD"
uname() { case "$1" in -s) echo Linux;; -m) echo x86_64;; esac; }
${windows ? `python3() { python -I -B "$@"; }
# MSYS copies rather than links. Resolve the target from its link's parent.
ln() { (cd "$(dirname "$3")" && cat "$2") > linked || :; }` : ""}
curl() {
  while [ "$#" -gt 3 ]; do shift; done
  case "$1" in
    *'/releases?'*'&page=2') cp second.json "$3";;
    *'/releases?'*) cp first.json "$3";;
    *'/latest-rune.json') echo "$1" > picked; cp manifest.json "$3";;
    https://mock.invalid/archive) tar -czf "$3" -C payload .; touch downloaded;;
    *) exit 88;;
  esac
}
set -- --channel "$FEED" --dir "server home" --bin-dir bin
. ./install-server.sh
`

const powershell = `
$ErrorActionPreference = 'Stop'
function Invoke-RestMethod($Uri, $Headers) {
  switch -Wildcard ($Uri) {
    '*&page=2' { return Get-Content second.json -Raw | ConvertFrom-Json }
    'https://api.github.com/*' { return Get-Content first.json -Raw | ConvertFrom-Json }
    '*/latest-rune.json' { Set-Content picked $Uri; return Get-Content manifest.json -Raw | ConvertFrom-Json }
    default { throw "Unexpected URL: $Uri" }
  }
}
function Invoke-WebRequest($Uri, $OutFile, [switch]$UseBasicParsing) {
  if ($Uri -ne 'https://mock.invalid/archive') { throw "Unexpected URL: $Uri" }
  [IO.Compression.ZipFile]::CreateFromDirectory("$PWD/payload", $OutFile)
  Set-Content downloaded $Uri
}
& ./install-server.ps1 -Channel $env:FEED -InstallDir "server home" -Repo mock/repo
`

function simulate(ext, {
  first, second = [], version, feed = "stable", existing = "server", desktop,
  missingPlugin, bundle, error, downloaded = true,
}) {
  const root = mkdtempSync(path.resolve(".install-server-"))
  const write = (name, data) => {
    mkdirSync(path.dirname(path.join(root, name)), { recursive: true })
    writeFileSync(path.join(root, name), data)
  }
  const read = name => readFileSync(path.join(root, name), "utf8").trim()
  try {
    const ps = ext === "ps1"
    const exe = ps ? "codenomad-rs.exe" : "codenomad-rs"
    const target = ps ? "windows-x86_64-server" : "linux-x86_64-server"
    for (const file of [exe, "public/index.html", plugin]) {
      if (existing === "server" || (existing === "website" && file === "public/index.html")) write(`server home/${file}`, "old")
      if (!missingPlugin || file !== plugin) write(`payload/${file}`, "new")
    }
    if (missingPlugin) write("payload/plugins/other/plugin.mjs", "other")
    if (bundle) {
      write("payload/public/boot.js", "import './app.js'")
      write("payload/public/app_bg.wasm", Buffer.from("0061736d01000000", "hex"))
      if (bundle === "complete") write("payload/public/app.js", "export default 1")
    }
    if (desktop) write(`server home/${desktop}`, "desktop")
    if (existing) write("server home/.unrelated", "keep")
    write("first.json", JSON.stringify(first))
    write("second.json", JSON.stringify(second))
    write("manifest.json", JSON.stringify({ version, platforms: { [target]: { url: "https://mock.invalid/archive" } } }))
    let source = readFileSync(new URL(`../install-server.${ext}`, import.meta.url), "utf8")
    if (ps) {
      // Exclude the persistent user PATH operation entirely from the simulation.
      const start = source.indexOf("  $UserPath =")
      const end = source.lastIndexOf("} finally {")
      assert.ok(start > 0 && end > start)
      source = source.slice(0, start) + source.slice(end)
      assert.doesNotMatch(source, /SetEnvironmentVariable/i)
    }
    write(`install-server.${ext}`, source)
    write(`run.${ext}`, ps ? powershell : shell)
    const run = spawnSync(ps ? "pwsh" : bash, ps ? ["-NoProfile", "-File", "run.ps1"] : ["run.sh"], {
      cwd: root, encoding: "utf8", windowsHide: true, timeout: 30000,
      env: { ...process.env, FEED: feed, TEMP: root, TMP: root, HOME: root, CODENOMAD_GITHUB_REPO: "mock/repo" },
    })
    if (run.error) throw run.error
    if (error) {
      assert.notEqual(run.status, 0)
      assert.match(run.stderr, error)
      assert.equal(existsSync(path.join(root, "downloaded")), downloaded)
    } else {
      assert.equal(run.status, 0, run.stderr)
      assert.ok(read("picked").endsWith(`/v${version}/latest-rune.json`), read("picked"))
    }
    const files = existing === "website" ? ["public/index.html"] : [exe, "public/index.html", plugin]
    for (const file of files) assert.equal(read(`server home/${file}`), error ? "old" : "new")
    if (bundle === "complete") assert.equal(read("server home/public/app.js"), "export default 1")
    if (existing) assert.equal(read("server home/.unrelated"), "keep")
    const entries = existing === "website" ? ["public"] : [exe, "public", "plugins"]
    if (desktop) {
      assert.equal(read(`server home/${desktop}`), "desktop")
      entries.push(desktop)
    }
    if (existing) entries.push(".unrelated")
    assert.deepEqual(readdirSync(path.join(root, "server home")).sort(), entries.sort())
    if (!ps && !error) assert.equal(read(windows ? "linked" : "bin/codenomad-rs"), "new")
  } finally {
    rmSync(root, { force: true, recursive: true })
  }
}

for (const ext of windows ? ["sh", "ps1"] : ["sh"]) {
  const first = [release("v2.10.0", 10)]
  test(`${ext}: fresh installation accepts a complete Rune bundle and a stable build identifier`, () =>
    simulate(ext, { first: [release("v2.10.0+build.5", 10)], version: "2.10.0+build.5", existing: null, bundle: "complete" }))
  test(`${ext}: reinstall preserves unrelated files and resolves relative install paths`, () =>
    simulate(ext, { first, version: "2.10.0" }))
  test(`${ext}: a foreign public directory is not a server installation`, () =>
    simulate(ext, { first, version: "2.10.0", existing: "website", error: /unrecognized installation/ }))
  for (const desktop of ["codenomad-rune", "codenomad-rune.exe"]) {
    test(`${ext}: protects the desktop backend beside ${desktop}`, () =>
      simulate(ext, { first, version: "2.10.0", desktop, error: /desktop installation/i, downloaded: false }))
  }
  test(`${ext}: stable accepts u64 max and skips overflow in any component`, () => {
    const max = "18446744073709551615"
    const overflow = "18446744073709551616"
    simulate(ext, {
      first: [release(`v${overflow}.0.0`, 20), release(`v2.${overflow}.0`, 21),
        release(`v2.10.${overflow}`, 22), release(`v2.10.${max}`, 10), ...first],
      version: `2.10.${max}`,
    })
  })
  test(`${ext}: stable compares numeric versions across pages despite later backports`, () =>
    simulate(ext, {
      first: [release("v2.9.9", 20), release("v3.0.0-rc.1", 21), ...Array(98).fill(release("v4.0.0", 22, true))],
      second: first, version: "2.10.0",
    }))
  test(`${ext}: preview excludes alpha and ranks by publication date`, () =>
    simulate(ext, {
      first: [...first, release("v2.9.0-dev-abc", 11, true), release("v3.0.0-alpha.1", 12, true)],
      feed: "preview", version: "2.9.0-dev-abc",
    }))
  test(`${ext}: mismatched manifest aborts before archive download`, () =>
    simulate(ext, { first, version: "1.0.0", error: /version.*match/i, downloaded: false }))
  test(`${ext}: missing plugin leaves the existing installation intact`, () =>
    simulate(ext, { first, version: "2.10.0", missingPlugin: true, error: /plugin\.mjs/ }))
  test(`${ext}: boot.js and WASM without app.js leave the existing installation intact`, () =>
    simulate(ext, { first, version: "2.10.0", bundle: "missing-glue", error: /app\.js/ }))
}
