// Read the positional backend's persisted identity with the service CLI's embedded Bun.
import { readFileSync } from "node:fs"
import { dirname, join, resolve } from "node:path"

const [state, envFile, format = process.platform === "win32" ? "windows" : "systemd"] = process.argv.slice(2)
// systemd EnvironmentFile unquotes paths; the Windows supervisor passes values literally.
function systemdPath(raw) {
  const value = raw.trim()
  if (value.startsWith("'") && value.endsWith("'")) return value.slice(1, -1)
  if (value.startsWith('"') && value.endsWith('"')) return value.slice(1, -1).replace(/\\(["\\$`])/g, "$1")
  return value.replace(/\\(.)/g, "$1")
}
const env = new Map()
const assignment = format === "systemd" ? /^\s*(CLI_CONFIG|HOME)\s*=(.*)$/ : /^(CLI_CONFIG|USERPROFILE)=(.*)$/
for (const line of readFileSync(envFile, "utf8").split(/\r?\n/)) {
  const pair = assignment.exec(line)
  if (pair) env.set(pair[1], format === "systemd" ? systemdPath(pair[2]) : pair[2])
}

// bench.rs defaults to host.data. Location::resolve treats relative paths as
// relative to the service working directory, and JSON selects its YAML sibling.
const input = (env.get("CLI_CONFIG") ?? "host.data").trim() || "~/.config/codenomad"
const location = input.startsWith("~/")
  ? resolve(state, env.get(format === "systemd" ? "HOME" : "USERPROFILE"), input.slice(2))
  : resolve(state, input)
const config = /\.ya?ml$/i.test(location) ? location
  : join(/\.json$/i.test(location) ? dirname(location) : location, "config.yaml")
// Uuid::try_parse accepts simple, hyphenated, braced and URN forms. /api/meta emits hyphenated UUIDs.
let id = Bun.YAML.parse(readFileSync(config, "utf8"))?.server?.serverId
if (typeof id !== "string") process.exit(1)
if (/^[0-9a-f]{32}$/i.test(id)) id = id.replace(/(.{8})(.{4})(.{4})(.{4})(.{12})/, "$1-$2-$3-$4-$5")
else if (id.startsWith("{") && id.endsWith("}")) id = id.slice(1, -1)
else if (id.startsWith("urn:uuid:")) id = id.slice(9)
if (!/^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(id)) process.exit(1)
console.log(id.toLowerCase())
