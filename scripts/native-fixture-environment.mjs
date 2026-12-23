import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import { accessSync, constants, copyFileSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, realpathSync, writeFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import { isLocalAbsolutePath, resolveLocalExecutable } from "./native-fixture-http.mjs"
import { authorizeFixtureEndpoint } from "./native-fixture-proof.mjs"
import { fixtureSystemEnvironment, requireFixtureRoot, setFixtureSubprocessEnvironment } from "./native-fixture-root.mjs"
import { fixturePath } from "./native-fixture-location.mjs"
import { fixtureJobBuildCommand, fixtureJobExecutable } from "./native-fixture-job.mjs"

const privateLocations = [
  "HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "ProgramData", "TEMP", "TMP", "TMPDIR",
  "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR",
]
const npmPaths = [
  "npm_config_prefix", "npm_config_cache", "npm_config_userconfig", "npm_config_globalconfig",
]
const daemonPaths = [
  "OPENCODE_TEST_HOME", "OPENCODE_CONFIG_DIR", "OPENCODE_CONFIG", "OPENCODE_DB",
]
const serverEnvironment = [
  ...privateLocations, ...daemonPaths, ...npmPaths,
  "CLI_CONFIG", "CLI_LOG_DESTINATION", "CLI_LOG_LEVEL", "RUST_BACKTRACE", "WSL_DISTRO_NAME",
  "CNRS_FIXTURE_URL", "CNRS_FIXTURE_PASSWORD", "CNRS_SERVER_PASSWORD", "CNRS_FIXTURE_STDIN_STOP",
  "CNRS_FIXTURE_UI_DIR", "CNRS_FIXTURE_INGRESS", "CNRS_FIXTURE_PROVIDERS", "CNRS_FIXTURE_RELEASES",
  "CNRS_FIXTURE_PANIC", "CNRS_FIXTURE_MISSIONS_READ", "CNRS_FIXTURE_MISSIONS_RUN", "CNRS_FIXTURE_WSL_KERNEL",
  "CNRS_FIXTURE_ROUTE_TRACE",
  "CNRS_PROVISION_PLUGINS", "CNRS_PLUGIN_ASSETS", "CNRS_PLUGIN_PROFILE_ROOT",
  "CNRS_HTTPS_BIND", "CNRS_HTTPS_NAME", "CNRS_TLS_CA", "CNRS_TLS_CERT", "CNRS_TLS_KEY", "CNRS_TLS_SANS",
  "CODENOMAD_PROFILE", "CODENOMAD_REMOTE_CONTROL", "CODENOMAD_NATIVE_PARENT", "CODENOMAD_MISSIONS_ENGINE",
]

function assertPathEntry(directory) {
  assert(!directory.includes(path.delimiter), `Fixture PATH entry contains the PATH delimiter: ${directory}`)
}

function setToolDirectories(env, search, tools) {
  search.forEach(assertPathEntry)
  for (const key of Object.keys(env)) if (key.toLowerCase() === "path") delete env[key]
  env.PATH = search.join(path.delimiter)
  env.CNRS_FIXTURE_TOOL_DIRS = tools.join(path.delimiter)
}

export function setFixtureToolPath(env) {
  const windows = process.platform === "win32"
  const system = windows
    ? [path.join(process.env.SystemRoot, "System32"), process.env.SystemRoot]
    : ["/usr/bin", "/bin", "/usr/sbin", "/sbin"]
  let git
  for (const raw of (process.env.PATH ?? "").split(path.delimiter)) {
    const dir = raw.trim().replace(/^"|"$/g, "")
    if (!isLocalAbsolutePath(dir)) continue
    const candidate = path.join(dir, windows ? "git.exe" : "git")
    try { accessSync(candidate, constants.X_OK) } catch { continue }
    git = resolveLocalExecutable(candidate, "fixture Git")
    break
  }
  assert(git, "An absolute local Git executable must be on PATH")
  const tools = [...new Set([path.dirname(git), path.dirname(process.execPath)].map(dir => realpathSync.native(dir)))]
  const search = [...new Set([...system.map(dir => realpathSync.native(dir)), ...tools])]
  setToolDirectories(env, search, tools)
}

export function setFixtureLocations(env, root) {
  const home = env.HOME ?? path.join(root, "home")
  const tmp = path.join(root, "tmp")
  const defaults = {
    HOME: home, USERPROFILE: home, APPDATA: path.join(home, "AppData", "Roaming"),
    LOCALAPPDATA: path.join(home, "AppData", "Local"), ProgramData: path.join(root, "ProgramData"),
    TEMP: tmp, TMP: tmp, TMPDIR: tmp, XDG_CONFIG_HOME: path.join(home, ".config"),
    XDG_DATA_HOME: path.join(home, ".local", "share"), XDG_STATE_HOME: path.join(home, ".local", "state"),
    XDG_CACHE_HOME: path.join(home, ".cache"), XDG_RUNTIME_DIR: path.join(home, ".config"),
  }
  // Only create missing defaults; the Rust launch validates all supplied paths.
  for (const [key, directory] of Object.entries(defaults)) {
    if (env[key] !== undefined) continue
    mkdirSync(fixturePath(root, directory), { recursive: true })
    env[key] = directory
  }
  if (process.platform === "win32") {
    // libuv supplies these from the parent when spawning on Windows unless explicitly set.
    const drive = path.parse(env.USERPROFILE).root.slice(0, -1)
    env.HOMEDRIVE ??= drive
    env.HOMEPATH ??= env.USERPROFILE.slice(drive.length)
  }
}

function fixtureToolTemp(env, root) {
  const temp = fixturePath(root, env.TEMP)
  assertPathEntry(temp)
  mkdirSync(temp, { recursive: true })
  return temp
}

function setFixtureLaunchPath(env, root, { noGit, mockSpawn, executable }) {
  if (!noGit) setFixtureToolPath(env)
  if (mockSpawn && !noGit) return
  const temp = fixtureToolTemp(env, root)
  const bin = mkdtempSync(path.join(temp, "fixture-forge-"))
  if (noGit) {
    // Git can also live in a system or runtime directory.
    setToolDirectories(env, [bin], [bin])
  } else {
    if (executable) shadowOpenCode(env, temp, executable)
    env.PATH = bin + path.delimiter + env.PATH
    env.CNRS_FIXTURE_TOOL_DIRS = bin + path.delimiter + env.CNRS_FIXTURE_TOOL_DIRS
  }
  if (mockSpawn) return
  const message = "Forge CLI access is unavailable in private fixtures"
  const windows = process.platform === "win32"
  const job = windows ? fixtureJobExecutable() : undefined
  for (const name of ["gh", "glab", "tea"]) {
    if (windows) {
      // Saved fixture profiles require single-link files even on the launcher's volume.
      copyFileSync(job, path.join(bin, `${name}.exe`), constants.COPYFILE_EXCL)
      writeFileSync(path.join(bin, `${name}.cmd`), `@echo ${message} 1>&2\r\n@exit /b 1\r\n`, { flag: "wx" })
    } else {
      writeFileSync(path.join(bin, name), `#!/bin/sh\nprintf '%s\\n' '${message}' >&2\nexit 1\n`, { flag: "wx", mode: 0o700 })
    }
  }
  // Probe by absolute path: PATH lookup can skip a stub on a noexec mount.
  // The Windows probe is also safe with launchers that do not recognize their forge aliases.
  const probe = spawnSync(path.join(bin, windows ? "gh.exe" : "gh"), windows ? ["--probe-pid", "0"] : [], {
    cwd: temp, env, windowsHide: true, encoding: "utf8", timeout: 5_000,
  })
  assert(probe.status === 1 && probe.stderr?.trim() === message, windows
    ? `Rebuild the fixture launcher for private forge CLI stubs: \`${fixtureJobBuildCommand}\``
    : `The fixture temporary directory must allow execution of private forge CLI stubs: ${temp}`)
  if (windows) env.NoDefaultCurrentDirectoryInExePath = "1"
}

export function prepareRustFixtureLaunch(args, suppliedEnv, { mockSpawn = false, noGit = false } = {}) {
  assert(args.length === 4 || args.length === 5, "Expected four positional fixture arguments and an optional private root")
  const supplied = path.resolve(args[4] ?? path.dirname(args[1]))
  const root = requireFixtureRoot(supplied)
  // Preserve the supplied relative spelling inside the canonical root; the server
  // still checks every component for escapes (including links created by a fixture).
  const rebase = value => {
    if (!isLocalAbsolutePath(value)) return value
    const relative = path.relative(supplied, value)
    if (path.isAbsolute(relative) || relative.split(path.sep)[0] === "..") return value
    return path.join(root, relative)
  }
  const env = fixtureSystemEnvironment()
  for (const key of serverEnvironment) if (suppliedEnv?.[key] !== undefined) env[key] = rebase(suppliedEnv[key])
  const registry = configuredFixtureRegistry(suppliedEnv)
  if (registry !== undefined) env.npm_config_registry = registry
  setFixtureLocations(env, root)
  setFixtureSubprocessEnvironment(env, root)
  setFixtureLaunchPath(env, root, { mockSpawn, noGit })
  authorizeFixtureEndpoint(env, root)
  return { args: [rebase(args[0]), rebase(args[1]), args[2], args[3], root], env }
}

export const fixtureDaemonSwitches = [
  "OPENCODE_CONFIG_PROJECT_DISABLE", "OPENCODE_DISABLE_PROJECT_CONFIG",
  "OPENCODE_DISABLE_MODELS_FETCH", "OPENCODE_DISABLE_FFF", "OPENCODE_DISABLE_AUTOUPDATE", "OPENCODE_FLAGS",
]
const daemonVariables = [...fixtureDaemonSwitches, "OPENCODE_CONFIG_CONTENT", "OPENCODE_SERVER_PASSWORD"]

export function systemOpenCodeConfigPaths(platform = process.platform, env = process.env) {
  if (platform === "win32") {
    const root = path.win32.parse(env.SystemRoot || env.WINDIR || "C:\\Windows").root || "C:\\"
    return [path.win32.join(root, "ProgramData", "opencode")]
  }
  if (platform === "darwin") {
    return ["/Library/Application Support/opencode",
      path.join("/Library/Managed Preferences", os.userInfo().username, "ai.opencode.managed.plist"),
      "/Library/Managed Preferences/ai.opencode.managed.plist"]
  }
  return ["/etc/opencode"]
}

export function assertNoSystemOpenCodeConfig(paths = systemOpenCodeConfigPaths()) {
  for (const candidate of paths) {
    const stat = lstatSync(candidate, { throwIfNoEntry: false })
    if (!stat) continue
    assert(stat.isDirectory(), `Host system OpenCode config must be absent for private fixtures: ${candidate}`)
    assert.equal(readdirSync(candidate).length, 0, `Host system OpenCode config must be empty for private fixtures: ${candidate}`)
  }
}

export function assertFixtureRegistry(registry) {
  const match = typeof registry === "string" && /^http:\/\/127\.0\.0\.1(?::(\d+))?\/?$/.exec(registry)
  const port = Number(match?.[1] ?? 80)
  assert(match && port > 0 && port <= 65535, "A fixture registry must be loopback")
}

const offlineRegistry = "http://127.0.0.1:0/"

function configuredFixtureRegistry(supplied) {
  const registry = supplied?.npm_config_registry
  if (registry === offlineRegistry && supplied.npm_config_offline === "true") return undefined
  if (registry !== undefined) assertFixtureRegistry(registry)
  return registry
}

export function prepareFixtureDaemonEnvironment(executable, cwd, supplied, directory, { noGit = false, privateGitRoot = false } = {}) {
  assert(isLocalAbsolutePath(executable), "Pass an absolute local OpenCode fixture executable")
  assert(isLocalAbsolutePath(directory), "OpenCode fixture needs an absolute private root")
  const root = requireFixtureRoot(directory)
  const registry = configuredFixtureRegistry(supplied)
  assertNoSystemOpenCodeConfig()
  const rebase = value => {
    if (!isLocalAbsolutePath(value) || value.split(/[\\/]/).includes("..")) return value
    const relative = path.relative(directory, value)
    if (path.isAbsolute(relative) || relative.split(path.sep)[0] === "..") return value
    return path.join(root, relative)
  }
  fixturePath(root, rebase(cwd))
  const env = fixtureSystemEnvironment()
  // Use only supplied profile and ambient npm locations under the fixture. A legacy launcher
  // may have started from process.env before filling in its private home.
  for (const key of [...privateLocations, ...npmPaths]) {
    const value = rebase(supplied?.[key])
    if (!isLocalAbsolutePath(value)) continue
    const relative = path.relative(root, value)
    if (!path.isAbsolute(relative) && relative.split(path.sep)[0] !== "..") env[key] = fixturePath(root, value)
  }
  for (const key of daemonPaths) if (supplied?.[key] !== undefined) env[key] = fixturePath(root, rebase(supplied[key]))
  for (const key of daemonVariables) if (supplied?.[key] !== undefined) env[key] = supplied[key]
  env.OPENCODE_TEST_HOME ??= root
  env.npm_config_prefix ??= path.join(root, "npm-prefix")
  env.npm_config_cache ??= path.join(root, "npm-cache")
  env.npm_config_userconfig ??= path.join(root, ".fixture-user.npmrc")
  env.npm_config_globalconfig ??= path.join(root, ".fixture-global.npmrc")
  env.npm_config_registry = registry ?? offlineRegistry
  env.npm_config_offline = registry === undefined ? "true" : "false"
  env.npm_config_audit = env.npm_config_fund = "false"
  setFixtureLocations(env, root)
  setFixtureSubprocessEnvironment(env, root)
  setFixtureLaunchPath(env, root, { executable, noGit })
  env.GIT_ALLOW_PROTOCOL = "file"
  if (privateGitRoot) {
    // Ranked ownership requires native Git discovery. Prove the boundary with the ceiling still in place on every start.
    const gitDir = path.join(root, ".git")
    assert(!noGit && lstatSync(gitDir).isDirectory(), "Expected a private Git checkout")
    const probe = spawnSync("git", ["rev-parse", "--show-toplevel", "--absolute-git-dir", "--git-common-dir"], {
      cwd: root, env, windowsHide: true, encoding: "utf8", timeout: 5_000,
    })
    assert.equal(probe.status, 0, "Git must discover the private fixture checkout")
    const paths = probe.stdout.trim().split(/\r?\n/).map(value => realpathSync.native(path.resolve(root, value)))
    assert.deepEqual(paths, [root, gitDir, gitDir], "Git discovery must stop inside the private fixture")
    delete env.GIT_CEILING_DIRECTORIES
  }
  for (const key of Object.keys(env)) if (/^bun_be_bun$/i.test(key)) delete env[key]
  return env
}

function shadowOpenCode(env, toolTemp, executable) {
  // Co-located tools stay usable. If an approved tool directory also
  // provides OpenCode, put a private name ahead of that executable.
  const names = /^opencode2?(?:\.(?:exe|com|bat|cmd|ps1))?$/i
  if (env.PATH.split(path.delimiter).some(dir => readdirSync(dir).some(name => names.test(name)))) {
    const bin = mkdtempSync(path.join(toolTemp, "fixture-bin-"))
    if (process.platform === "win32") {
      assert.equal(path.extname(executable).toLowerCase(), ".exe", "Use a native private OpenCode executable")
      for (const name of ["opencode.exe", "opencode2.exe"]) {
        copyFileSync(executable, path.join(bin, name), constants.COPYFILE_EXCL)
      }
    } else {
      for (const name of ["opencode", "opencode2"]) {
        writeFileSync(path.join(bin, name), "#!/bin/sh\nexit 127\n", { flag: "wx", mode: 0o700 })
      }
    }
    env.PATH = bin + path.delimiter + env.PATH
  }
}
