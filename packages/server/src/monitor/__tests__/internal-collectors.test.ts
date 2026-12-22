import { describe, expect, it } from "bun:test"
import type { WorkspaceDescriptor } from "../../api-types.js"
import type { HistoryMessage, LocalSession } from "../../local-engine/store.js"
import type { TaskStatus } from "../../server/routes/nomadworks-bridge-model.js"
import {
  collectCodeNomadMonitor,
  fetchCodeNomadThread,
  lastMessagePreview,
} from "../collectors/codenomad.js"
import { normalizeNomadWorksTasks, summarizeNomadWorks } from "../collectors/nomadworks.js"
import {
  collectOpenCodeMonitor,
  fetchOpenCodeThread,
  normalizeOpenCodeSessions,
  summarizeOpenCode,
} from "../collectors/opencode.js"
import { normalizeWaChannels, tunnelChannelRow } from "../collectors/wa.js"

const workspace = (over: Partial<WorkspaceDescriptor> = {}): WorkspaceDescriptor => ({
  id: "ws1",
  path: "/tmp/app",
  name: "app",
  status: "ready",
  port: 4101,
  proxyPath: "/workspaces/ws1/instance",
  binaryId: "opencode",
  binaryLabel: "OpenCode",
  createdAt: "2026-01-01T00:00:00Z",
  updatedAt: "2026-01-01T00:00:00Z",
  ...over,
})

describe("codenomad collector", () => {
  const session = (id: string, over: Partial<LocalSession> = {}): LocalSession => ({
    id,
    folder: "/tmp/app",
    title: `Session ${id}`,
    agent: "build",
    createdAt: 1_700_000_000_000,
    updatedAt: 1_700_000_100_000,
    ...over,
  })
  const history: HistoryMessage[] = [
    { id: "m1", role: "user", text: "hello", createdAt: 1 },
    { id: "m2", role: "assistant", text: "  done\n\nthanks ", createdAt: 2 },
  ]

  it("reports running sessions and previews the last message", () => {
    const result = collectCodeNomadMonitor({
      store: { listSessions: () => [session("a"), session("b")], readHistory: () => history },
      isRunning: (id) => id === "b",
    })
    expect(result.channels[0]?.health).toBe("up")
    expect(result.channels[0]?.detail).toContain("2 sessions, 1 running")
    const running = result.conversations.find((row) => row.peerId === "b")
    expect(running?.status).toBe("running")
    expect(running?.preview).toBe("done thanks")
    expect(running?.id).toBe("codenomad:b")
  })

  it("degrades (and alerts) when the store cannot be read", () => {
    const result = collectCodeNomadMonitor({
      store: {
        listSessions: () => {
          throw new Error("disk gone")
        },
        readHistory: () => [],
      },
      isRunning: () => false,
    })
    expect(result.channels[0]?.health).toBe("degraded")
    expect(result.alerts[0]?.code).toBe("CHANNEL_CODENOMAD_STORE")
  })

  it("maps history into a transcript", () => {
    const thread = fetchCodeNomadThread({ readHistory: () => history }, "a")
    expect(thread.map((m) => m.role)).toEqual(["user", "assistant"])
    expect(lastMessagePreview([])).toBeNull()
  })
})

describe("nomadworks collector", () => {
  const task = (taskId: string, status: TaskStatus["status"], over: Partial<TaskStatus> = {}): TaskStatus => ({
    taskId,
    status,
    updatedAt: "2026-12-01T00:00:00Z",
    ...over,
  })

  it("lists active work before finished work", () => {
    const rows = normalizeNomadWorksTasks([
      task("done-1", "completed", { updatedAt: "2026-12-20T00:00:00Z" }),
      task("live-1", "in_progress", { progressPct: 40, progressMessage: "writing tests" }),
    ])
    expect(rows[0]?.peerId).toBe("live-1")
    expect(rows[0]?.status).toBe("in_progress 40%")
    expect(rows[0]?.preview).toBe("writing tests")
  })

  it("degrades with an alert when tasks are blocked", () => {
    const { channel, alerts } = summarizeNomadWorks([task("a", "blocked"), task("b", "in_progress")])
    expect(channel.health).toBe("degraded")
    expect(alerts[0]?.code).toBe("CHANNEL_NOMADWORKS_BLOCKED")
  })

  it("is unknown with no tasks and up when healthy", () => {
    expect(summarizeNomadWorks([]).channel.health).toBe("unknown")
    expect(summarizeNomadWorks([task("a", "in_progress")]).channel.health).toBe("up")
  })
})

