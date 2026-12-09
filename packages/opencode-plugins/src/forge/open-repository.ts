import { readForgeRemote, type ForgeRemote } from "./remote"
import { RequestBudget, SharedLoads } from "./shared-loads"
import {
  anonymousTransport, findTeaLogin, includedCliTransport, preferCli, runProcess, teaTransport,
  type ForgeTransport, type ProcessRunner,
} from "./transport"

export type ForgeProvider = "github" | "gitlab" | "gitea"
export type ForgeWorkItemKind = "issue" | "pullRequest"
export type ForgeUnavailableReason = "no_remote" | "unsupported_host" | "sign_in" | "rate_limited"

export interface ForgeRepository {
  provider: ForgeProvider
  host: string
  path: string
  webUrl: string
  access: "cli" | "anonymous"
}

export type OpenForgeRepositoryResult =
  | { status: "ok"; repository: ForgeRepository; transport: ForgeTransport }
  | { status: "unavailable"; reason: ForgeUnavailableReason }

/** Public forges read anonymously when no CLI is signed in; any other host needs a CLI signed in to it. */
const PUBLIC_FORGES: Record<string, ForgeProvider> = {
  "github.com": "github",
  "gitlab.com": "gitlab",
  "codeberg.org": "gitea",
  "gitea.com": "gitea",
}

const REPOSITORY_TTL_MS = 60_000
const CACHE_LIMIT = 200
const MAX_RUNNING = 4
const MAX_QUEUED = 16

type Resolved = { remote: ForgeRemote & { name: string }; provider: ForgeProvider; transport: ForgeTransport } | ForgeUnavailableReason

function anonymousBase(provider: ForgeProvider, host: string): string {
  if (provider === "github") return host === "github.com" ? "https://api.github.com/" : `https://${host}/api/v3/`
  if (provider === "gitlab") return `https://${host}/api/v4/`
  return `https://${host}/api/v1/`
}

/** The page of the repository's web interface for one item. */
export function forgeWebUrl(provider: ForgeProvider, host: string, path: string, kind?: ForgeWorkItemKind, number?: number): string {
  const base = `https://${host}/${path}`
  if (!kind || !number) return base
  if (provider === "gitlab") return `${base}/-/${kind === "issue" ? "issues" : "merge_requests"}/${number}`
  if (provider === "github") return `${base}/${kind === "issue" ? "issues" : "pull"}/${number}`
  return `${base}/${kind === "issue" ? "issues" : "pulls"}/${number}`
}

/** Shared repository detection and bounded transport for repository activity readers. */
export class ForgeRepositoryOpener {
  private readonly repositories: SharedLoads<Resolved>
  private readonly budget = new RequestBudget(MAX_RUNNING, MAX_QUEUED)
  private readonly run: ProcessRunner
  private readonly fetcher: typeof fetch

  constructor(options: { run?: ProcessRunner; fetcher?: typeof fetch; now?: () => number } = {}) {
    const now = options.now ?? Date.now
    this.repositories = new SharedLoads(REPOSITORY_TTL_MS, CACHE_LIMIT, now)
    this.run = options.run ?? runProcess
    this.fetcher = options.fetcher ?? fetch
  }

  async openRepository(directory: string, fresh = false, signal?: AbortSignal): Promise<OpenForgeRepositoryResult> {
    const resolved = await this.repositories.get(directory, fresh, shared => this.identify(directory, shared), signal)
    if (typeof resolved === "string") return { status: "unavailable", reason: resolved }
    const { remote, provider, transport } = resolved
    return {
      status: "ok",
      repository: {
        provider,
        host: remote.host,
        path: remote.path,
        webUrl: forgeWebUrl(provider, remote.host, remote.path),
        access: transport.access,
      },
      transport: {
        get access() { return transport.access },
        request: (path: string, live: AbortSignal) => this.budget.run(live, () => transport.request(path, live)),
      },
    }
  }

  private async identify(directory: string, signal: AbortSignal): Promise<Resolved> {
    const remote = await readForgeRemote(directory, signal)
    if (signal.aborted) throw signal.reason
    if (!remote) return "no_remote"
    const known = PUBLIC_FORGES[remote.host]
    const run: ProcessRunner = (command, args) => this.budget.run(signal, () => this.run(command, args, signal))
    // A self-hosted forge is identified, and read, only through a CLI the user signed in to it.
    const provider = known ?? await this.signedInProvider(remote.host, run)
    if (!provider) return "unsupported_host"
    const anonymous = known ? anonymousTransport(anonymousBase(provider, remote.host), this.fetcher) : undefined
    const cli = provider === "github" ? includedCliTransport("gh", remote.host, this.run)
      : provider === "gitlab" ? includedCliTransport("glab", remote.host, this.run)
      : await findTeaLogin(remote.host, run).then(login => login ? teaTransport(login, this.run) : undefined)
    const transport = preferCli(cli, anonymous)
    return transport ? { remote, provider, transport } : "sign_in"
  }

  private async signedInProvider(host: string, run: ProcessRunner): Promise<ForgeProvider | undefined> {
    if ((await run("gh", ["auth", "status", "--hostname", host])).code === 0) return "github"
    if ((await run("glab", ["auth", "status", "--hostname", host])).code === 0) return "gitlab"
    if (await findTeaLogin(host, run)) return "gitea"
    return undefined
  }
}

export const forgeRepositoryOpener = new ForgeRepositoryOpener()
export const openForgeRepository = (directory: string, fresh = false, signal?: AbortSignal) =>
  forgeRepositoryOpener.openRepository(directory, fresh, signal)
