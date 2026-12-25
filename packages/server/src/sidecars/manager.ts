import { connect } from "net"
import type { EventBus } from "../events/bus"
import type { Logger } from "../logger"
import type { SettingsService } from "../settings/service"
import type {
  SideCar,
  SideCarAction,
  SideCarActionResult,
  SideCarKind,
  SideCarPrefixMode,
  SideCarStatus,
} from "../api-types"
import {
  restartListener,
  SideCarControlError,
  sidecarLogPath,
  startListener,
  stopListener,
  type StartCommandSpec,
} from "./process-control"

interface SideCarManagerOptions {
  settings: SettingsService
  eventBus: EventBus
  logger: Logger
  /** How long a restart waits for the port to come back. Defaults to `restartListener`'s. */
  respawnMs?: number
}

interface SideCarConfigRecord {
  id: string
  kind: SideCarKind
  name: string
  port: number
  insecure: boolean
  prefixMode: SideCarPrefixMode
  startCommand?: string
  startCwd?: string
  createdAt: string
  updatedAt: string
}

interface SideCarRuntimeRecord {
  status: SideCarStatus
}

export class SideCarManager {
  private readonly configs = new Map<string, SideCarConfigRecord>()
  private readonly runtime = new Map<string, SideCarRuntimeRecord>()

  constructor(private readonly options: SideCarManagerOptions) {
    for (const record of this.loadConfiguredSideCars()) {
      this.configs.set(record.id, record)
      this.runtime.set(record.id, { status: "stopped" })
    }

    queueMicrotask(() => {
      for (const record of this.configs.values()) {
        void this.refreshPortSideCar(record.id).catch((error) => {
          this.options.logger.warn({ sidecarId: record.id, err: error }, "Failed to probe sidecar port")
        })
      }
    })
  }

  async list(): Promise<SideCar[]> {
    await this.refreshPortStatuses()
    return Array.from(this.configs.values()).map((record) => this.toSideCar(record))
  }

  async get(id: string): Promise<SideCar | undefined> {
    if (!this.configs.has(id)) return undefined
    await this.refreshPortSideCar(id)
    return this.toSideCar(this.requireConfig(id))
  }

  async create(input: {
    kind: SideCarKind
    name: string
    port: number
    insecure: boolean
    prefixMode: SideCarPrefixMode
    startCommand?: string
    startCwd?: string
  }): Promise<SideCar> {
    const normalizedName = input.name.trim()
    const id = this.buildSideCarId(normalizedName)
    if (this.configs.has(id)) {
      throw new Error(`SideCar '${id}' already exists`)
    }

    const now = new Date().toISOString()
    const record: SideCarConfigRecord = {
      id,
      kind: input.kind,
      name: normalizedName,
      port: input.port,
      insecure: input.insecure,
      prefixMode: input.prefixMode,
      ...(input.startCommand?.trim() ? { startCommand: input.startCommand.trim() } : {}),
      ...(input.startCwd?.trim() ? { startCwd: input.startCwd.trim() } : {}),
      createdAt: now,
      updatedAt: now,
    }

    this.configs.set(record.id, record)
    this.runtime.set(record.id, { status: "stopped" })
    this.persistConfigs()
    await this.refreshPortSideCar(record.id)
    return this.toSideCar(record)
  }

  async update(
    id: string,
    input: Partial<{
      name: string
      port: number
      insecure: boolean
      prefixMode: SideCarPrefixMode
      startCommand: string
      startCwd: string
    }>,
  ): Promise<SideCar> {
    const record = this.requireConfig(id)

    record.name = typeof input.name === "string" ? input.name.trim() : record.name
    record.port = typeof input.port === "number" ? input.port : record.port
    record.insecure = typeof input.insecure === "boolean" ? input.insecure : record.insecure
    record.prefixMode = typeof input.prefixMode === "string" ? input.prefixMode : record.prefixMode
    if (typeof input.startCommand === "string") {
      record.startCommand = input.startCommand.trim() || undefined
    }
    if (typeof input.startCwd === "string") {
      record.startCwd = input.startCwd.trim() || undefined
    }
    record.updatedAt = new Date().toISOString()

    this.persistConfigs()
    // The probe only publishes on a status change, but a start-command edit
    // must reach other open UIs too.
    this.publish(id)
    await this.refreshPortSideCar(id)
    return this.toSideCar(record)
  }

