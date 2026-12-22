const assert = require("node:assert/strict")
const test = require("node:test")
const { buildMatcher, normalizeVersionFromTag, classifyRuneInstaller, main } = require("./resolve-release-asset.cjs")

function fixture(tag, names, { options = [], env = {}, latency = 0 } = {}) {
  let time = 0
  const polls = []
  const assets = names.map((name) => ({
    name, state: "uploaded", size: 1, browser_download_url: `https://example.invalid/${name}`,
  }))
  const run = () => main({
    argv: ["--repo", "test/repo", "--release-id", "42", "--tag", tag, "--timeout-seconds", "1", ...options],
    env,
    now: () => time,
    wait: (ms) => { time += ms },
    fetch: async (url) => {
      if (assets.some((asset) => asset.browser_download_url === url)) return new Response("x")
      assert.equal(url, "https://api.github.com/repos/test/repo/releases/42")
      polls.push(time)
      time += latency
      return Response.json({ tag_name: tag, assets })
    },
  })
  return { run, polls, elapsed: () => time }
}

test("manual v2.0.0 resolves the CodeNomad 2.0 setup installer and routes it to signature verification", async () => {
  const setup = "CodeNomad-windows-x64-2.0.0-setup.exe"
  const result = await fixture("v2.0.0", ["CodeNomad-Tauri-windows-x64-2.0.0.exe", setup]).run()
  assert.equal(result.asset_name, setup)
  assert.equal(result.is_rune, true)
})

test("direct stable 2.x selects the main setup with the workflow template or the manual default", async () => {
  const setup = "CodeNomad-windows-x64-2.0.0-setup.exe"
  const legacy = "CodeNomad-Rune-windows-x64-2.0.0-setup.exe"
  for (const env of [{}, { WINGET_ASSET_NAME_TEMPLATE_INPUT: "CodeNomad-windows-x64-{version}-setup.exe" }]) {
    const result = await fixture("rune-v2.0.0", [legacy, setup], { env }).run()
    assert.equal(result.asset_name, setup)
    assert.equal(result.is_rune, true)
  }
  await assert.rejects(
    fixture("rune-v2.0.0", [legacy], { options: ["--asset-regex", ".*"] }).run(),
    /exact Windows installer name/,
  )
})

test("manual defaults preserve separate Tauri and Rune installers for 1.x", async () => {
  const tauri = "CodeNomad-Tauri-windows-x64-1.2.3.exe"
  const rune = "CodeNomad-Rune-windows-x64-1.2.3-setup.exe"
  const env = { WINGET_WINDOWS_ASSET_NAME_TEMPLATE: "Custom-{version}.exe" }
  assert.equal((await fixture("v1.2.3", [tauri, rune]).run()).asset_name, tauri)
  assert.equal((await fixture("rune-v1.2.3", [tauri, rune], { env }).run()).asset_name, rune)
})

test("workflow input takes precedence over the repository template and version default", async () => {
  const env = { WINGET_WINDOWS_ASSET_NAME_TEMPLATE: "Custom-{version}.exe" }
  const assets = ["Custom-2.0.0.exe", "Explicit-2.0.0.exe"]
  assert.equal((await fixture("v2.0.0", assets, { env }).run()).asset_name, assets[0])
  env.WINGET_ASSET_NAME_TEMPLATE_INPUT = "Explicit-{version}.exe"
  assert.equal((await fixture("v2.0.0", assets, { env }).run()).asset_name, assets[1])
})

test("a one-second timeout caps the default 15-second polling interval", async () => {
  for (const latency of [0, 200]) {
    const release = fixture("v1.2.3", [], { latency })
    await assert.rejects(release.run, /Timed out after 1s/)
    assert.equal(release.elapsed(), 1000)
    assert.deepEqual(release.polls, [0])
  }
})

test("polls before the deadline but never at the deadline", async () => {
  const release = fixture("v1.2.3", [], { options: ["--poll-interval-seconds", "0.5"] })
  await assert.rejects(release.run, /Timed out after 1s/)
  assert.deepEqual(release.polls, [0, 500])
})

test("an installer returned at the deadline is too late to download", async () => {
  const release = fixture("v2.0.0", ["CodeNomad-windows-x64-2.0.0-setup.exe"], { latency: 1000 })
  await assert.rejects(release.run, /Timed out after 1s/)
  assert.equal(release.elapsed(), 1000)
})

test("the Tauri default matches only its exact installer name", () => {
  const version = normalizeVersionFromTag("v1.2.3")
  const { regex } = buildMatcher({ version })
  assert.equal(version, "1.2.3")
  assert.match("CodeNomad-Tauri-windows-x64-1.2.3.exe", regex)
  assert.doesNotMatch("CodeNomad-Tauri-windows-x64-1x2x3.exe", regex)
  assert.doesNotMatch("CodeNomad-Rune-windows-x64-1.2.3-setup.exe", regex)
})

test("the Rune tag and override match the exact stable Rune setup executable", () => {
  const version = normalizeVersionFromTag("rune-v1.2.3")
  const { regex } = buildMatcher({
    version,
    assetNameTemplate: "CodeNomad-Rune-windows-x64-{version}-setup.exe",
  })
  assert.equal(version, "1.2.3")
  assert.match("CodeNomad-Rune-windows-x64-1.2.3-setup.exe", regex)
  assert.doesNotMatch("CodeNomad-Rune-windows-x64-1.2.3-alpha-20261201-01234567-setup.exe", regex)
  assert.doesNotMatch("CodeNomad-Tauri-windows-x64-1.2.3.exe", regex)
})

test("the Rune relay cannot classify another installer as the Rune release asset", () => {
  const tauri = "CodeNomad-Tauri-windows-x64-1.2.3.exe"
  const rune = "CodeNomad-Rune-windows-x64-1.2.3-setup.exe"
  const v2 = "CodeNomad-windows-x64-2.0.0-setup.exe"
  assert.equal(classifyRuneInstaller("v1.2.3", tauri, "1.2.3"), false)
  assert.equal(classifyRuneInstaller("rune-v1.2.3", rune, "1.2.3"), true)
  assert.equal(classifyRuneInstaller("v1.2.3", rune, "1.2.3"), true)
  assert.equal(classifyRuneInstaller("v2.0.0", v2, "2.0.0"), true)
  assert.throws(() => classifyRuneInstaller("rune-v1.2.3", tauri, "1.2.3"), /exact Windows installer name/)
  assert.throws(
    () => classifyRuneInstaller("rune-v1.2.3", "CodeNomad-windows-x64-1.2.3-setup.exe", "1.2.3"),
    /exact Windows installer name/,
  )
  assert.throws(() => classifyRuneInstaller("rune-v2.0.0", tauri, "2.0.0"), /exact Windows installer name/)
  assert.throws(() => classifyRuneInstaller("rune-v2.0.1", v2, "2.0.1"), /exact Windows installer name/)
})
