import type { FastifyInstance, FastifyReply } from "fastify"
import { isSessionNotFoundError } from "@opencode/client"
import { Service } from "@opencode/client/service"
import { z } from "zod"
import type { WorkspaceManager } from "../../workspaces/manager"
import type { ServiceConnection } from "../../workspaces/opencode-service"
import { readLocationRef, sameLocation } from "../../opencode/compatibility/location"
import { runtimeIdentity } from "../../opencode/compatibility/runtime"
import { assertOrdinaryMissionScheduleSession, MissionScheduleInputError } from "../mission-schedule-input-guard"
import {
  automationIdSchema,
  projectSessionAutomation,
  type SessionAutomation,
  type SessionAutomationAction,
  type SessionAutomationMutationResponse,
  type SessionAutomationsResponse,
} from "../../opencode/automation-contract"

export interface SessionAutomationsRouteDeps {
  workspaceManager: Pick<WorkspaceManager, "getSharedServiceConnection" | "ownsLocation" | "get" | "getServiceLocation">
}

const sessionIdSchema = z.string().min(4).max(512).regex(/^ses[A-Za-z0-9_-]*$/)
const READ_TIMEOUT_MS = 8_000
const MUTATION_TIMEOUT_MS = 10_000
const RUN_TIMEOUT_MS = 30_000
const MAX_RESPONSE_BYTES = 4 * 1024 * 1024

async function readBoundedJson(response: Response, connection: ServiceConnection): Promise<unknown> {
  if (!response.body) return undefined
  const reader = response.body.getReader()
  const chunks: Uint8Array[] = []
  let size = 0
  try {
    for (;;) {
      const { done, value } = await reader.read()
      if (done) break
      size += value.byteLength
      if (size > MAX_RESPONSE_BYTES) throw new Error("Automation response exceeds its read budget")
      chunks.push(value)
    }
    connection.assertCurrent()
    const raw = Buffer.concat(chunks).toString("utf8").trim()
    return raw ? JSON.parse(raw) : undefined
  } finally {
    await reader.cancel().catch(() => {})
    reader.releaseLock()
  }
}

function automationHeaders(connection: ServiceConnection, directory: string): Record<string, string> {
  return {
    ...Service.headers(connection.endpoint),
    "x-opencode-directory": encodeURIComponent(directory),
  }
}

function automationUrl(connection: ServiceConnection, pathname: string, directory: string, query?: Record<string, string>): URL {
  const url = new URL(pathname, connection.endpoint.url)
  url.searchParams.set("directory", directory)
  if (query) {
    for (const [key, value] of Object.entries(query)) url.searchParams.set(key, value)
  }
  return url
}

async function readUpstreamErrorMessage(response: Response, connection: ServiceConnection): Promise<string | undefined> {
  try {
    const body = await readBoundedJson(response, connection) as { message?: unknown; error?: unknown } | undefined
    if (typeof body?.message === "string" && body.message.trim()) return body.message.trim()
    if (typeof body?.error === "string" && body.error.trim()) return body.error.trim()
  } catch { /* ignore error body parse failures */ }
  return undefined
}

