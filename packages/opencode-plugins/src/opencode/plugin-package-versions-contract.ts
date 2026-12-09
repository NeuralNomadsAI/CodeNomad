import { z } from "zod"

export const PLUGIN_VERSIONS_RPC_ID = "codenomad.plugin-versions"
export const pluginVersionsSchema = z.array(z.object({
  target: z.string().min(1).max(4096),
  revision: z.string().regex(/^(?:[a-f\d]{40}|[a-f\d]{64})$/i),
  version: z.string().min(1).max(256).refine(value => value === value.trim() && !/[\x00-\x1f\x7f]/.test(value)),
}).strict()).max(64)

const HEX_REVISION = /^(?:[a-f\d]{40}|[a-f\d]{64})$/i
const CONTROL_OR_SPACE = /[\s\x00-\x1f\x7f]/
const SEGMENT = /^[a-zA-Z0-9_.-]+$/
const HOSTED_GIT_HOSTS = new Set(["github.com", "gitlab.com", "bitbucket.org", "gist.github.com"])
const NAMED_SPEC = /^(?:@[a-z0-9-~][a-z0-9-._~]*\/)?[a-z0-9-~][a-z0-9-._~]*@(.+)$/
const SCP_GIT_URL = /^([a-zA-Z0-9._-]+)@([a-zA-Z0-9.-]+):(.+)$/

function validSegment(value: string): boolean {
  return value.length > 0 && value !== "." && value !== ".." && SEGMENT.test(value)
}

function isTarballPath(pathname: string): boolean {
  return /\.(?:tgz|tar\.gz|tar)$/i.test(pathname) || /(?:^|\/)(?:archive|tarball)\//i.test(pathname)
}

function stripFragment(value: string): string {
  const hash = value.indexOf("#")
  return hash === -1 ? value : value.slice(0, hash)
}

function isScpGitUrl(spec: string): boolean {
  const match = SCP_GIT_URL.exec(spec)
  if (!match) return false
  const [, , host, rawPath] = match
  if (!host || host.startsWith(".") || host.endsWith(".") || host.startsWith("-") || host.endsWith("-")) return false
  const pathPart = stripFragment(rawPath!).replace(/\/+$/, "")
  if (!pathPart || pathPart.startsWith("//") || /^\d+$/.test(pathPart) || isTarballPath(pathPart)) return false
  const isDotGit = /\.git$/i.test(pathPart)
  if (!host.includes(".") && !isDotGit) return false
  const stripped = isDotGit ? pathPart.slice(0, -4) : pathPart
  return stripped.length > 0 && !stripped.endsWith("/")
}

function isHostedRepoPath(host: string, pathname: string): boolean {
  const normalized = pathname.replace(/^\/+|\/+$/g, "")
  if (!normalized || isTarballPath(normalized)) return false
  const parts = normalized.split("/")
  if (parts.some(part => !validSegment(part))) return false
  if (host === "gist.github.com") return parts.length === 1 || parts.length === 2
  if (host === "gitlab.com") return parts.length >= 2 && !parts.includes("-")
  return parts.length === 2
}

/** Classifies npm/OpenCode Git plugin specifiers without external parser dependencies. */
export function isGitPluginTarget(target: string): boolean {
  if (!target || target.length > 4096 || CONTROL_OR_SPACE.test(target)) return false
  let spec = target
  if (!/^(?:git\+)?[a-z][a-z0-9+.-]*:/i.test(spec) && !isScpGitUrl(spec)) {
    const named = NAMED_SPEC.exec(spec)
    if (named?.[1]) spec = named[1]
  }
  const lower = spec.toLowerCase()

  if (lower.startsWith("git+file://")) {
    return stripFragment(spec.slice("git+file://".length)).length > 0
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
  if (lower.startsWith("git://") || lower.startsWith("git+http://") || lower.startsWith("git+https://")) {
    const normalized = lower.startsWith("git+") ? spec.slice(4) : `https://${spec.slice(6)}`
    try {
      const url = new URL(normalized)
      return url.hostname.length > 0 && url.pathname.length > 1
    } catch { return false }
  }
  if (lower.startsWith("ssh://")) {
    try {
      const url = new URL(spec)
      const host = url.hostname.toLowerCase().replace(/^www\./, "")
      const pathname = url.pathname.replace(/\/+$/, "")
      if (!host || !pathname || isTarballPath(pathname)) return false
      if (/\.git$/i.test(pathname) && pathname.length > 5 && !pathname.endsWith("/.git")) return true
      return HOSTED_GIT_HOSTS.has(host) && isHostedRepoPath(host, pathname)
    } catch { return false }
  }

  const hosted = /^(github|gitlab|bitbucket|gist):(.+)$/i.exec(spec)
  if (hosted) {
    const provider = hosted[1]!.toLowerCase()
    const pathPart = stripFragment(hosted[2]!)
    if (!pathPart || pathPart.startsWith("/") || pathPart.endsWith("/") || isTarballPath(pathPart)) return false
    const parts = pathPart.split("/")
    if (parts.some(part => !validSegment(part))) return false
    if (provider === "gist") return parts.length === 1 || parts.length === 2
    if (provider === "gitlab") return parts.length >= 2
    return parts.length === 2 && parts[1]!.toLowerCase() !== ".git"
  }

  if (isScpGitUrl(spec)) return true

  if (lower.startsWith("http://") || lower.startsWith("https://")) {
    try {
      const url = new URL(spec)
      const pathname = url.pathname.replace(/\/+$/, "")
      if (!url.hostname || !pathname || isTarballPath(pathname)) return false
      if (/\.git$/i.test(pathname)) return pathname.length > 5 && !pathname.endsWith("/.git")
      const host = url.hostname.toLowerCase().replace(/^www\./, "")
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
