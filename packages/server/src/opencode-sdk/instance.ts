/**
 * Per-instance OpenCode client.
 *
 * Every request CodeNomad makes to an OpenCode instance MUST carry ONLY that
 * instance's auth header — never a global default and never another instance's
 * header. This module is the single source of truth for that guarantee:
 *
 *  - `getServerAuthHeaders(instance, manager)` resolves an instance's own
 *    `Authorization` header from the workspace manager. It NEVER consults
 *    `process.env`, `OPENCODE_SERVER_*`, or any other global source, so there is
 *    no "global default" that an unconfigured instance could fall back to and
 *    thereby authenticate to the wrong (or any) instance.
 *  - `createOpenCodeClient(instance, { authorization, fetch })` bakes that
 *    per-instance header into every request the client makes, so a client for
 *    instance A can never send instance B's credentials.
 *
 * The per-instance header itself is produced by `WorkspaceManager`
 * (`buildOpencodeBasicAuthHeader` from `resolveOpencodeServerAuth`) and read
 * back through `getInstanceAuthorizationHeader(id)`. This module only scopes and
 * forwards it; it does not generate it.
 */

/** The minimum a client needs to know about an instance to reach it over HTTP.
 * The full `WorkspaceDescriptor` satisfies this, so callers can pass a resolved
 * workspace directly. */
export interface OpenCodeInstance {
  id: string
  port?: number
}

/** The minimal request/response surface the client and its tests depend on. */
export interface OpenCodeResponse {
  ok: boolean
  status: number
  json: () => Promise<unknown>
}

/** A manager that can hand back an instance's own auth header, by instance id. */
export interface AuthHeaderResolver {
  getInstanceAuthorizationHeader: (id: string) => string | undefined
}

/**
 * Resolve per-instance auth headers for `instance` only.
 *
 * Returns the instance's own `Authorization` header when the resolver has one for
 * it, and `{}` otherwise. The empty result is deliberate: an instance with no
 * per-instance header gets no header, rather than inheriting a process-wide or
 * shared default. This is what prevents cross-instance credential leakage — the
 * resolver is keyed by instance id, so the result is always scoped to this one
 * instance and never another's.
 */
export function getServerAuthHeaders(
  instance: OpenCodeInstance,
  resolver: AuthHeaderResolver,
): Record<string, string> {
  const authorization = resolver.getInstanceAuthorizationHeader(instance.id)
  return authorization ? { authorization } : {}
}

/** Options for {@link createOpenCodeClient}. */
export interface OpenCodeClientOptions {
  /**
   * The instance's own auth header. When omitted the client sends no auth, so
   * `createOpenCodeClient(instance, { fetch })` alone is safe: it can never
   * invent a global header. Pass `getServerAuthHeaders(instance, manager)` to
   * attach per-instance auth.
   */
  authorization?: string
  /** Injectable transport; defaults to the global `fetch`. */
  fetch?: typeof fetch
}

/** The minimal OpenCode request surface scoped to a single instance. */
export interface OpenCodeClient {
  readonly instanceId: string
  readonly url: string
  /** GET a route and parse the JSON response. Throws on a non-OK response. */
  getJson(route: string): Promise<unknown>
  /** POST a JSON body to a route and return the raw response for the caller to inspect. */
  postJson(route: string, body?: unknown): Promise<OpenCodeResponse>
}

/**
 * Create an OpenCode client bound to a single instance.
 *
 * The client captures the instance id, its loopback base URL, and the
 * per-instance `authorization` header exactly once. Every request it makes
 * merges that header with `content-type: application/json`, so a client for one
 * instance can never carry a different instance's credentials, and an instance
 * with no per-instance header simply sends no auth (no global fallback).
 */
export function createOpenCodeClient(
  instance: OpenCodeInstance,
  options: OpenCodeClientOptions = {},
): OpenCodeClient {
  const fetchImpl = options.fetch ?? fetch
  const port = instance.port
  if (port === undefined) {
    throw new Error(`OpenCode client for instance ${instance.id} has no port`)
  }
  const url = `http://127.0.0.1:${port}`
  // The per-instance auth is the ONLY auth source. No process env, no global
  // default: an instance without its own header sends none at all.
  const perInstanceHeaders: Record<string, string> =
    options.authorization ? { authorization: options.authorization } : {}

  /** Per-request headers: content-type plus the per-instance auth, when present. */
  const headersFor = (): Record<string, string> => ({
    "content-type": "application/json",
    ...perInstanceHeaders,
  })

  const getJson = async (route: string): Promise<unknown> => {
    const response = await fetchImpl(`${url}${route}`, { headers: headersFor() })
    if (!response.ok) throw new Error(`OpenCode ${route.split("/").pop()} failed (${response.status})`)
    return response.json()
  }

  const postJson = async (route: string, payload?: unknown): Promise<OpenCodeResponse> => {
    const response = await fetchImpl(
      `${url}${route}`,
      {
        method: "POST",
        headers: headersFor(),
        body: payload === undefined ? undefined : JSON.stringify(payload),
      },
    )
    return response as OpenCodeResponse
  }

  return {
    instanceId: instance.id,
    url,
    getJson,
    postJson,
  }
}