async function resolveOwnedSession(
  manager: SessionAutomationsRouteDeps["workspaceManager"],
  workspaceId: string,
  sessionID: string,
  signal: AbortSignal,
) {
  const workspace = manager.get(workspaceId)
  const base = manager.getServiceLocation(workspaceId)
  if (!workspace || !base) return { kind: "forbidden" as const }
  const connection = await manager.getSharedServiceConnection(workspaceId)
  if (!connection) return { kind: "unavailable" as const }
  const client = connection.client
  const current = () => {
    signal.throwIfAborted()
    connection.assertCurrent()
    if (manager.get(workspaceId) !== workspace || manager.getServiceLocation(workspaceId) !== base) {
      throw new Error("Automation owner changed")
    }
  }
  current()
  let session: Awaited<ReturnType<typeof client.session.get>>
  try {
    session = await client.session.get({ sessionID }, { signal })
  } catch (error) {
    current()
    if (isSessionNotFoundError(error)) return { kind: "not-found" as const }
    return { kind: "unavailable" as const }
  }
  current()
  const location = readLocationRef(session.location)
  if (!await manager.ownsLocation(workspaceId, location, client, { signal })) return { kind: "forbidden" as const }
  const verifyOrdinary = async (target: typeof session, targetLocation: ReturnType<typeof readLocationRef>) => {
    assertOrdinaryMissionScheduleSession(target)
  }
  try {
    await verifyOrdinary(session, location)
  } catch (error) {
    if (error instanceof MissionScheduleInputError) {
      return error.statusCode === 403
        ? { kind: "forbidden" as const, message: error.message }
        : { kind: "unavailable" as const }
    }
    throw error
  }
  const revalidate = async () => {
    current()
    const latest = await client.session.get({ sessionID }, { signal })
    current()
    const latestLocation = readLocationRef(latest.location)
    if (!sameLocation(location, latestLocation)
      || latest.projectID !== session.projectID
      || !await manager.ownsLocation(workspaceId, latest.location, client, { signal })) {
      throw new Error("Automation session moved")
    }
    await verifyOrdinary(latest, latestLocation)
    current()
  }
  return { kind: "ok" as const, connection, location, projectID: session.projectID, current, revalidate }
}

async function isOwnedAutomation(
  projected: { sessionID?: string; projectID: string; directory: string },
  owned: Extract<Awaited<ReturnType<typeof resolveOwnedSession>>, { kind: "ok" }>,
  sessionID: string,
  workspaceId: string,
  manager: SessionAutomationsRouteDeps["workspaceManager"],
  signal: AbortSignal,
): Promise<boolean> {
  if (projected.sessionID !== sessionID) return false
  if (projected.projectID !== owned.projectID) return false
  return manager.ownsLocation(workspaceId, { directory: projected.directory }, owned.connection.client, { signal })
}

/**
 * Reads and controls a Session's native `/automation` items in the Session's own
 * Location, after verifying that both the Session and the target automation belong
 * to the workspace and Session.
 */
