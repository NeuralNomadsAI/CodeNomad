import { Schema } from "effect"
import { contractSchema, strRange, type ContractOutput } from "../schema-contract"

export const PLUGIN_VERSIONS_RPC_ID = "codenomad.plugin-versions"
export const pluginVersionEntrySchema = contractSchema(Schema.Struct({
  target: strRange(1, 4096),
  revision: Schema.String.check(Schema.isPattern(/^(?:[a-f\d]{40}|[a-f\d]{64})$/i)),
  version: strRange(1, 256).check(Schema.makeFilter(value => value === value.trim() && !/[\x00-\x1f\x7f]/.test(value))),
}))
export type PluginVersionEntry = ContractOutput<typeof pluginVersionEntrySchema>
export const pluginVersionsSchema = contractSchema(Schema.Array(pluginVersionEntrySchema.schema).check(Schema.isMaxLength(64)))

const HEX_REVISION = /^(?:[a-f\d]{40}|[a-f\d]{64})$/i
const CONTROL_OR_SPACE = /[\s\x00-\x1f\x7f]/
const SEGMENT = /^[a-zA-Z0-9_.-]+$/
const HOSTED_GIT_HOSTS = new Set(["github.com", "gitlab.com", "bitbucket.org", "gist.github.com"])
const PKG_PART = /^[a-zA-Z0-9!~*'()_-][a-zA-Z0-9.!~*'()_-]*$/
const SCP_GIT_URL = /^([a-zA-Z0-9._-]+)@([a-zA-Z0-9.-]+):(.+)$/

function validSegment(value: string): boolean {
  return value.length > 0 && value !== "." && value !== ".." && SEGMENT.test(value)
}

function isTarballPath(pathname: string): boolean {
  return /\.(?:tgz|tar\.gz|tar)$/i.test(pathname)
}

function stripFragment(value: string): string {
  const hash = value.indexOf("#")
  return hash === -1 ? value : value.slice(0, hash)
}

function validPackageName(name: string): boolean {
  if (!name || name.startsWith(".") || name.startsWith("-") || name.startsWith("_")) return false
  if (name.toLowerCase() === "node_modules" || name.toLowerCase() === "favicon.ico") return false
  if (name.startsWith("@")) {
    const slash = name.indexOf("/")
    if (slash <= 1 || slash !== name.lastIndexOf("/")) return false
    const scope = name.slice(1, slash)
    const pkg = name.slice(slash + 1)
    return PKG_PART.test(scope) && PKG_PART.test(pkg) && !pkg.startsWith(".")
  }
  return PKG_PART.test(name)
}

function stripNamedPrefix(spec: string): string {
  const at = spec.indexOf("@", 1)
  if (at === -1) return spec
  const name = spec.slice(0, at)
  const rest = spec.slice(at + 1)
  return rest && validPackageName(name) ? rest : spec
}

function isScpGitUrl(spec: string, excludedHost?: string): boolean {
  const match = SCP_GIT_URL.exec(spec)
  if (!match) return false
  const [, , host, rawPath] = match
  if (!host || !host.includes(".") || host.startsWith(".") || host.endsWith(".") || host.startsWith("-") || host.endsWith("-")) return false
  if (host.toLowerCase().replace(/^www\./, "") === excludedHost) return false
  const pathPart = stripFragment(rawPath!).replace(/\/+$/, "")
  if (!pathPart || pathPart.startsWith("//") || /^\d+$/.test(pathPart) || isTarballPath(pathPart)) return false
  const isDotGit = /\.git$/i.test(pathPart)
  const stripped = isDotGit ? pathPart.slice(0, -4) : pathPart
  return stripped.length > 0 && !stripped.endsWith("/")
}

function isHostedRepoPath(host: string, pathname: string): boolean {
  const normalized = pathname.replace(/^\/+|\/+$/g, "")
  if (!normalized || isTarballPath(normalized)) return false
  const parts = normalized.split("/")
  if (host === HOSTED_PROVIDER_HOST.sourcehut) {
    const [user, project, section] = parts
    if (!project || section !== undefined && section !== "tree") return false
    try {
      return validSegment(decodeURIComponent(user).replace(/^~/, "")) && validSegment(decodeURIComponent(project.replace(/\.git$/i, "")))
    } catch { return false }
  }
  if (parts.some(part => !validSegment(part))) return false
  if (host === "gist.github.com") {
    return (parts.length === 1 || parts.length === 2) && parts[parts.length - 1]!.toLowerCase() !== ".git"
  }
  if (host === "gitlab.com") {
    const dash = parts.indexOf("-")
    if (dash !== -1) {
      return dash >= 2 && parts[dash - 1]!.toLowerCase() !== ".git" && parts[dash + 1] === "tree" && parts.length >= dash + 3
    }
    return parts.length >= 2 && parts[parts.length - 1]!.toLowerCase() !== ".git"
  }
  if (parts.length < 2 || parts[1]!.toLowerCase() === ".git") return false
  return parts.length === 2 || (parts.length >= 4 && parts[2] === "tree")
}

