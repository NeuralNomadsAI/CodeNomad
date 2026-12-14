import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import { after, describe, it } from "node:test"

import { ForgeRepositoryOpener, forgeWebUrl } from "./open-repository"
import { parseRemoteUrl, readForgeRemote } from "./remote"
import { SharedLoads } from "./shared-loads"
import { anonymousTransport, includedCliTransport, parseIncludedResponse, preferCli, readBoundedText, teaTransport, type ProcessRunner } from "./transport"

const roots: string[] = []
after(() => { for (const root of roots) rmSync(root, { recursive: true, force: true }) })

function git(directory: string, ...args: string[]) {
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !/^GIT_/i.test(key)))
  execFileSync("git", ["-C", directory, ...args], { env, windowsHide: true })
}

function checkout(remotes: Record<string, string>): string {
  const directory = mkdtempSync(path.join(tmpdir(), "codenomad-forge-"))
  roots.push(directory)
  git(directory, "init", "-q")
  for (const [name, url] of Object.entries(remotes)) git(directory, "remote", "add", name, url)
  return directory
}

async function until(check: () => boolean, label = "condition reached") {
  for (let attempt = 0; attempt < 500 && !check(); attempt++) await new Promise(resolve => setTimeout(resolve, 10))
  assert.ok(check(), label)
}

const included = (status: number, headers: Record<string, string>, body: unknown) =>
  `HTTP/2.0 ${status} X\r\n${Object.entries(headers).map(([name, value]) => `${name}: ${value}`).join("\r\n")}\r\n\r\n${JSON.stringify(body)}`

type Call = { command: string; args: string[] }
function cli(respond: (call: Call) => { stdout?: string; stderr?: string; code?: number | string }) {
  const calls: Call[] = []
  const run: ProcessRunner = async (command, args) => {
    calls.push({ command, args })
    const result = respond({ command, args })
    return { stdout: result.stdout ?? "", stderr: result.stderr ?? "", code: result.code ?? 0 }
  }
  return { run, calls }
}

function web(respond: (url: string) => { status: number; headers?: Record<string, string>; body?: unknown }) {
  const urls: string[] = []
  const fetcher = (async (input: string | URL) => {
    urls.push(String(input))
    const result = respond(String(input))
    return new Response(result.body === undefined ? null : JSON.stringify(result.body), { status: result.status, headers: result.headers })
  }) as typeof fetch
  return { fetcher, urls }
}

