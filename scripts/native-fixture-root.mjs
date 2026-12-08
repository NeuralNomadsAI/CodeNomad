import assert from "node:assert/strict"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, writeFileSync } from "node:fs"
import path from "node:path"

const marker = ".codenomad-fixture-root"
const version = "codenomad-native-fixture-v1\n"
const gitConfig = ".fixture-gitconfig"
const gitSettings = "[credential]\n\thelper =\n"

function initialize(root) {
  writeFileSync(path.join(root, gitConfig), gitSettings, { flag: "wx" })
  writeFileSync(path.join(root, marker), version, { flag: "wx" })
  return realpathSync.native(root)
}

export function createFixtureRoot(directory) {
  mkdirSync(directory)
  return initialize(directory)
}

export function temporaryFixtureRoot(prefix) {
  return initialize(mkdtempSync(prefix))
}

// Only the live profile owner calls this after validating the existing tree
// and its Rune ownership marker, while holding the profile lease.
export function adoptLegacyFixtureRoot(root) {
  const markerPath = path.join(root, marker)
  if (!existsSync(markerPath)) {
    const configPath = path.join(root, gitConfig)
    if (existsSync(configPath)) assert.equal(readFileSync(configPath, "utf8"), gitSettings)
    else writeFileSync(configPath, gitSettings, { flag: "wx" })
    writeFileSync(markerPath, version, { flag: "wx" })
  }
  return requireFixtureRoot(root)
}

export function requireFixtureRoot(directory) {
  const root = realpathSync.native(directory)
  let contents
  try { contents = readFileSync(path.join(root, marker), "utf8") }
  catch (error) { if (error.code !== "ENOENT") throw error }
  assert.equal(contents, version, "Fixture launch requires a previously allocated private root")
  return root
}

export function fixtureSystemEnvironment(source = process.env) {
  return Object.fromEntries(Object.entries(source).filter(([key]) =>
    /^(PATH|PATHEXT|SYSTEMROOT|WINDIR|COMSPEC|SYSTEMDRIVE|OS|NUMBER_OF_PROCESSORS|PROCESSOR_ARCHITECTURE|PROGRAMFILES|PROGRAMFILES\(X86\)|PROGRAMW6432|COMMONPROGRAMFILES|COMMONPROGRAMFILES\(X86\)|COMMONPROGRAMW6432)$/i.test(key)))
}

export function setFixtureSubprocessEnvironment(env, root) {
  const system32 = process.platform === "win32" && path.join(process.env.SystemRoot, "System32")
  if (system32) {
    for (const key of Object.keys(env)) if (key.toUpperCase() === "COMSPEC") delete env[key]
    env.COMSPEC = path.join(system32, "cmd.exe")
  }
  Object.assign(env, {
    SHELL: system32 ? path.join(system32, "WindowsPowerShell", "v1.0", "powershell.exe") : "/bin/sh",
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_CONFIG_GLOBAL: path.join(root, gitConfig),
    GIT_ALLOW_PROTOCOL: "file:http:https:git",
    GIT_TERMINAL_PROMPT: "0",
    GIT_CEILING_DIRECTORIES: path.dirname(root),
    GIT_TEMPLATE_DIR: "",
  })
  return env
}
