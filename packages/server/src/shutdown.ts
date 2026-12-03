import { StringDecoder } from "node:string_decoder"

type ShutdownLogger = Pick<import("./logger").Logger, "info" | "warn" | "error">
type ShutdownOperation = () => void | Promise<void>

export type ServerShutdownTrigger = NodeJS.Signals | "stdin"
export const SERVER_SHUTDOWN_COMPLETE = "CODENOMAD_SHUTDOWN_STATUS:complete"
export const SERVER_SHUTDOWN_INCOMPLETE = "CODENOMAD_SHUTDOWN_STATUS:incomplete"
export const STDIN_SHUTDOWN_COMMAND = "codenomad:shutdown"

interface ShutdownSignalSource {
  on: (signal: "SIGINT" | "SIGTERM", listener: () => void) => unknown
}

export function installShutdownSignalHandlers(
  source: ShutdownSignalSource,
  shutdown: (signal: ServerShutdownTrigger) => Promise<void>,
): void {
  source.on("SIGINT", () => void shutdown("SIGINT"))
  source.on("SIGTERM", () => void shutdown("SIGTERM"))
}

interface ShutdownStdinSource {
  on(event: "data", listener: (chunk: Buffer | string) => void): unknown
  off?(event: "data", listener: (chunk: Buffer | string) => void): unknown
  destroy?(): unknown
}

export function installShutdownStdinHandler(
  source: ShutdownStdinSource,
  shutdown: (signal: ServerShutdownTrigger) => Promise<void>,
  handleLine?: (line: string) => boolean,
): void {
  let buffer = ""
  const decoder = new StringDecoder("utf8")
  let requested = false
  const onData = (chunk: Buffer | string) => {
    buffer += decoder.write(typeof chunk === "string" ? Buffer.from(chunk) : chunk)
    const lines = buffer.split(/\r?\n/)
    buffer = lines.pop() ?? ""
    let shutdownRequested = false
    for (const line of lines) {
      if (line.trim() === STDIN_SHUTDOWN_COMMAND) shutdownRequested = true
      else handleLine?.(line)
    }
    if (!shutdownRequested || requested) return

    requested = true
    // Accepted requests can still need a native-parent response while draining.
    // The entry point destroys stdin once resource cleanup completes.
    if (!handleLine) {
      source.off?.("data", onData)
      source.destroy?.()
    }
    void shutdown("stdin")
  }
  source.on("data", onData)
}

interface ExitEventSource {
  once(event: "beforeExit", listener: () => void): unknown
  off(event: "beforeExit", listener: () => void): unknown
  exitCode?: number | string | null
}

/** A drained event loop ends the process with status 0 even while `main` is still
 * pending. Until the returned function runs, that exit is a failed startup. */
export function guardIncompleteStartup(source: ExitEventSource, logger: ShutdownLogger, phase: () => string): () => void {
  const onBeforeExit = () => {
    logger.error({ phase: phase() }, "Startup stalled: the event loop emptied before the server was listening")
    source.exitCode = 1
  }
  source.once("beforeExit", onBeforeExit)
  return () => { source.off("beforeExit", onBeforeExit) }
}

export type ServerShutdownOperations = Record<
  "stopInstanceEventBridge" | "stopSidecars" | "stopClientConnections" | "stopRemoteControl" | "stopRemoteProxySessions" | "stopWorkspaces" |
  "stopHttpServers" | "stopReleaseMonitor",
  ShutdownOperation
>

