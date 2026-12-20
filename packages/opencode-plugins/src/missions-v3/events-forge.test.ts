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

function alert(number: number, updated_at = before, state = "open") {
  return {
    number,
    state,
    html_url: `https://github.com/org/repo/security/dependabot/${number}`,
    created_at: before,
    updated_at,
  }
}

describe("github-security-alert Dependabot cursor pagination", () => {
  const alertCondition = { kind: "github-security-alert", repository: source.repository } as const

  it("queries Dependabot alerts without page= and stops after one full page despite Link rel=next", async () => {
    const requests: string[] = []
    let alerts = Array.from({ length: 25 }, (_, i) => alert(30 - i, before))
    const deps: EventEvaluatorDeps = {
      githubTransport: () => ({
        access: "cli",
        request: async endpoint => {
          requests.push(endpoint)
          const parsed = new URL(endpoint, "https://api.github.com")
          if (parsed.searchParams.has("page")) {
            return {
              status: 400,
              headers: new Map(),
              body: JSON.stringify({ message: "Pagination using the page parameter is not supported." }),
            }
          }
          return {
            status: 200,
            headers: new Map([
              ["link", '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=Y3Vyc29yLTE%3D>; rel="next"'],
            ]),
            body: JSON.stringify(alerts),
          }
        },
      }),
    }

    const baseline = await evaluateConditions([alertCondition], "/repo", [], deps)
    assert.equal(baseline.status, "unchanged", baseline.error)
    assert.deepEqual(requests, ["repos/org/repo/dependabot/alerts?per_page=25"])

    const steady = await evaluateConditions([alertCondition], "/repo", baseline.checkpoints, deps)
    assert.equal(steady.status, "unchanged", steady.error)
    assert.equal(requests.length, 2)

    alerts = [alert(31, after), ...alerts.slice(0, 24)]
    const created = await evaluateConditions([alertCondition], "/repo", steady.checkpoints, deps)
    assert.equal(created.status, "changed", created.error)
    assert.equal(requests.length, 3)

    const replay = await evaluateConditions([alertCondition], "/repo", created.checkpoints, deps)
    assert.equal(replay.status, "unchanged", replay.error)

    alerts = [{ ...alerts[0]!, state: "dismissed", updated_at: "2026-01-01T12:00:00Z" }, ...alerts.slice(1)]
    const updated = await evaluateConditions([alertCondition], "/repo", replay.checkpoints, deps)
    assert.equal(updated.status, "changed", updated.error)
  })

  it("advances sparse Dependabot windows using only the after cursor and caps pagination at four pages", async () => {
    const requests: string[] = []
    let pages: Array<{ rows: ReturnType<typeof alert>[]; link?: string }> = [
      {
        rows: [alert(10, before)],
        link: '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=cur%2B1%3D>; rel="next"',
      },
      {
        rows: [alert(9, before)],
        link: '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&before=prev1>; rel="prev", <https://api.github.com/repos/org/repo/dependabot/alerts?per_page=25&after=cur2>; rel="next"',
      },
      {
        rows: [alert(8, before)],
        link: '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&before=prev2>; rel="prev"',
      },
    ]
    const deps: EventEvaluatorDeps = {
      githubTransport: () => ({
        access: "cli",
        request: async endpoint => {
          requests.push(endpoint)
          assert.ok(endpoint.startsWith("repos/org/repo/dependabot/alerts?per_page=25"), endpoint)
          const parsed = new URL(endpoint, "https://api.github.com")
          assert.equal(parsed.searchParams.has("page"), false)
          const cursor = parsed.searchParams.get("after")
          const idx = cursor === null ? 0 : cursor === "cur+1=" ? 1 : cursor === "cur2" ? 2 : cursor === "cur3" ? 3 : 4
          const page = pages[idx]!
          const headers = new Map<string, string>()
          if (page.link) headers.set("link", page.link)
          return { status: 200, headers, body: JSON.stringify(page.rows) }
        },
      }),
    }

    const baseline = await evaluateConditions([alertCondition], "/repo", [], deps)
    assert.equal(baseline.status, "unchanged", baseline.error)
    assert.deepEqual(requests, [
      "repos/org/repo/dependabot/alerts?per_page=25",
      "repos/org/repo/dependabot/alerts?per_page=25&after=cur%2B1%3D",
      "repos/org/repo/dependabot/alerts?per_page=25&after=cur2",
    ])

    pages[2] = { ...pages[2]!, rows: [alert(8, after)] }
    const changed = await evaluateConditions([alertCondition], "/repo", baseline.checkpoints, deps)
    assert.equal(changed.status, "changed", changed.error)

    requests.length = 0
    pages = [
      { rows: [alert(10)], link: '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=cur%2B1%3D>; rel="next"' },
      { rows: [alert(9)], link: '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=cur2>; rel="next"' },
      { rows: [alert(8)], link: '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=cur3>; rel="next"' },
      { rows: [alert(7)], link: '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=cur4>; rel="next"' },
    ]
    const capped = await evaluateConditions([alertCondition], "/repo", changed.checkpoints, deps)
    assert.equal(capped.status, "changed", capped.error)
    assert.equal(requests.length, 4)

    const validHeaderVariants = [
      '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=cur2>; rel=next',
      '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=cur2>; REL="NEXT"',
      '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=cur2>; title="a, \\"b\\"; c"; rel="prev next"',
    ]
    for (const link of validHeaderVariants) {
      requests.length = 0
      pages = [
        { rows: [alert(10)], link },
        { rows: [alert(9)] },
        { rows: [alert(8)] },
      ]
      const res = await evaluateConditions([alertCondition], "/repo", [], deps)
      assert.equal(res.status, "unchanged", `${link}: ${res.error}`)
      assert.deepEqual(requests, [
        "repos/org/repo/dependabot/alerts?per_page=25",
        "repos/org/repo/dependabot/alerts?per_page=25&after=cur2",
      ])
    }
  })

  it("refuses unsafe or broken Link cursors and preserves all checkpoints in multi-condition rules", async () => {
    const conditions: MissionEventConditionV3[] = [
      { kind: "github-issue", repository: source.repository },
      { kind: "github-pull-request", repository: source.repository },
      alertCondition,
    ]
    const requests: string[] = []
    let badLink: string | undefined
    let emptyAlertPage = false
    let alertStatus = 200
    let repeatLoop = false
    const deps: EventEvaluatorDeps = {
      githubTransport: () => ({
        access: "cli",
        request: async endpoint => {
          requests.push(endpoint)
          assert.ok(!/^https?:\/\//i.test(endpoint), `must not follow external URL: ${endpoint}`)
          if (endpoint.startsWith("repos/org/repo/dependabot/alerts")) {
            if (alertStatus !== 200) return { status: alertStatus, headers: new Map(), body: "{}" }
            const headers = new Map<string, string>()
            if (repeatLoop) {
              headers.set("link", '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=same>; rel="next"')
            } else if (badLink !== undefined) {
              headers.set("link", badLink)
            }
            return { status: 200, headers, body: JSON.stringify(emptyAlertPage ? [] : [alert(1, before)]) }
          }
          if (endpoint.startsWith("repos/org/repo/issues?")) {
            return { status: 200, headers: new Map(), body: JSON.stringify([issue(1, "alice", before)]) }
          }
          if (endpoint.startsWith("repos/org/repo/pulls?")) {
            return { status: 200, headers: new Map(), body: JSON.stringify([pull(2, "alice", before)]) }
          }
          throw new Error(`Unexpected endpoint: ${endpoint}`)
        },
      }),
    }

    const baseline = await evaluateConditions(conditions, "/repo", [], deps)
    assert.equal(baseline.status, "unchanged", baseline.error)
    assert.equal(baseline.checkpoints.length, 3)
    assert.ok(requests.some(r => r.startsWith("repos/org/repo/issues?") && r.includes("&page=1")))
    assert.ok(requests.some(r => r.startsWith("repos/org/repo/pulls?") && r.includes("&page=1")))
    assert.ok(requests.includes("repos/org/repo/dependabot/alerts?per_page=25"))

    const hostileLinks = [
      '<https://evil.example/repositories/424242/dependabot/alerts?per_page=25&after=steal>; rel="next"',
      '<http://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=downgrade>; rel="next"',
      '<https://user:pass@api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=creds>; rel="next"',
      '<https://api.github.com/repos/other/repo/dependabot/alerts?per_page=25&after=foreign>; rel="next"',
      '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25>; rel="next"',
      '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=a&after=b>; rel="next"',
      `<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=${"a".repeat(513)}>; rel="next"`,
      '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=cur\t1>; rel="next"',
      '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=cur%0a1>; rel="next"',
      '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=cur1>; rel="next" junk',
      '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=cur1>; rel=next junk',
      '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=cur1>; rel=prev next',
      '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=cur1>; rel="next"; bad param',
      '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=a>; rel="next", <https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=b>; rel="next"',
      'not-a-valid-link-header',
    ]
    for (const link of hostileLinks) {
      requests.length = 0
      badLink = link
      const res = await evaluateConditions(conditions, "/repo", baseline.checkpoints, deps)
      assert.equal(res.status, "unread", link)
      assert.deepEqual(res.checkpoints, baseline.checkpoints)
      assert.equal(requests.filter(r => r.startsWith("repos/org/repo/dependabot/alerts")).length, 1)
    }

    // Per RFC 8288 §3.3, only the first rel parameter on a link-value counts (prev ignores later rel="next").
    requests.length = 0
    badLink = '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=ignored>; rel="prev"; rel="next"'
    const ignoredSecondRel = await evaluateConditions(conditions, "/repo", baseline.checkpoints, deps)
    assert.equal(ignoredSecondRel.status, "unchanged", ignoredSecondRel.error)
    assert.equal(requests.filter(r => r.startsWith("repos/org/repo/dependabot/alerts")).length, 1)

    badLink = undefined
    repeatLoop = true
    requests.length = 0
    const repeated = await evaluateConditions(conditions, "/repo", baseline.checkpoints, deps)
    assert.equal(repeated.status, "unread")
    assert.deepEqual(repeated.checkpoints, baseline.checkpoints)
    assert.equal(requests.filter(r => r.startsWith("repos/org/repo/dependabot/alerts")).length, 2)

    repeatLoop = false
    emptyAlertPage = true
    badLink = '<https://api.github.com/repositories/424242/dependabot/alerts?per_page=25&after=cur1>; rel="next"'
    const empty = await evaluateConditions(conditions, "/repo", baseline.checkpoints, deps)
    assert.equal(empty.status, "unread")
    assert.deepEqual(empty.checkpoints, baseline.checkpoints)

    emptyAlertPage = false
    badLink = undefined
    alertStatus = 400
    const failed = await evaluateConditions(conditions, "/repo", baseline.checkpoints, deps)
    assert.equal(failed.status, "unread")
    assert.deepEqual(failed.checkpoints, baseline.checkpoints)
  })
})