describe("forge remotes", () => {
  it("parses HTTPS, SSH and scp-like remotes, and nothing else", () => {
    assert.deepEqual(parseRemoteUrl("https://github.com/NeuralNomadsAI/CodeNomad.git"), { host: "github.com", path: "NeuralNomadsAI/CodeNomad" })
    assert.deepEqual(parseRemoteUrl("git@GitLab.com:group/sub/project.git"), { host: "gitlab.com", path: "group/sub/project" })
    assert.deepEqual(parseRemoteUrl("ssh://git@codeberg.org:2222/forgejo/forgejo"), { host: "codeberg.org", path: "forgejo/forgejo" })
    assert.deepEqual(parseRemoteUrl("https://user:secret@git.example.com/team/app/"), { host: "git.example.com", path: "team/app" })
    for (const url of ["C:/repos/app", "C:\\repos\\app", "/srv/git/app.git", "file:///srv/app", "https://github.com/only-owner", "git@host:../escape/x", "",
      "git@localhost#ignored:team/app", "git@host?x:team/app", "git@host\\evil:team/app", "https://host/team/app%3Fq", "https://ho_st/team/app",
      "https://dev.azure.com/Org/My%20Project/_git/Repo", "https://host/team/r%C3%A9po", "https://host/team/My Project"]) {
      assert.equal(parseRemoteUrl(url), undefined, url)
    }
  })

  it("accepts bracketed IPv6 forges, validated as such", () => {
    assert.deepEqual(parseRemoteUrl("https://[::1]:8443/team/app.git"), { host: "[::1]:8443", path: "team/app" })
    assert.deepEqual(parseRemoteUrl("ssh://git@[2001:db8::1]:2222/team/app"), { host: "[2001:db8::1]", path: "team/app" })
    assert.equal(parseRemoteUrl("https://[nothing]/team/app"), undefined)
  })

  it("keeps an HTTPS forge's port, which an SSH transport port is not", () => {
    assert.deepEqual(parseRemoteUrl("https://git.example.com:8443/team/app.git"), { host: "git.example.com:8443", path: "team/app" })
    assert.deepEqual(parseRemoteUrl("ssh://git@git.example.com:2222/team/app.git"), { host: "git.example.com", path: "team/app" })
    assert.equal(forgeWebUrl("gitea", "git.example.com:8443", "team/app", "issue", 1), "https://git.example.com:8443/team/app/issues/1")
  })

  it("prefers the upstream of a fork, then origin, then any forge remote", async () => {
    assert.deepEqual(await readForgeRemote(checkout({ origin: "https://github.com/me/app.git", upstream: "https://github.com/team/app.git" })),
      { host: "github.com", path: "team/app", name: "upstream" })
    assert.deepEqual(await readForgeRemote(checkout({ backup: "/srv/app.git", origin: "git@gitlab.com:team/app.git" })),
      { host: "gitlab.com", path: "team/app", name: "origin" })
    assert.deepEqual(await readForgeRemote(checkout({ mirror: "https://codeberg.org/team/app" })), { host: "codeberg.org", path: "team/app", name: "mirror" })
    assert.equal(await readForgeRemote(checkout({})), undefined)
  })

  it("finds a partial clone's remote, listed with its filter", async () => {
    const root = checkout({ origin: "https://github.com/team/app.git" })
    git(root, "config", "remote.origin.promisor", "true")
    git(root, "config", "remote.origin.partialclonefilter", "blob:none")
    assert.deepEqual(await readForgeRemote(root), { host: "github.com", path: "team/app", name: "origin" })
  })

  it("builds each forge's web page for an item", () => {
    assert.equal(forgeWebUrl("github", "github.com", "o/r", "pullRequest", 7), "https://github.com/o/r/pull/7")
    assert.equal(forgeWebUrl("gitlab", "gitlab.com", "g/s/p", "pullRequest", 7), "https://gitlab.com/g/s/p/-/merge_requests/7")
    assert.equal(forgeWebUrl("gitea", "codeberg.org", "o/r", "issue", 7), "https://codeberg.org/o/r/issues/7")
  })

  it("repository detection ignores inherited Git directory redirection and observes cancellation", async () => {
    const foreign = checkout({ origin: "https://github.com/other/repo.git" })
    const previous = process.env.GIT_DIR
    try {
      process.env.GIT_DIR = path.join(foreign, ".git")
      const root = checkout({ origin: "https://gitlab.com/group/project.git" })
      assert.deepEqual(await readForgeRemote(root), { host: "gitlab.com", path: "group/project", name: "origin" })
      const controller = new AbortController(); controller.abort(new Error("cancelled"))
      await assert.rejects(readForgeRemote(root, controller.signal), /cancelled/)
    } finally { if (previous === undefined) delete process.env.GIT_DIR; else process.env.GIT_DIR = previous }
  })
})

describe("forge transports", () => {
  it("falls back for both concurrent public reads when the CLI is absent", async () => {
    const missing = cli(() => ({ code: "ENOENT" }))
    const api = web(() => ({ status: 200, body: [] }))
    const base = "https://api.github.com/"
    const transport = preferCli(includedCliTransport("gh", "github.com", missing.run), anonymousTransport(base, api.fetcher))!
    const paths = ["repos/o/r/issues", "repos/o/r/pulls"]
    const reads = await Promise.allSettled(paths.map(path => transport.request(path, new AbortController().signal)))
    assert.deepEqual(reads.map(read => read.status), ["fulfilled", "fulfilled"])
    assert.deepEqual(api.urls.sort(), paths.map(path => base + path))
  })

  it("parses the status, headers and body that gh and glab print with -i", () => {
    const response = parseIncludedResponse(included(200, { "X-Total": "3", Link: "<x>; rel=next" }, [{ a: 1 }]))
    assert.deepEqual([response?.status, response?.headers.get("x-total"), response?.body], [200, "3", '[{"a":1}]'])
    assert.equal(parseIncludedResponse("gh: not found"), undefined)
  })

  it("reads tea's status from stderr, since tea exits 0 on HTTP errors", async () => {
    const { run, calls } = cli(() => ({ stdout: '{"message":"not found"}', stderr: "HTTP/1.1 404 Not Found\nX-Total-Count: 0\n" }))
    const response = await teaTransport("work", run).request("repos/o/r/issues/9", new AbortController().signal)
    assert.deepEqual([response.status, response.headers.get("x-total-count")], [404, "0"])
    assert.deepEqual(calls[0]!.args, ["api", "--login", "work", "-i", "/repos/o/r/issues/9"])
  })

  it("bounds anonymous bodies while streaming and refuses a larger declared length unread", async () => {
    let pulled = 0
    const stream = new ReadableStream<Uint8Array>({ pull(controller) { pulled += 1024 * 1024; controller.enqueue(new Uint8Array(1024 * 1024)) } })
    await assert.rejects(readBoundedText(new Response(stream), 4 * 1024 * 1024), /too large/)
    assert.ok(pulled <= 6 * 1024 * 1024, `stopped reading at ${pulled} bytes`)
    let read = false
    const declared = new Response(new ReadableStream({ pull() { read = true } }), { headers: { "Content-Length": String(10 * 1024 * 1024) } })
    await assert.rejects(readBoundedText(declared), /too large/)
    assert.equal(read, false)
  })
})