  async delete(id: string): Promise<boolean> {
    const record = this.configs.get(id)
    if (!record) return false

    this.configs.delete(id)
    this.runtime.delete(id)
    this.persistConfigs()
    this.options.eventBus.publish({ type: "sidecar.removed", sidecarId: id })
    return true
  }

  /**
   * Start, stop or restart several SideCars at once. SideCars that share a port are
   * the same process, so each port is acted on once and the outcome is shared.
   * One failure never aborts the rest of the batch.
   */
  async control(action: SideCarAction, ids: string[]): Promise<SideCarActionResult[]> {
    const uniqueIds = Array.from(new Set(ids))
    const byPort = new Map<number, string[]>()
    const results = new Map<string, SideCarActionResult>()

    for (const id of uniqueIds) {
      const record = this.configs.get(id)
      if (!record) {
        results.set(id, { id, ok: false, status: "stopped", code: "not_found", error: "SideCar not found" })
        continue
      }
      byPort.set(record.port, [...(byPort.get(record.port) ?? []), id])
    }

    await Promise.all(
      Array.from(byPort.entries()).map(async ([port, groupIds]) => {
        let failure: SideCarControlError | null = null
        try {
          if (action === "stop") {
            await stopListener(port)
          } else {
            // Same port means same process, so any entry's command will do.
            const source = groupIds.map((id) => this.configs.get(id)!).find((record) => record.startCommand)
            const startCommand: StartCommandSpec | undefined = source?.startCommand
              ? { command: source.startCommand, logPath: sidecarLogPath(source.id), cwd: source.startCwd }
              : undefined
            if (action === "start") {
              await startListener(port, startCommand)
            } else {
              await restartListener(port, { startCommand, respawnMs: this.options.respawnMs })
            }
          }
        } catch (error) {
          failure =
            error instanceof SideCarControlError
              ? error
              : new SideCarControlError("failed", error instanceof Error ? error.message : String(error))
          this.options.logger.warn({ sidecarIds: groupIds, port, action, err: error }, "SideCar control action failed")
        }

        for (const id of groupIds) {
          await this.refreshPortSideCar(id)
          const status = this.runtime.get(id)?.status ?? "stopped"
          results.set(
            id,
            failure
              ? { id, ok: false, status, code: failure.code, error: failure.message }
              : { id, ok: true, status },
          )
        }
      }),
    )

    return uniqueIds.map((id) => results.get(id)!)
  }

  async shutdown() {
    return
  }

  buildTargetOrigin(sidecar: Pick<SideCar, "port" | "insecure">): string {
    const protocol = sidecar.insecure ? "http" : "https"
    return `${protocol}://127.0.0.1:${sidecar.port}`
  }

  buildProxyBasePath(id: string): string {
    return `/sidecars/${encodeURIComponent(id)}`
  }

  buildTargetPath(id: string, incomingPath: string, search = ""): string {
    const record = this.requireConfig(id)
    const publicBase = this.buildProxyBasePath(id)
    const normalizedPath = incomingPath || publicBase

    if (record.prefixMode === "preserve") {
      return `${normalizedPath}${search}`
    }

    let stripped = normalizedPath.startsWith(publicBase) ? normalizedPath.slice(publicBase.length) : normalizedPath
    if (!stripped || stripped === "/") {
      stripped = "/"
    } else if (!stripped.startsWith("/")) {
      stripped = `/${stripped}`
    }
    return `${stripped}${search}`
  }