const HOSTED_PROVIDER_HOST: Record<string, string> = {
  github: "github.com",
  gitlab: "gitlab.com",
  bitbucket: "bitbucket.org",
  gist: "gist.github.com",
  sourcehut: "git.sr.ht",
}

/** Classifies npm/OpenCode Git plugin specifiers without external parser dependencies. */
export function isGitPluginTarget(target: string): boolean {
  if (!target || target.length > 4096 || CONTROL_OR_SPACE.test(target)) return false
  let spec = target
  if (!/^(?:git\+)?[a-z][a-z0-9+.-]*:/i.test(spec) && !isScpGitUrl(spec)) {
    spec = stripNamedPrefix(spec)
  }
  const lower = spec.toLowerCase()

  if (lower.startsWith("git+file:")) {
    const raw = stripFragment(spec.slice("git+file:".length))
    const pathPart = raw.startsWith("//") ? raw.slice(2) : raw
    return pathPart.length > 0
  }
  if (lower.startsWith("git+ssh://")) {
    const rest = spec.slice("git+ssh://".length)
    if (!rest) return false
    if (isScpGitUrl(rest)) return true
    try {
      const url = new URL(`ssh://${rest}`)
      return url.hostname.length > 0 && url.pathname.length > 1
    } catch { return false }
  }
  if (lower.startsWith("git://") || lower.startsWith("git+http://") || lower.startsWith("git+https://")
    || lower.startsWith("git+ftp://") || lower.startsWith("git+rsync://")) {
    const normalized = `https://${spec.slice(spec.indexOf("://") + 3)}`
    try {
      const url = new URL(normalized)
      return url.hostname.length > 0 && url.pathname.length > 1
    } catch { return false }
  }
  if (lower.startsWith("ssh://")) {
    const rest = spec.slice("ssh://".length)
    if (!rest) return false
    // SourceHut supports git+ssh, but the server does not classify plain ssh as Git.
    if (isScpGitUrl(rest, HOSTED_PROVIDER_HOST.sourcehut)) return true
    try {
      const url = new URL(spec)
      const host = url.hostname.toLowerCase().replace(/^www\./, "")
      const pathname = url.pathname.replace(/\/+$/, "")
      if (!host || host === HOSTED_PROVIDER_HOST.sourcehut || !pathname || isTarballPath(pathname)) return false
      if (/\.git$/i.test(pathname) && pathname.length > 5 && !pathname.endsWith("/.git")) return true
      return HOSTED_GIT_HOSTS.has(host) && isHostedRepoPath(host, pathname)
    } catch { return false }
  }

  const hosted = /^(github|gitlab|bitbucket|gist|sourcehut):(.+)$/i.exec(spec)
  if (hosted) {
    const host = HOSTED_PROVIDER_HOST[hosted[1]!.toLowerCase()]!
    const pathPart = stripFragment(hosted[2]!)
    if (!pathPart || pathPart.startsWith("/") || pathPart.endsWith("/")) return false
    return isHostedRepoPath(host, pathPart)
  }

  if (isScpGitUrl(spec)) return true

  if (lower.startsWith("http://") || lower.startsWith("https://")) {
    try {
      const url = new URL(spec)
      const pathname = url.pathname.replace(/\/+$/, "")
      if (!url.hostname || !pathname || isTarballPath(pathname)) return false
      const host = url.hostname.toLowerCase().replace(/^www\./, "")
      if (host === HOSTED_PROVIDER_HOST.sourcehut) return url.protocol === "https:" && isHostedRepoPath(host, pathname)
      if (/\.git$/i.test(pathname)) return pathname.length > 5 && !pathname.endsWith("/.git")
      return HOSTED_GIT_HOSTS.has(host) && isHostedRepoPath(host, pathname)
    } catch { return false }
  }

  if (/^[a-z][a-z0-9+.-]*:/i.test(spec)) return false
  if (/^[@./\\~]/.test(spec)) return false

  const shorthand = stripFragment(spec)
  if (isTarballPath(shorthand)) return false
  const parts = shorthand.split("/")
  return parts.length === 2 && validSegment(parts[0]!) && validSegment(parts[1]!) && parts[1]!.toLowerCase() !== ".git"
}

export function gitPluginRevision(target: unknown, version?: unknown): string | undefined {
  if (typeof target !== "string" || typeof version !== "string" || !HEX_REVISION.test(version)) return undefined
  return isGitPluginTarget(target) ? version : undefined
}