describe("forge repository opener", () => {
  it("opens public forges through signed-in CLI and falls back to anonymous access", async () => {
    const directory = checkout({ origin: "https://github.com/o/r.git" })
    const { run } = cli(() => ({ stdout: included(200, {}, { id: 1 }) }))
    const opened = await new ForgeRepositoryOpener({ run }).openRepository(directory)
    assert.equal(opened.status, "ok")
    if (opened.status !== "ok") return
    assert.deepEqual(opened.repository, { provider: "github", host: "github.com", path: "o/r", webUrl: "https://github.com/o/r", access: "cli" })
    const response = await opened.transport.request("user", new AbortController().signal)
    assert.equal(response.status, 200)

    const signedOut = cli(() => ({ code: "ENOENT" }))
    const { fetcher, urls } = web(() => ({ status: 200, body: { id: 2 } }))
    const fallback = await new ForgeRepositoryOpener({ run: signedOut.run, fetcher }).openRepository(directory)
    assert.equal(fallback.status, "ok")
    if (fallback.status !== "ok") return
    await fallback.transport.request("user", new AbortController().signal)
    assert.equal(fallback.transport.access, "anonymous")
    assert.deepEqual(urls, ["https://api.github.com/user"])
  })

  it("refuses self-hosted forges without a signed-in CLI and local remotes", async () => {
    const noCli = cli(() => ({ code: 1 }))
    const anywhere = web(() => ({ status: 200, body: {} }))
    assert.deepEqual(await new ForgeRepositoryOpener({ run: noCli.run, fetcher: anywhere.fetcher })
      .openRepository(checkout({ origin: "https://git.example.com/team/app" })), { status: "unavailable", reason: "unsupported_host" })
    assert.deepEqual(await new ForgeRepositoryOpener({ run: noCli.run })
      .openRepository(checkout({ origin: "/srv/app.git" })), { status: "unavailable", reason: "no_remote" })
    assert.deepEqual(anywhere.urls, [])
  })

  it("starts nothing for a caller already gone, and cancels self-hosted discovery once its callers leave", async () => {
    const calls: string[] = []
    const discovery: AbortSignal[] = []
    const run: ProcessRunner = async (command, args, signal) => {
      calls.push(`${command} ${args.join(" ")}`)
      if (args[0] === "auth" && signal) {
        discovery.push(signal)
        await new Promise<void>(resolve => signal.addEventListener("abort", () => resolve(), { once: true }))
        return { stdout: "", stderr: "", code: "ABORT_ERR" }
      }
      return { stdout: "", stderr: "", code: 1 }
    }
    const forge = new ForgeRepositoryOpener({ run })
    const gone = new AbortController()
    gone.abort()
    await assert.rejects(forge.openRepository(checkout({ origin: "https://github.com/o/r" }), false, gone.signal))
    assert.deepEqual(calls, [])
    const caller = new AbortController()
    const read = forge.openRepository(checkout({ origin: "https://git.example.com/team/app" }), false, caller.signal).catch(error => error)
    await until(() => discovery.length === 1, "discovery asks the CLIs")
    caller.abort()
    await read
    assert.equal(discovery[0]!.aborted, true, "discovery is cancelled with its last caller")
  })

  it("never evicts a running shared load, so identical callers keep sharing it", async () => {
    const loads = new SharedLoads<string>(30_000, 2, () => 0)
    let held!: (value: string) => void, started = 0
    const first = loads.get("held", false, () => { started++; return new Promise(resolve => { held = resolve }) })
    for (const key of ["a", "b", "c", "d"]) await loads.get(key, false, async () => key)
    const again = loads.get("held", false, async () => { started++; return "second" })
    held("first")
    assert.deepEqual([await first, await again, started], ["first", "first", 1])
  })
})