  private async refreshPortStatuses() {
    await Promise.all(Array.from(this.configs.values()).map((record) => this.refreshPortSideCar(record.id)))
  }

  private async refreshPortSideCar(id: string) {
    const record = this.configs.get(id)
    if (!record) return
    const isAvailable = await this.isPortAvailable(record.port)
    const current = this.runtime.get(id)
    const nextStatus: SideCarStatus = isAvailable ? "running" : "stopped"
    if (current?.status === nextStatus) {
      return
    }

    this.runtime.set(id, { status: nextStatus })
    record.updatedAt = new Date().toISOString()
    this.publish(id)
  }

  private publish(id: string) {
    const record = this.configs.get(id)
    if (!record) return
    this.options.eventBus.publish({ type: "sidecar.updated", sidecar: this.toSideCar(record) })
  }

  private toSideCar(record: SideCarConfigRecord): SideCar {
    const runtime = this.runtime.get(record.id)
    return {
      id: record.id,
      kind: record.kind,
      name: record.name,
      port: record.port,
      insecure: record.insecure,
      prefixMode: record.prefixMode,
      ...(record.startCommand ? { startCommand: record.startCommand } : {}),
      ...(record.startCwd ? { startCwd: record.startCwd } : {}),
      status: runtime?.status ?? "stopped",
      createdAt: record.createdAt,
      updatedAt: record.updatedAt,
    }
  }

  private requireConfig(id: string): SideCarConfigRecord {
    const record = this.configs.get(id)
    if (!record) {
      throw new Error("SideCar not found")
    }
    return record
  }

  private persistConfigs() {
    const sidecars = Array.from(this.configs.values()).map((record) => ({ ...record }))
    this.options.settings.mergePatchOwner("config", "server", { sidecars })
  }

  private loadConfiguredSideCars(): SideCarConfigRecord[] {
    const serverConfig = this.options.settings.getOwner("config", "server") as { sidecars?: unknown }
    const list = Array.isArray(serverConfig?.sidecars) ? serverConfig.sidecars : []
    const records: SideCarConfigRecord[] = []
    for (const item of list) {
      if (!item || typeof item !== "object") continue
      const record = item as Record<string, unknown>
      const kind = record.kind === "port" ? "port" : null
      const id = typeof record.id === "string" && record.id.trim() ? record.id.trim() : null
      const name = typeof record.name === "string" && record.name.trim() ? record.name.trim() : null
      const port = typeof record.port === "number" && Number.isInteger(record.port) ? record.port : null
      if (!kind || !id || !name || !port) continue

      const insecure = record.insecure === true
      const prefixMode = record.prefixMode === "preserve" ? "preserve" : "strip"
      const createdAt = typeof record.createdAt === "string" && record.createdAt ? record.createdAt : new Date().toISOString()
      const updatedAt = typeof record.updatedAt === "string" && record.updatedAt ? record.updatedAt : createdAt
      const startCommand = typeof record.startCommand === "string" && record.startCommand.trim() ? record.startCommand.trim() : undefined
      const startCwd = typeof record.startCwd === "string" && record.startCwd.trim() ? record.startCwd.trim() : undefined
      records.push({
        id,
        kind,
        name,
        port,
        insecure,
        prefixMode,
        ...(startCommand ? { startCommand } : {}),
        ...(startCwd ? { startCwd } : {}),
        createdAt,
        updatedAt,
      })
    }
    return records
  }

  private isPortAvailable(port: number): Promise<boolean> {
    return new Promise((resolve) => {
      const socket = connect({ port, host: "127.0.0.1" }, () => {
        socket.end()
        resolve(true)
      })
      socket.once("error", () => {
        socket.destroy()
        resolve(false)
      })
    })
  }

  private buildSideCarId(name: string): string {
    const normalized = name
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/-{2,}/g, "-")
      .replace(/^-|-$/g, "")

    if (!normalized) {
      throw new Error("SideCar name must include letters or numbers")
    }

    return normalized
  }
}
