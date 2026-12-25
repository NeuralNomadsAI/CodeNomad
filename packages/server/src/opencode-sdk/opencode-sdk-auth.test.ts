import assert from "node:assert/strict"
import { describe, it } from "node:test"

import {
  createOpenCodeClient,
  getServerAuthHeaders,
  type AuthHeaderResolver,
} from "./instance.js"

/** A fake fetch that records every request's headers for inspection. */
function recordingFetch() {
  const calls: Array<{ url: string; method?: string; headers: Record<string, string> }> = []
  const fetchImpl = (async (
    input: string,
    init?: RequestInit,
  ): Promise<Response> => {
    const headers = ((init?.headers as Record<string, string> | undefined) ?? {}) as Record<string, string>
    calls.push({ url: String(input), method: init?.method, headers })
    return new Response(JSON.stringify({ ok: true }), {
      status: 200,
      headers: { "content-type": "application/json" },
    })
  }) as unknown as typeof fetch
  return { fetch: fetchImpl, calls }
}

/** A resolver whose per-instance header table is keyed strictly by instance id. */
function resolverFor(table: Record<string, string | undefined>): AuthHeaderResolver {
  return {
    getInstanceAuthorizationHeader: (id) => table[id],
  }
}

/** Run a block with a global OPENCODE_SERVER_* credential set, then restore it. */
function withGlobalCredential(block: () => void): void {
  const savedUsername = process.env.OPENCODE_SERVER_USERNAME
  const savedPassword = process.env.OPENCODE_SERVER_PASSWORD
  try {
    process.env.OPENCODE_SERVER_USERNAME = "global-username"
    process.env.OPENCODE_SERVER_PASSWORD = "global-secret"
    block()
  } finally {
    if (savedUsername === undefined) delete process.env.OPENCODE_SERVER_USERNAME
    else process.env.OPENCODE_SERVER_USERNAME = savedUsername
    if (savedPassword === undefined) delete process.env.OPENCODE_SERVER_PASSWORD
    else process.env.OPENCODE_SERVER_PASSWORD = savedPassword
  }
}

/** Async variant of {@link withGlobalCredential} for awaiting requests inside the window. */
async function withGlobalCredentialAsync(block: () => Promise<void>): Promise<void> {
  const savedUsername = process.env.OPENCODE_SERVER_USERNAME
  const savedPassword = process.env.OPENCODE_SERVER_PASSWORD
  try {
    process.env.OPENCODE_SERVER_USERNAME = "global-username"
    process.env.OPENCODE_SERVER_PASSWORD = "global-secret"
    await block()
  } finally {
    if (savedUsername === undefined) delete process.env.OPENCODE_SERVER_USERNAME
    else process.env.OPENCODE_SERVER_USERNAME = savedUsername
    if (savedPassword === undefined) delete process.env.OPENCODE_SERVER_PASSWORD
    else process.env.OPENCODE_SERVER_PASSWORD = savedPassword
  }
}

describe("opencode-sdk getServerAuthHeaders", () => {
  it("AC-1: carries the instance's own Authorization header", () => {
    const resolver = resolverFor({ w1: "Basic alice-secret" })
    assert.deepEqual(getServerAuthHeaders({ id: "w1", port: 8101 }, resolver), {
      authorization: "Basic alice-secret",
    })
  })

  it("AC-2: returns no auth for an instance without a per-instance header (no global default)", () => {
    // Even with a process-wide credential present, an instance with no entry in
    // the per-instance table must not fall back to it. getServerAuthHeaders never
    // reads process.env, so the global default is structurally impossible.
    withGlobalCredential(() => {
      assert.deepEqual(getServerAuthHeaders({ id: "lonely", port: 8202 }, resolverFor({})), {})
    })
  })

  it("AC-3: is keyed by instance id and never leaks another instance's header", () => {
    const resolver = resolverFor({ a: "Basic alice", b: "Basic bob" })
    assert.deepEqual(getServerAuthHeaders({ id: "a", port: 1 }, resolver), { authorization: "Basic alice" })
    assert.deepEqual(getServerAuthHeaders({ id: "b", port: 2 }, resolver), { authorization: "Basic bob" })
    // A header registered for "a" must never surface when resolving "b".
    assert.equal(getServerAuthHeaders({ id: "b", port: 2 }, resolver).authorization, "Basic bob")
    assert.notEqual(getServerAuthHeaders({ id: "b", port: 2 }, resolver).authorization, "Basic alice")
  })
})

describe("opencode-sdk createOpenCodeClient", () => {
  it("AC-1: every request carries the per-instance Authorization header", async () => {
    const resolver = resolverFor({ w1: "Basic alice-secret" })
    const { fetch, calls } = recordingFetch()
    const client = createOpenCodeClient({ id: "w1", port: 8101 }, {
      authorization: getServerAuthHeaders({ id: "w1", port: 8101 }, resolver).authorization,
      fetch,
    })

    await client.getJson("/session/oc-1/message")
    await client.postJson("/session/oc-1/prompt_async", { parts: [] })

    assert.equal(calls.length, 2)
    assert.equal(calls[0].url, "http://127.0.0.1:8101/session/oc-1/message")
    assert.equal(calls[1].url, "http://127.0.0.1:8101/session/oc-1/prompt_async")
    for (const call of calls) {
      assert.equal(call.headers.authorization, "Basic alice-secret", "per-instance header on every call")
      assert.equal(call.headers["content-type"], "application/json")
    }
  })

  it("AC-2: a client built without auth sends no Authorization header (no global fallback)", async () => {
    // Prove the client does not invent a header from a process-wide credential.
    // Build the client, then send a request, entirely inside the global window.
    const { fetch, calls } = recordingFetch()
    await withGlobalCredentialAsync(async () => {
      const client = createOpenCodeClient({ id: "lonely", port: 8202 }, { fetch })
      await client.getJson("/session/oc-1/message")
    })

    assert.equal(calls.length, 1)
    assert.equal(calls[0].headers.authorization, undefined, "no Authorization header when the instance has none")
    assert.equal(calls[0].headers["content-type"], "application/json")
  })

  it("AC-3: two instances each send only their own header, never the other's", async () => {
    const resolver = resolverFor({ a: "Basic alice", b: "Basic bob" })
    const instanceA = { id: "a", port: 9001 }
    const instanceB = { id: "b", port: 9002 }

    // Each instance gets its own capturing fetch, so we can compare what each
    // client actually put on the wire.
    const a = recordingFetch()
    const b = recordingFetch()
    const clientA = createOpenCodeClient(instanceA, {
      authorization: getServerAuthHeaders(instanceA, resolver).authorization,
      fetch: a.fetch,
    })
    const clientB = createOpenCodeClient(instanceB, {
      authorization: getServerAuthHeaders(instanceB, resolver).authorization,
      fetch: b.fetch,
    })

    await clientA.getJson("/session/x/message")
    await clientB.getJson("/session/y/message")

    assert.equal(a.calls[0]?.headers.authorization, "Basic alice", "A's request carries only A's header")
    assert.equal(b.calls[0]?.headers.authorization, "Basic bob", "B's request carries only B's header")
    // The cross-instance leak guard: neither request may carry the other's key.
    assert.notEqual(a.calls[0]?.headers.authorization, "Basic bob")
    assert.notEqual(b.calls[0]?.headers.authorization, "Basic alice")
  })

  it("throws when an instance has no port so it cannot reach an ambiguous target", () => {
    assert.throws(() => createOpenCodeClient({ id: "nolink" }), /has no port/)
  })
})