export function registerSessionAutomationsRoutes(app: FastifyInstance, deps: SessionAutomationsRouteDeps): void {
  app.get<{ Params: { id: string; sessionId: string } }>("/api/workspaces/:id/sessions/:sessionId/automations", async (request, reply) => {
    reply.header("cache-control", "no-store")
    const parsedSession = sessionIdSchema.safeParse(request.params.sessionId)
    if (!parsedSession.success) return reply.code(400).send({ error: "Invalid session" })
    const sessionID = parsedSession.data
    const controller = new AbortController()
    const abort = () => { if (!reply.raw.writableEnded) controller.abort() }
    reply.raw.once("close", abort)
    try {
      const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(READ_TIMEOUT_MS)])
      const owned = await resolveOwnedSession(deps.workspaceManager, request.params.id, sessionID, signal)
      if (owned.kind === "forbidden") return reply.code(403).send({ error: owned.message ?? "Session does not belong to workspace" })
      if (owned.kind === "not-found") return reply.code(404).send({ error: "Session not found" })
      if (owned.kind === "unavailable") return { status: "unavailable" } satisfies SessionAutomationsResponse

      // Uses raw connection.fetch to enforce MAX_RESPONSE_BYTES and distinguish 404/405/501 unsupported endpoints.
      const url = automationUrl(owned.connection, "/api/experimental/automation", owned.location.directory, { sessionID })
      const response = await owned.connection.fetch(url, {
        method: "GET",
        headers: automationHeaders(owned.connection, owned.location.directory),
        signal,
        redirect: "error",
      })
      if (response.status === 404 || response.status === 405 || response.status === 501) {
        await response.body?.cancel()
        return { status: "unsupported" } satisfies SessionAutomationsResponse
      }
      if (!response.ok) {
        await response.body?.cancel()
        return { status: "unavailable" } satisfies SessionAutomationsResponse
      }
      const payload = await readBoundedJson(response, owned.connection) as { data?: unknown } | undefined
      if (!payload || !Array.isArray(payload.data)) {
        return { status: "unavailable" } satisfies SessionAutomationsResponse
      }
      const automations: SessionAutomation[] = []
      const ownedDirectories = new Map<string, boolean>()
      for (const raw of payload.data) {
        const projected = projectSessionAutomation(raw)
        // Skip unreadable or future trigger/action rows instead of hiding valid automations.
        if (!projected) continue
        if (projected.sessionID !== sessionID || projected.projectID !== owned.projectID) continue
        let directoryOwned = sameLocation(owned.location, { directory: projected.directory })
          ? true
          : ownedDirectories.get(projected.directory)
        if (directoryOwned === undefined) {
          directoryOwned = await deps.workspaceManager.ownsLocation(
            request.params.id,
            { directory: projected.directory },
            owned.connection.client,
            { signal },
          )
          ownedDirectories.set(projected.directory, directoryOwned)
        }
        if (!directoryOwned) continue
        automations.push(projected.automation)
      }
      await owned.revalidate()
      const canRunNow = Boolean(runtimeIdentity(owned.connection.endpoint)?.contract?.automationRun)
      return { status: "ok", automations, ...(canRunNow ? { canRunNow: true } : {}) } satisfies SessionAutomationsResponse
    } catch (error) {
      if (error instanceof MissionScheduleInputError && error.statusCode === 403) {
        return reply.code(403).send({ error: error.message })
      }
      return { status: "unavailable" } satisfies SessionAutomationsResponse
    } finally {
      reply.raw.removeListener("close", abort)
    }
  })

  const mutate = async (
    workspaceId: string,
    rawSessionId: string,
    rawAutomationId: string,
    action: SessionAutomationAction,
    reply: FastifyReply,
  ) => {
    reply.header("cache-control", "no-store")
    const parsedSession = sessionIdSchema.safeParse(rawSessionId)
    if (!parsedSession.success) return reply.code(400).send({ status: "error", error: "Invalid session" } satisfies SessionAutomationMutationResponse)
    const parsedAutomation = automationIdSchema.safeParse(rawAutomationId)
    if (!parsedAutomation.success) return reply.code(400).send({ status: "error", error: "Invalid automation" } satisfies SessionAutomationMutationResponse)
    const sessionID = parsedSession.data
    const automationID = parsedAutomation.data
    const controller = new AbortController()
    const abort = () => { if (!reply.raw.writableEnded) controller.abort() }
    reply.raw.once("close", abort)
    try {
      const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(action === "run" ? RUN_TIMEOUT_MS : MUTATION_TIMEOUT_MS)])
      const owned = await resolveOwnedSession(deps.workspaceManager, workspaceId, sessionID, signal)
      if (owned.kind === "forbidden") return reply.code(403).send({ status: "error", error: owned.message ?? "Session does not belong to workspace" } satisfies SessionAutomationMutationResponse)
      if (owned.kind === "not-found") return reply.code(404).send({ status: "error", error: "Session not found" } satisfies SessionAutomationMutationResponse)
      if (owned.kind === "unavailable") return reply.code(503).send({ status: "error", error: "OpenCode is unavailable" } satisfies SessionAutomationMutationResponse)

      const headers = automationHeaders(owned.connection, owned.location.directory)
      const encodedId = encodeURIComponent(automationID)
      const inspectResponse = await owned.connection.fetch(
        automationUrl(owned.connection, `/api/experimental/automation/${encodedId}`, owned.location.directory),
        { method: "GET", headers, signal, redirect: "error" },
      )
      if (inspectResponse.status === 404) {
        await inspectResponse.body?.cancel()
        return reply.code(404).send({ status: "error", error: "Automation not found" } satisfies SessionAutomationMutationResponse)
      }
      if (!inspectResponse.ok) {
        const upstream = await readUpstreamErrorMessage(inspectResponse, owned.connection)
        return reply.code(502).send({
          status: "error",
          error: upstream ?? "Could not inspect the automation",
          ...(upstream ? { upstream: true as const } : {}),
        } satisfies SessionAutomationMutationResponse)
      }
      const inspectBody = await readBoundedJson(inspectResponse, owned.connection) as { data?: unknown } | undefined
      const current = projectSessionAutomation(inspectBody?.data)
      if (!current) {
        return reply.code(502).send({ status: "error", error: "Automation response was invalid" } satisfies SessionAutomationMutationResponse)
      }
      if (!await isOwnedAutomation(current, owned, sessionID, workspaceId, deps.workspaceManager, signal)) {
        return reply.code(403).send({ status: "error", error: "Automation does not belong to session" } satisfies SessionAutomationMutationResponse)
      }
      await owned.revalidate()

      const targetPath = action === "delete"
        ? `/api/experimental/automation/${encodedId}`
        : `/api/experimental/automation/${encodedId}/${action}`
      const method = action === "delete" ? "DELETE" : "POST"
      const response = await owned.connection.fetch(
        automationUrl(owned.connection, targetPath, current.directory),
        { method, headers: automationHeaders(owned.connection, current.directory), signal, redirect: "error" },
      )
      if (response.status === 404) {
        await response.body?.cancel()
        return reply.code(404).send({ status: "error", error: "Automation not found" } satisfies SessionAutomationMutationResponse)
      }
      if (!response.ok) {
        const upstream = await readUpstreamErrorMessage(response, owned.connection)
        return reply.code(502).send({
          status: "error",
          error: upstream ?? "Could not update the automation",
          ...(upstream ? { upstream: true as const } : {}),
        } satisfies SessionAutomationMutationResponse)
      }
      if (action === "delete") {
        await response.body?.cancel()
        owned.current()
        return { status: "ok" } satisfies SessionAutomationMutationResponse
      }
      const body = await readBoundedJson(response, owned.connection) as { data?: unknown } | undefined
      owned.current()
      const updated = projectSessionAutomation(body?.data)
      return updated
        ? ({ status: "ok", automation: updated.automation } satisfies SessionAutomationMutationResponse)
        : ({ status: "ok" } satisfies SessionAutomationMutationResponse)
    } catch (error) {
      if (error instanceof MissionScheduleInputError) {
        return reply.code(error.statusCode).send({ status: "error", error: error.message } satisfies SessionAutomationMutationResponse)
      }
      return reply.code(502).send({ status: "error", error: "Could not update the automation" } satisfies SessionAutomationMutationResponse)
    } finally {
      reply.raw.removeListener("close", abort)
    }
  }

  app.post<{ Params: { id: string; sessionId: string; automationId: string } }>(
    "/api/workspaces/:id/sessions/:sessionId/automations/:automationId/pause",
    async (request, reply) => mutate(request.params.id, request.params.sessionId, request.params.automationId, "pause", reply),
  )

  app.post<{ Params: { id: string; sessionId: string; automationId: string } }>(
    "/api/workspaces/:id/sessions/:sessionId/automations/:automationId/resume",
    async (request, reply) => mutate(request.params.id, request.params.sessionId, request.params.automationId, "resume", reply),
  )

  app.post<{ Params: { id: string; sessionId: string; automationId: string } }>(
    "/api/workspaces/:id/sessions/:sessionId/automations/:automationId/run",
    async (request, reply) => mutate(request.params.id, request.params.sessionId, request.params.automationId, "run", reply),
  )

  app.delete<{ Params: { id: string; sessionId: string; automationId: string } }>(
    "/api/workspaces/:id/sessions/:sessionId/automations/:automationId",
    async (request, reply) => mutate(request.params.id, request.params.sessionId, request.params.automationId, "delete", reply),
  )
}