export function createServerShutdownHandler(options: { shutdown: () => Promise<void>; logger: ShutdownLogger;
  forceExit?: (code: number) => void; setExitCode?: (code: number) => void;
  reportStatus?: (status: string) => void; holdAfterFailure?: () => Promise<void>;
  retryDelayMs?: number; retryAttempts?: number }) {
  const forceExit = options.forceExit ?? process.exit
  const setExitCode = options.setExitCode ?? ((code: number) => { process.exitCode = code })
  const reportStatus = options.reportStatus ?? ((status: string) => console.log(status))
  let pending: Promise<void> | undefined
  return (signal: ServerShutdownTrigger): Promise<void> => {
    if (pending) {
      options.logger.error({ signal }, "Additional shutdown signal received; forcing nonzero exit")
      forceExit(1)
      return pending
    }
    options.logger.info({ signal }, "Received shutdown signal, stopping workspaces and server")
    pending = Promise.resolve().then(options.shutdown).then(() => {
      options.logger.info({}, "Shutdown complete")
      reportStatus(SERVER_SHUTDOWN_COMPLETE)
      setExitCode(0)
    }, async (error) => {
      options.logger.error({ err: error }, "Server shutdown incomplete; retrying cleanup")
      const retryAttempts = Math.max(0, Math.floor(options.retryAttempts ?? 3))
      for (let attempt = 1; attempt <= retryAttempts; attempt += 1) {
        await new Promise<void>((resolve) => setTimeout(resolve, options.retryDelayMs ?? 250))
        try {
          await options.shutdown()
          options.logger.info({}, "Shutdown cleanup retry completed")
          reportStatus(SERVER_SHUTDOWN_COMPLETE)
          setExitCode(0)
          return
        } catch (retryError) {
          options.logger.warn({ err: retryError, attempt, attempts: retryAttempts }, "Shutdown cleanup retry remains incomplete")
        }
      }
      options.logger.error({ attempts: retryAttempts }, "Shutdown cleanup retries exhausted; preserving process-tree containment")
      reportStatus(SERVER_SHUTDOWN_INCOMPLETE)
      setExitCode(1)
      if (options.holdAfterFailure) await options.holdAfterFailure()
    })
    return pending
  }
}

export async function orchestrateServerShutdown(
  operations: ServerShutdownOperations,
  logger: ShutdownLogger,
  workspaceAttempts = 2,
): Promise<void> {
  const errors: unknown[] = []
  const namedError = (name: keyof ServerShutdownOperations, cause: unknown) => Object.assign(
    new Error(`${name} failed: ${cause instanceof Error ? cause.message : String(cause)}`),
    { cause },
  )
  const settle = async (pending: Array<[keyof ServerShutdownOperations, ShutdownOperation]>) => {
    const results = await Promise.allSettled(pending.map(([, run]) => Promise.resolve().then(run)))
    for (let index = 0; index < results.length; index += 1) {
      const result = results[index]!
      if (result.status !== "rejected") continue
      const error = namedError(pending[index]![0], result.reason)
      errors.push(error)
      logger.error({ err: error }, "Server resource shutdown failed")
    }
  }

  // Drain accepted HTTP handlers while their workspace and native-parent
  // authority is still available for receipt and mission commits.
  const httpShutdown = settle([["stopHttpServers", operations.stopHttpServers]])
  const workspaceShutdown = (async () => {
    await httpShutdown
    const attempts = Math.max(1, Math.floor(workspaceAttempts))
    for (let attempt = 1; attempt <= attempts; attempt += 1) {
      const [result] = await Promise.allSettled([Promise.resolve().then(operations.stopWorkspaces)])
      if (result.status === "fulfilled") break
      if (attempt < attempts) {
        logger.warn({ err: result.reason, attempt, attempts }, "Workspace manager shutdown failed; retrying cleanup")
        continue
      }
      const error = namedError("stopWorkspaces", result.reason)
      errors.push(error)
      logger.error({ err: error, attempts }, "Workspace manager shutdown failed")
    }
  })()
  await Promise.all([
    settle([
      ["stopInstanceEventBridge", operations.stopInstanceEventBridge], ["stopSidecars", operations.stopSidecars],
      ["stopClientConnections", operations.stopClientConnections], ["stopRemoteControl", operations.stopRemoteControl],
      ["stopRemoteProxySessions", operations.stopRemoteProxySessions],
      ["stopReleaseMonitor", operations.stopReleaseMonitor],
    ]),
    workspaceShutdown,
  ])
  if (errors.length) throw new AggregateError(errors, "Server shutdown failed")
}
