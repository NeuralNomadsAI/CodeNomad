import type { LocationRef } from "@opencode/client"
import type { Instance } from "../../types/instance"
import { getLogger } from "../../lib/logger"
import { getInstanceMetadata, getInstanceMetadataGeneration, mergeInstanceMetadata } from "../../stores/instance-metadata"
import { locationAuthorityKey, requestLocationOptions, toRequestLocation } from "../../stores/request-locations"
import { backendEvents } from "../server-events"
import { getRootClient } from "../../stores/opencode-client"

const log = getLogger("session")
const pendingMetadataRequests = new Map<string, {
  client: NonNullable<Instance["client"]>
  generation: number
  signal?: AbortSignal
  locationKey: string
  promise: Promise<void>
}>()
const pendingProjectMetadataRequests = new Map<string, {
  client: NonNullable<Instance["client"]>
  generation: number
  signal?: AbortSignal
  promise: Promise<void>
}>()

function locationKey(location: LocationRef): string {
  return locationAuthorityKey(location)
}

function metadataMatchesLocation(metadata: Instance["metadata"] | undefined, location: LocationRef): boolean {
  if (!metadata) return false
  const resolved = metadata.mcpStatus?.location
  return Boolean(resolved && locationAuthorityKey(resolved) === locationAuthorityKey(location))
}

function hasMetadataLoaded(metadata?: Instance["metadata"], location?: LocationRef): boolean {
  if (!metadata) return false
  if (metadata.project === undefined || metadata.mcpStatus === undefined) return false
  return !location || metadataMatchesLocation(metadata, location)
}

export function loadInstanceMetadata(instance: Instance, options?: { force?: boolean; location?: LocationRef; signal?: AbortSignal }): Promise<void> {
  const attachment = backendEvents.signalForInstance(instance.id)
  const signal = options?.signal ? AbortSignal.any([attachment, options.signal]) : attachment
  if (signal.aborted) return Promise.resolve()
  const client = instance.client
  if (!client) {
    log.warn("[metadata] Skipping fetch; client missing", { instanceId: instance.id })
    return Promise.resolve()
  }

  const location = options?.location ?? { directory: instance.folder }
  const currentLocationKey = locationKey(location)
  const currentMetadata = getInstanceMetadata(instance.id) ?? instance.metadata
  if (!options?.force && hasMetadataLoaded(currentMetadata, location)) {
    return Promise.resolve()
  }

  const generation = getInstanceMetadataGeneration(instance.id)
  const pending = pendingMetadataRequests.get(instance.id)
  if (pending?.client === client
    && pending.signal === signal
    && pending.generation === generation
    && pending.locationKey === currentLocationKey) return pending.promise
  const request = { client, generation, signal, locationKey: currentLocationKey, promise: Promise.resolve() as Promise<void> }
  request.promise = (async () => {
    try {
      const requestLocation = toRequestLocation(location)
      const [projectResult, projectsResult, mcpResult] = await Promise.allSettled([
        loadInstanceProjectMetadata(instance, options),
        client.project.list(undefined, { signal }),
        getRootClient(instance.id).mcp.list({ location: requestLocation }, { ...requestLocationOptions(location), signal }),
      ])

      const currentProject = getInstanceMetadata(instance.id)?.project
      const listedProject = currentProject && projectsResult.status === "fulfilled"
        ? projectsResult.value.find((project) => project.id === currentProject.id)
        : undefined
      const latestMetadata = getInstanceMetadata(instance.id) ?? currentMetadata
      const updates: Instance["metadata"] = { ...(latestMetadata ?? {}) }
      if (latestMetadata && !metadataMatchesLocation(latestMetadata, location)) {
        updates.mcpStatus = undefined
      }

      if (projectResult.status === "fulfilled" && currentProject && listedProject?.vcs) {
        updates.project = { ...currentProject, vcs: listedProject.vcs }
      }

      if (mcpResult.status === "fulfilled") {
        updates.mcpStatus = mcpResult.value
      }

      if (!updates?.version && instance.binaryVersion) {
        updates.version = instance.binaryVersion
      }


      if (signal?.aborted || pendingMetadataRequests.get(instance.id) !== request
        || getInstanceMetadataGeneration(instance.id) !== generation) return
      mergeInstanceMetadata(instance.id, updates)
    } catch (error) {
      log.error("Failed to load instance metadata", error)
    } finally {
      if (pendingMetadataRequests.get(instance.id) === request) pendingMetadataRequests.delete(instance.id)
    }
  })()
  pendingMetadataRequests.set(instance.id, request)
  return request.promise
}

export function loadInstanceProjectMetadata(instance: Instance, options?: { force?: boolean; signal?: AbortSignal }): Promise<void> {
  const attachment = backendEvents.signalForInstance(instance.id)
  const signal = options?.signal ? AbortSignal.any([attachment, options.signal]) : attachment
  if (signal.aborted) return Promise.resolve()
  const client = instance.client
  if (!client?.location?.get) return Promise.resolve()
  const currentMetadata = getInstanceMetadata(instance.id) ?? instance.metadata
  if (!options?.force && currentMetadata && "project" in currentMetadata) return Promise.resolve()

  const generation = getInstanceMetadataGeneration(instance.id)
  const pending = pendingProjectMetadataRequests.get(instance.id)
  if (pending?.client === client && pending.signal === signal && pending.generation === generation) return pending.promise
  const request = { client, generation, signal, promise: Promise.resolve() as Promise<void> }
  request.promise = Promise.resolve()
    .then(() => client.location.get({ location: { directory: instance.folder } }, { signal }))
    .then((location) => {
      if (signal?.aborted || pendingProjectMetadataRequests.get(instance.id) !== request
        || getInstanceMetadataGeneration(instance.id) !== generation) return
      mergeInstanceMetadata(instance.id, {
        project: location.project,
        ...(!currentMetadata?.version && instance.binaryVersion ? { version: instance.binaryVersion } : {}),
      })
    })
    .catch((error) => log.warn("Failed to load project metadata", { instanceId: instance.id, error }))
    .finally(() => {
      if (pendingProjectMetadataRequests.get(instance.id) === request) pendingProjectMetadataRequests.delete(instance.id)
    })
  pendingProjectMetadataRequests.set(instance.id, request)
  return request.promise
}

export { hasMetadataLoaded }


