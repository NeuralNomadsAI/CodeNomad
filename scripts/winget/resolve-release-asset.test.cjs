const assert = require("node:assert/strict")
const test = require("node:test")
const { buildMatcher, normalizeVersionFromTag, classifyRuneInstaller } = require("./resolve-release-asset.cjs")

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
  assert.equal(classifyRuneInstaller("v1.2.3", tauri, "1.2.3"), false)
  assert.equal(classifyRuneInstaller("rune-v1.2.3", rune, "1.2.3"), true)
  assert.equal(classifyRuneInstaller("v1.2.3", rune, "1.2.3"), true)
  assert.throws(() => classifyRuneInstaller("rune-v1.2.3", tauri, "1.2.3"), /exact Windows installer name/)
})
