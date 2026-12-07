import assert from "node:assert/strict"
import { accessSync, constants, mkdirSync, readdirSync, realpathSync } from "node:fs"
import path from "node:path"
import { isLocalAbsolutePath, resolveLocalExecutable } from "./native-fixture-http.mjs"
import { authorizeFixtureEndpoint } from "./native-fixture-proof.mjs"
import { fixtureSystemEnvironment, requireFixtureRoot, setFixtureSubprocessEnvironment } from "./native-fixture-root.mjs"

const serverEnvironment = [
  "HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "ProgramData", "TEMP", "TMP", "TMPDIR",
  "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR",
  "CLI_CONFIG", "CLI_LOG_DESTINATION", "CLI_LOG_LEVEL", "RUST_BACKTRACE",
  "CNRS_FIXTURE_URL", "CNRS_FIXTURE_PASSWORD", "CNRS_SERVER_PASSWORD", "CNRS_FIXTURE_STDIN_STOP",
  "CNRS_FIXTURE_UI_DIR", "CNRS_FIXTURE_INGRESS", "CNRS_FIXTURE_PROVIDERS", "CNRS_FIXTURE_RELEASES",
  "CNRS_FIXTURE_PANIC", "CNRS_FIXTURE_MISSIONS_READ", "CNRS_FIXTURE_MISSIONS_RUN",
  "CNRS_PROVISION_PLUGINS", "CNRS_PLUGIN_ASSETS", "CNRS_PLUGIN_PROFILE_ROOT",
  "CNRS_HTTPS_BIND", "CNRS_HTTPS_NAME", "CNRS_TLS_CA", "CNRS_TLS_CERT", "CNRS_TLS_KEY", "CNRS_TLS_SANS",
  "CODENOMAD_PROFILE", "CODENOMAD_REMOTE_CONTROL", "CODENOMAD_NATIVE_PARENT",
  "OPENCODE_TEST_HOME", "OPENCODE_CONFIG_DIR", "OPENCODE_CONFIG", "OPENCODE_DB",
  "npm_config_prefix", "npm_config_cache", "npm_config_registry", "npm_config_userconfig", "npm_config_globalconfig",
]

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
  for (const dir of search) {
    assert(!readdirSync(dir).some(name => /^opencode2?(?:\..*)?$/i.test(name)),
      `Fixture tool directory also exposes OpenCode: ${dir}`)
  }
  for (const key of Object.keys(env)) if (key.toLowerCase() === "path") delete env[key]
  env.PATH = search.join(path.delimiter)
  env.CNRS_FIXTURE_TOOL_DIRS = tools.join(path.delimiter)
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
    const relative = path.relative(root, directory)
    assert(!path.isAbsolute(relative) && relative.split(path.sep)[0] !== "..",
      `Fixture ${key} default is outside its private root`)
    mkdirSync(directory, { recursive: true })
    env[key] = directory
  }
  if (process.platform === "win32") {
    // libuv supplies these from the parent when spawning on Windows unless explicitly set.
    const drive = path.parse(env.USERPROFILE).root.slice(0, -1)
    env.HOMEDRIVE ??= drive
    env.HOMEPATH ??= env.USERPROFILE.slice(drive.length)
  }
}

export function prepareRustFixtureLaunch(args, suppliedEnv) {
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
  setFixtureLocations(env, root)
  setFixtureSubprocessEnvironment(env, root)
  setFixtureToolPath(env)
  authorizeFixtureEndpoint(env, root)
  return { args: [rebase(args[0]), rebase(args[1]), args[2], args[3], root], env }
}
