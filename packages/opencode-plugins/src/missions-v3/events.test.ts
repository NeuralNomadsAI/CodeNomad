import assert from "node:assert/strict"
import fs from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { describe, it } from "node:test"
import { evaluateConditions } from "./events"

describe("missions-v3 event condition security & forge filtering", () => {
  it("rejects intermediate symlink traversal and leaf symlinks in files-changed", async () => {
    const base = await fs.mkdtemp(path.join(os.tmpdir(), "missions-v3-sec-"))
    const root = path.join(base, "project")
    const outside = path.join(base, "outside")
    try {
      await fs.mkdir(root, { recursive: true })
      await fs.mkdir(outside, { recursive: true })
      await fs.writeFile(path.join(outside, "secret.txt"), "top-secret")
      await fs.writeFile(path.join(root, "legit.txt"), "ok")

      const linkDir = path.join(root, "linked")
      const linkType = process.platform === "win32" ? "junction" : "dir"
      await fs.symlink(outside, linkDir, linkType)

      const traversal = await evaluateConditions(
        [{ kind: "files-changed", paths: ["linked/secret.txt"] }],
        root,
        [],
      )
      assert.equal(traversal.status, "unread")
      assert.match(traversal.error ?? "", /Symlink|escapes/i)

      const missingThroughLink = await evaluateConditions(
        [{ kind: "files-changed", paths: ["linked/does-not-exist.txt"] }],
        root,
        [],
      )
      assert.equal(missingThroughLink.status, "unread")
      assert.match(missingThroughLink.error ?? "", /Symlink/i)

      const ok = await evaluateConditions(
        [{ kind: "files-changed", paths: ["legit.txt"] }],
        root,
        [],
      )
      assert.equal(ok.status, "unchanged")
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  })

  it("restricts branch-commits directory to root, rejects leading-dash refs, and passes --end-of-options", async () => {
    const base = await fs.mkdtemp(path.join(os.tmpdir(), "missions-v3-git-"))
    const root = path.join(base, "project")
    const sub = path.join(root, "packages", "app")
    const outside = path.join(base, "outside")
    try {
      await fs.mkdir(sub, { recursive: true })
      await fs.mkdir(outside, { recursive: true })
      await fs.symlink(outside, path.join(root, "symdir"), process.platform === "win32" ? "junction" : "dir")

      const gitCalls: Array<{ dir: string; args: string[] }> = []
      const runGit = async (dir: string, args: string[]) => {
        gitCalls.push({ dir, args })
        return "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
      }

      const absDir = await evaluateConditions(
        [{ kind: "branch-commits", ref: "refs/heads/main", directory: outside }],
        root,
        [],
        { runGit },
      )
      assert.equal(absDir.status, "unread")
      assert.equal(gitCalls.length, 0)

      const parentEscape = await evaluateConditions(
        [{ kind: "branch-commits", ref: "refs/heads/main", directory: "../outside" }],
        root,
        [],
        { runGit },
      )
      assert.equal(parentEscape.status, "unread")
      assert.equal(gitCalls.length, 0)

      const symlinkDir = await evaluateConditions(
        [{ kind: "branch-commits", ref: "refs/heads/main", directory: "symdir" }],
        root,
        [],
        { runGit },
      )
      assert.equal(symlinkDir.status, "unread")
      assert.equal(gitCalls.length, 0)

      const dashRef = await evaluateConditions(
        [{ kind: "branch-commits", ref: "--all" }],
        root,
        [],
        { runGit },
      )
      assert.equal(dashRef.status, "unread")
      assert.equal(gitCalls.length, 0)

      const valid = await evaluateConditions(
        [{ kind: "branch-commits", ref: "refs/heads/main", directory: "packages/app" }],
        root,
        [],
        { runGit },
      )
      assert.equal(valid.status, "unchanged")
      assert.equal(gitCalls.length, 1)
      assert.deepEqual(gitCalls[0]!.args, ["rev-parse", "--verify", "--end-of-options", "refs/heads/main"])
      const legacy = await evaluateConditions(
        [{ kind: "branch-commits", ref: "refs/heads/main", directory: root }],
        root, [], { runGit },
      )
      assert.equal(legacy.status, "unchanged")
      assert.equal(gitCalls[1]?.dir, root)
    } finally {
      await fs.rm(base, { recursive: true, force: true })
    }
  })

  it("validates repository slugs and forge provider/host match before calling transport", async () => {
    const requests: string[] = []
    const makeForge = (provider: "github" | "gitlab" | "gitea", host: string) => ({
      openRepository: async () => ({
        status: "ok" as const,
        repository: { provider, host, path: "org/repo", webUrl: `https://${host}/org/repo`, access: "cli" as const },
        transport: {
          access: "cli" as const,
          request: async (endpoint: string) => {
            requests.push(endpoint)
            return { status: 200, headers: new Map<string, string>(), body: JSON.stringify({ commit: { sha: "1234567890abcdef" } }) }
          },
        },
      }),
    })

    for (const badSlug of ["../evil", "org/repo?x=1", "org/repo#frag", "noslash", "org/.."]) {
      const res = await evaluateConditions(
        [{ kind: "remote-branch-commits", provider: "github", host: "github.com", repository: badSlug, ref: "main" }],
        "/repo",
        [],
        { forge: makeForge("github", "github.com") },
      )
      assert.equal(res.status, "unread", `expected rejection for slug: ${badSlug}`)
    }
    assert.equal(requests.length, 0)

    const wrongProvider = await evaluateConditions(
      [{ kind: "remote-branch-commits", provider: "gitlab", host: "github.com", repository: "org/repo", ref: "main" }],
      "/repo",
      [],
      { forge: makeForge("github", "github.com") },
    )
    assert.equal(wrongProvider.status, "unread")
    assert.match(wrongProvider.error ?? "", /Forge mismatch/i)

    const wrongHost = await evaluateConditions(
      [{ kind: "repository-activity", provider: "github", host: "evil.example", repository: "org/repo", activity: "issues" }],
      "/repo",
      [],
      { forge: makeForge("github", "github.com") },
    )
    assert.equal(wrongHost.status, "unread")
    assert.match(wrongHost.error ?? "", /Forge mismatch/i)
    assert.equal(requests.length, 0)

    for (const badRef of ["..", "refs/heads/..", "refs/heads/.", "refs/heads/"]) {
      const res = await evaluateConditions(
        [{ kind: "remote-branch-commits", provider: "github", host: "github.com", repository: "org/repo", ref: badRef }],
        "/repo",
        [],
        { forge: makeForge("github", "github.com") },
      )
      assert.equal(res.status, "unread", `expected rejection for ref: ${badRef}`)
    }

    const goodHostCase = await evaluateConditions(
      [{ kind: "remote-branch-commits", provider: "github", host: "GitHub.com", repository: "org/repo", ref: "main" }],
      "/repo",
      [],
      { forge: makeForge("github", "github.com") },
    )
    assert.equal(goodHostCase.status, "unchanged")
    assert.equal(requests.length, 1)
  })

  it("only wakes a migrated merge rule for a newly merged pull request", async () => {
    const term = { kind: "repository-activity", provider: "github", host: "github.com", repository: "org/repo", event: "pull-request-merged" } as const
    const before = "2026-01-01T10:00:00Z"
    const after = "2026-01-01T11:00:00Z"
    const pull = {
      number: 2, title: "A change", html_url: "https://github.com/org/repo/pull/2",
      user: { login: "alice" }, created_at: before, updated_at: before,
      pull_request: { merged_at: null as string | null },
    }
    let responseDate = before
    const forge = {
      openRepository: async () => ({
        status: "ok" as const,
        repository: { provider: "github" as const, host: "github.com", path: "org/repo", webUrl: "https://github.com/org/repo", access: "cli" as const },
        transport: {
          access: "cli" as const,
          request: async () => ({
            status: 200, headers: new Map([["date", responseDate]]),
            body: JSON.stringify([pull, { ...pull, number: 1, html_url: "https://github.com/org/repo/issues/1", pull_request: undefined }]),
          }),
        },
      }),
    }
    const baseline = await evaluateConditions([term], "/repo", [], { forge })
    assert.equal(baseline.status, "unchanged")
    responseDate = after
    pull.updated_at = after
    const edit = await evaluateConditions([term], "/repo", baseline.checkpoints, { forge })
    assert.equal(edit.status, "unchanged")
    pull.pull_request.merged_at = after
    const merge = await evaluateConditions([term], "/repo", edit.checkpoints, { forge })
    assert.equal(merge.status, "changed")
    const replay = await evaluateConditions([term], "/repo", merge.checkpoints, { forge })
    assert.equal(replay.status, "unchanged")
  })

  it("queries /pulls for github-pull-request and honors author filtering in repository-activity and github-pull-request", async () => {
    const requestedEndpoints: string[] = []
    const items = [
      { id: 1, updated_at: "2026-01-01T00:00:00Z", user: { login: "alice" } },
      { id: 2, updated_at: "2026-01-02T00:00:00Z", user: { login: "bob" } },
    ]
    const githubTransport = () => ({
      access: "cli" as const,
      request: async (endpoint: string) => {
        requestedEndpoints.push(endpoint)
        return { status: 200, headers: new Map<string, string>(), body: JSON.stringify(items) }
      },
    })

    const prRes = await evaluateConditions(
      [{ kind: "github-pull-request", repository: "org/repo", author: "alice" }],
      "/repo",
      [],
      { githubTransport },
    )
    assert.equal(prRes.status, "unchanged")
    assert.ok(requestedEndpoints[0]?.startsWith("repos/org/repo/pulls?"))

    // Bob's PR changing should NOT trigger Alice's author-filtered checkpoint
    items[1]!.updated_at = "2026-01-03T00:00:00Z"
    const prResBobChanged = await evaluateConditions(
      [{ kind: "github-pull-request", repository: "org/repo", author: "alice" }],
      "/repo",
      prRes.checkpoints,
      { githubTransport },
    )
    assert.equal(prResBobChanged.status, "unchanged")

    // Alice's PR changing SHOULD trigger
    items[0]!.updated_at = "2026-01-04T00:00:00Z"
    const prResAliceChanged = await evaluateConditions(
      [{ kind: "github-pull-request", repository: "org/repo", author: "alice" }],
      "/repo",
      prRes.checkpoints,
      { githubTransport },
    )
    assert.equal(prResAliceChanged.status, "changed")

    // repository-activity also honors author filter
    const repoEndpoints: string[] = []
    const repoItems = [
      { id: 10, updated_at: "2026-01-01T00:00:00Z", user: { login: "alice" } },
      { id: 11, updated_at: "2026-01-01T00:00:00Z", user: { login: "bob" } },
    ]
    const forge = {
      openRepository: async () => ({
        status: "ok" as const,
        repository: { provider: "github" as const, host: "github.com", path: "org/repo", webUrl: "https://github.com/org/repo", access: "cli" as const },
        transport: {
          access: "cli" as const,
          request: async (endpoint: string) => {
            repoEndpoints.push(endpoint)
            return { status: 200, headers: new Map<string, string>(), body: JSON.stringify(repoItems) }
          },
        },
      }),
    }
    const act1 = await evaluateConditions(
      [{ kind: "repository-activity", provider: "github", host: "github.com", repository: "org/repo", activity: "issues", author: "alice" }],
      "/repo",
      [],
      { forge },
    )
    assert.equal(act1.status, "unchanged")
    assert.ok(repoEndpoints[0]?.includes("creator=alice"))

    repoItems[1]!.updated_at = "2026-02-01T00:00:00Z"
    const act2 = await evaluateConditions(
      [{ kind: "repository-activity", provider: "github", host: "github.com", repository: "org/repo", activity: "issues", author: "alice" }],
      "/repo",
      act1.checkpoints,
      { forge },
    )
    assert.equal(act2.status, "unchanged")
  })
})
