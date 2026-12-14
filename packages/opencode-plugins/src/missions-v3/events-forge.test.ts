import assert from "node:assert/strict"
import { createHash } from "node:crypto"
import { describe, it } from "node:test"
import { conditionKey, evaluateConditions, type EventEvaluatorDeps } from "./events"
import type { MissionEventCheckpointV3, MissionEventConditionV3 } from "./schema"

const source = { provider: "github", host: "github.com", repository: "org/repo" } as const
const before = "2026-01-01T10:00:00Z", after = "2026-01-01T11:00:00Z"

function issue(number: number, login: string, created_at = after) {
  return {
    number, title: "Work", html_url: `https://github.com/org/repo/issues/${number}`,
    user: { login }, created_at, updated_at: created_at,
  }
}

function pull(number: number, login: string, created_at = after) {
  return { ...issue(number, login, created_at), html_url: `https://github.com/org/repo/pull/${number}` }
}

function fakeForge(rows: (path: string) => unknown[], date: () => string, creator?: string): EventEvaluatorDeps {
  const transport = {
    access: "cli" as const,
    request: async (endpoint: string) => {
      const query = new URL(endpoint, "https://example.invalid").searchParams
      if (creator) assert.equal(query.get("creator"), creator)
      const size = Number(query.get("per_page") ?? 30)
      const start = (Number(query.get("page") ?? 1) - 1) * size
      const items = rows(endpoint.split("?")[0]!)
      const headers = new Map([["date", date()]])
      if (items.length > start + size) headers.set("link", '<https://example.invalid/?page=2>; rel="next"')
      return { status: 200, headers, body: JSON.stringify(items.slice(start, start + size)) }
    },
  }
  return {
    githubTransport: () => transport,
    forge: {
      openRepository: async () => ({
        status: "ok", transport,
        repository: { ...source, path: source.repository, webUrl: "https://github.com/org/repo", access: "cli" },
      }),
    },
  }
}

async function observe(condition: MissionEventConditionV3, first: unknown[], second: unknown[], creator?: string) {
  let date = before
  const deps = fakeForge(() => date === before ? first : second, () => date, creator)
  const baseline = await evaluateConditions([condition], "/repo", [], deps)
  assert.equal(baseline.status, "unchanged", baseline.error)
  date = after
  return (await evaluateConditions([condition], "/repo", baseline.checkpoints, deps)).status
}

describe("forge checkpoint upgrade", () => {
  const second = "2026-01-01T10:30:00Z"
  async function upgrade(condition: MissionEventConditionV3, tokens: string[], rows: (path: string) => unknown[]) {
    const deps = fakeForge(rows, () => after)
    const previous = {
      kind: condition.kind, key: conditionKey(condition), updatedAt: Date.parse(second) + 100,
      fingerprint: createHash("sha256").update(JSON.stringify(tokens)).digest("hex"),
    }
    const first = await evaluateConditions([condition], "/repo", [previous], deps)
    const replay = await evaluateConditions([condition], "/repo", first.checkpoints, deps)
    return [first.status, replay.status]
  }

  it("detects a first-page issue arriving within the checkpoint second exactly once", async () => {
    const condition = { kind: "github-issue", repository: source.repository } as const
    const rows = () => [issue(1, "Alice", second)]
    assert.deepEqual(await upgrade(condition, [], rows), ["changed", "unchanged"])
    assert.deepEqual(await upgrade(condition, [`1@${second}`], rows), ["unchanged", "unchanged"])
    assert.deepEqual(await upgrade(condition, [`1@${second}`], () => [issue(2, "Alice", second), ...rows()]), ["changed", "unchanged"])
  })

  for (const existing of [true, false]) {
    it(`compares the mixed GitHub all page with a ${existing ? "known" : "new"} same-second PR`, async () => {
      const condition = { ...source, kind: "repository-activity", activity: "all" } as const
      const ticket = { ...issue(1, "Alice", second), id: 101 }
      const pr = pull(2, "Alice", second)
      const rows = (path: string) => {
        if (path.endsWith("/issues")) return [{ ...pr, id: 102, pull_request: { merged_at: null } }, ticket]
        if (path.endsWith("/pulls")) return [{ ...pr, id: 202 }]
        return []
      }
      // The legacy /issues page uses issue IDs for both kinds, even when /pulls has a different ID.
      const tokens = existing ? [`101@${second}`, `102@${second}`] : [`101@${second}`]
      assert.deepEqual(await upgrade(condition, tokens, rows), [existing ? "unchanged" : "changed", "unchanged"])
      assert.deepEqual(await upgrade({ ...condition, activity: "issues" }, tokens, rows), ["unchanged", "unchanged"])
    })
  }

  it("recognizes the same PR across mixed and dedicated feeds even when the forge clock is ahead", async () => {
    const condition = { ...source, kind: "repository-activity", activity: "all" } as const
    const pr = pull(2, "Alice", after)
    const rows = (path: string) => {
      if (path.endsWith("/issues")) return [{ ...pr, id: 102, pull_request: {} }]
      if (path.endsWith("/pulls")) return [{ ...pr, id: 202 }]
      return []
    }
    assert.deepEqual(await upgrade(condition, [`102@${after}`], rows), ["unchanged", "unchanged"])
    assert.deepEqual(await upgrade(condition, [], rows), ["changed", "unchanged"])
    assert.deepEqual(await upgrade({ ...condition, activity: "issues" }, [], rows), ["unchanged", "unchanged"])
  })

  it("does not replay the same issue when all gains separate feeds", async () => {
    const condition = { ...source, kind: "repository-activity", activity: "all" } as const
    const existing = ["1@2026-01-01"]
    const rows = (path: string) => path.endsWith("/issues") ? [issue(1, "Alice", "2026-01-01")] : []
    assert.deepEqual(await upgrade(condition, existing, rows), ["unchanged", "unchanged"])
    const ahead = (path: string) => path.endsWith("/issues") ? [issue(1, "Alice", after)] : []
    assert.deepEqual(await upgrade(condition, [`1@${after}`], ahead), ["unchanged", "unchanged"])
    assert.deepEqual(await upgrade(condition, existing, ahead), ["changed", "unchanged"])
    for (const date of [before, second, after]) {
      const result = await upgrade(condition, existing, path => path.endsWith("/releases")
        ? [{ tag_name: "v1", created_at: date }] : rows(path))
      assert.deepEqual(result, [date === after ? "changed" : "unchanged", "unchanged"])
    }
  })

  it("only wakes for activity since the checkpoint when a PR first becomes visible on page two", async () => {
    const condition = { kind: "github-pull-request", repository: source.repository, author: "alice" } as const
    const first = Array.from({ length: 25 }, (_, i) => pull(26 - i, "bob", before))
    const historical = pull(1, "alice", before)
    assert.deepEqual(await upgrade(condition, [], () => [...first, historical]), ["unchanged", "unchanged"])
    assert.deepEqual(await upgrade(condition, [], () => [...first, { ...historical, updated_at: after }]), ["changed", "unchanged"])
    const recent = first.map(row => pull(row.number, "bob", after))
    assert.deepEqual(await upgrade(condition, [], () => [...recent, pull(1, "alice", second)]), ["unchanged", "unchanged"])
    assert.deepEqual(await upgrade(condition, [], () => [...recent, pull(1, "alice")]), ["changed", "unchanged"])
    assert.deepEqual(await upgrade(condition, [], () => [pull(27, "alice"), ...first, historical]), ["changed", "unchanged"])
  })
})