describe("opencode collector", () => {
  it("summarizes instance health", () => {
    expect(summarizeOpenCode([]).channel.health).toBe("unknown")
    expect(summarizeOpenCode([workspace()]).channel.health).toBe("up")
    const mixed = summarizeOpenCode([workspace(), workspace({ id: "ws2", status: "error", error: "boom" })])
    expect(mixed.channel.health).toBe("degraded")
    expect(mixed.alerts[0]?.message).toContain("boom")
    expect(summarizeOpenCode([workspace({ status: "error", error: "x" })]).channel.health).toBe("down")
  })

  it("skips subagent sessions and orders by recency", () => {
    const rows = normalizeOpenCodeSessions(workspace(), [
      { id: "old", title: "Old", time: { updated: 10 } },
      { id: "child", title: "Child", parentID: "old", time: { updated: 99 } },
      { id: "new", title: "New", time: { updated: 50 } },
    ])
    expect(rows.map((r) => r.peerId)).toEqual(["new", "old"])
    expect(rows[0]?.id).toBe("opencode:ws1:new")
    expect(rows[0]?.channel).toBe("ws1")
  })

  it("fetches sessions and threads from the instance with its auth header", async () => {
    const calls: Array<{ url: string; auth?: string }> = []
    const fetchImpl = (async (url: string, init?: RequestInit) => {
      calls.push({ url, auth: (init?.headers as Record<string, string>)?.authorization })
      if (url.endsWith("/session")) {
        return new Response(JSON.stringify([{ id: "s1", title: "Fix bug", time: { updated: 5 } }]))
      }
      return new Response(
        JSON.stringify([
          { info: { id: "m1", role: "user" }, parts: [{ type: "text", text: "hi" }] },
          { info: { id: "m2", role: "assistant" }, parts: [{ type: "tool" }, { type: "text", text: "yo" }] },
        ]),
      )
    }) as unknown as typeof fetch
    const deps = {
      listWorkspaces: () => [workspace()],
      getPort: () => 4101,
      getAuthorization: () => "Basic abc",
      fetchImpl,
    }

    const result = await collectOpenCodeMonitor(deps)
    expect(result.conversations[0]?.title).toBe("Fix bug")
    expect(calls[0]).toEqual({ url: "http://127.0.0.1:4101/session", auth: "Basic abc" })

    const thread = await fetchOpenCodeThread(deps, "ws1", "s1")
    expect(thread.map((m) => m.content)).toEqual(["hi", "yo"])
  })

  it("tolerates an unreachable instance", async () => {
    const result = await collectOpenCodeMonitor({
      listWorkspaces: () => [workspace()],
      getPort: () => 4101,
      getAuthorization: () => undefined,
      fetchImpl: (async () => {
        throw new Error("ECONNREFUSED")
      }) as unknown as typeof fetch,
    })
    expect(result.conversations).toEqual([])
    expect(result.channels[0]?.health).toBe("up")
  })
})

describe("wa channel health", () => {
  it("reports a disconnected WhatsApp session as down, not unknown", () => {
    const rows = normalizeWaChannels(
      { engine: { live: false, session: { name: "iliabro", status: "disconnected" } } },
      true,
    )
    expect(rows[0]?.health).toBe("down")
    expect(rows[0]?.detail).toContain("iliabro")
    expect(rows[0]?.detail).toContain("disconnected")
  })

  it("explains a 401 instead of showing unknown", () => {
    const rows = normalizeWaChannels(null, true, { authRequired: true })
    expect(rows[0]?.health).toBe("degraded")
    expect(rows[0]?.detail).toContain("WA_MONITOR_TOKEN")
  })

  it("flags a broken tunnel when the service is fine locally", () => {
    const row = tunnelChannelRow({
      id: "wa:engine",
      label: "OpenWA engine",
      localOk: true,
      publicOk: false,
      publicHost: "whatsapp.tokenizin.com",
    })
    expect(row.health).toBe("degraded")
    expect(row.detail).toContain("whatsapp.tokenizin.com")
    expect(tunnelChannelRow({ id: "x", label: "x", localOk: false, publicOk: true, publicHost: "h" }).health).toBe("down")
  })
})