describe("forge event criteria entered in the calendar editor", () => {
  for (const author of ["alice", "Alice", "@alice"]) {
    it(`matches ${author} to the same issue author`, async () => {
      const condition = { ...source, kind: "repository-activity", event: "issue-created", author } as const
      assert.equal(await observe(condition, [], [issue(1, "Alice")], "alice"), "changed")
    })
  }

  it("accepts the editor's @ prefix for GitHub pull request authors", async () => {
    const condition = { kind: "github-pull-request", repository: source.repository, author: "@alice" } as const
    assert.equal(await observe(condition, [], [pull(1, "alice")]), "changed")
  })

  it("keeps the bot suffix in both the creator query and the local ticket filter", async () => {
    const condition = { kind: "github-issue", repository: source.repository, author: " @Dependabot[bot] " } as const
    assert.equal(await observe(condition, [], [issue(1, "dependabot")], "dependabot[bot]"), "unchanged")
    assert.equal(await observe(condition, [], [issue(2, "Dependabot[bot]")], "dependabot[bot]"), "changed")
  })

  it("does not mistake another author's PR pushing an old match off page one for activity by Alice", async () => {
    const condition = { kind: "github-pull-request", repository: source.repository, author: "alice" } as const
    const first = Array.from({ length: 25 }, (_, i) => pull(25 - i, i === 24 ? "alice" : "bob", before))
    assert.equal(await observe(condition, first, [pull(26, "bob"), ...first]), "unchanged")
    first[23] = pull(2, "alice", before)
    assert.equal(await observe(condition, first, [pull(26, "bob"), ...first]), "unchanged")
    assert.equal(await observe(condition, first, [pull(26, "alice"), ...first]), "changed")
  })

  it("detects Alice's next PR exactly once after Bob pushes the checkpoint beyond four pages", async () => {
    const rules = [{ kind: "github-pull-request", repository: source.repository, author: "alice" }] as const
    const rows = [pull(1, "bob", before)]
    async function read(previous: MissionEventCheckpointV3[], failAt?: number) {
      let requests = 0
      const deps = fakeForge(() => {
        if (++requests === failAt) throw new Error("Page unavailable")
        return rows
      }, () => after)
      const result = await evaluateConditions(rules, "/repo", previous, deps)
      assert.ok(requests <= 4)
      return result
    }
    const baseline = await read([])
    assert.equal(baseline.status, "unchanged")

    rows.unshift(...Array.from({ length: 100 }, (_, i) => pull(101 - i, "bob")))
    const overflow = await read(baseline.checkpoints)
    assert.equal(overflow.status, "unread")
    assert.deepEqual(overflow.checkpoints, baseline.checkpoints)

    rows.unshift(pull(102, "alice"))
    const failed = await read(overflow.checkpoints, 4)
    assert.equal(failed.status, "unread")
    assert.equal(failed.error, "Page unavailable")
    assert.deepEqual(failed.checkpoints, overflow.checkpoints)
    const found = await read(failed.checkpoints)
    assert.equal(found.status, "changed", found.error)
    const replay = await read(found.checkpoints)
    assert.equal(replay.status, "unchanged", replay.error)
  })

  it("does not count GitHub PRs in a repository issues-only rule", async () => {
    const condition = { ...source, kind: "repository-activity", activity: "issues" } as const
    const row = { ...pull(1, "alice"), pull_request: { merged_at: null } }
    assert.equal(await observe(condition, [], [row]), "unchanged")
    assert.equal(await observe(condition, [], [row, issue(2, "alice")]), "changed")
    assert.equal(await observe({ ...condition, activity: "all" }, [], [row]), "changed")
  })
})
