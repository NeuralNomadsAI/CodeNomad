import assert from "node:assert/strict"
import { spawn, type ChildProcess } from "node:child_process"
import fs from "node:fs"
import { createServer } from "node:net"
import os from "node:os"
import path from "node:path"
import { afterEach, describe, it } from "node:test"

import type { SideCar } from "../api-types"
import { SideCarManager } from "./manager"
import {
  findListeningPids,
  isPortOpen,
  parsePids,
  resolveStartCwd,
  restartListener,
  SideCarControlError,
  startListener as startSideCar,
  stopListener,
} from "./process-control"

const children = new Set<ChildProcess>()

const tempDirs = new Set<string>()
const startedPorts = new Set<number>()

afterEach(async () => {
  // Listeners started by a start command are detached and not in `children`.
  for (const port of startedPorts) {
    for (const pid of await findListeningPids(port)) {
      try {
        process.kill(pid, "SIGKILL")
      } catch {
        // already gone
      }
    }
  }
  startedPorts.clear()
  for (const dir of tempDirs) fs.rmSync(dir, { recursive: true, force: true })
  tempDirs.clear()
  for (const child of children) {
    try {
      child.kill("SIGKILL")
    } catch {
      // already gone
    }
  }
  children.clear()
})

async function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = createServer()
    server.once("error", reject)
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address() as { port: number }
      server.close(() => resolve(port))
    })
  })
}

const LISTEN_SCRIPT = (port: number) =>
  `require("net").createServer().listen(${port}, "127.0.0.1", () => console.log("ready"))`

/** A plain, unsupervised listener process. */
async function startListener(port: number): Promise<ChildProcess> {
  const child = spawn(process.execPath, ["-e", LISTEN_SCRIPT(port)], { stdio: ["ignore", "pipe", "inherit"] })
  children.add(child)
  await waitUntil(() => isPortOpen(port), true)
  return child
}

/** A supervisor that relaunches its listener when it dies, like launchd KeepAlive. */
async function startSupervised(port: number): Promise<ChildProcess> {
  const supervisor = `
    const { spawn } = require("child_process")
    const run = () => spawn(process.execPath, ["-e", ${JSON.stringify(LISTEN_SCRIPT(port))}], { stdio: "ignore" }).once("exit", () => setTimeout(run, 300))
    run()
  `
  const child = spawn(process.execPath, ["-e", supervisor], { stdio: "ignore", detached: true })
  children.add(child)
  await waitUntil(() => isPortOpen(port), true)
  return child
}

async function waitUntil(check: () => Promise<boolean>, expected: boolean, timeoutMs = 8000) {
  const deadline = Date.now() + timeoutMs
  while ((await check()) !== expected) {
    if (Date.now() > deadline) throw new Error(`condition never became ${expected}`)
    await new Promise((resolve) => setTimeout(resolve, 100))
  }
}

describe("parsePids", () => {
  it("parses lsof -t output, ignoring blanks and duplicates", () => {
    assert.deepEqual(parsePids("123\n\n456\n123\nabc\n"), [123, 456])
  })
})

describe("stopListener", () => {
  it("terminates the process listening on the port", async () => {
    const port = await freePort()
    const child = await startListener(port)
    assert.deepEqual(await findListeningPids(port), [child.pid])

    await stopListener(port, { graceMs: 3000 })

    assert.equal(await isPortOpen(port), false)
  })

  it("is a no-op when nothing is listening", async () => {
    await stopListener(await freePort())
  })

  it("refuses to stop the CodeNomad server itself", async () => {
    const port = await freePort()
    const self = createServer()
    await new Promise<void>((resolve) => self.listen(port, "127.0.0.1", resolve))
    try {
      await assert.rejects(stopListener(port), (error: unknown) => {
        assert.ok(error instanceof SideCarControlError)
        assert.equal(error.code, "protected")
        return true
      })
      assert.equal(await isPortOpen(port), true, "own listener must be left alone")
    } finally {
      self.close()
    }
  })
})

describe("restartListener", () => {
  it("waits for a supervisor to bring the port back", async () => {
    const port = await freePort()
    await startSupervised(port)

    await restartListener(port, { graceMs: 3000, respawnMs: 8000 })

    assert.equal(await isPortOpen(port), true)
  })

  it("reports not_respawned when nothing restarts the process", async () => {
    const port = await freePort()
    await startListener(port)

    await assert.rejects(restartListener(port, { graceMs: 3000, respawnMs: 600 }), (error: unknown) => {
      assert.ok(error instanceof SideCarControlError)
      assert.equal(error.code, "not_respawned")
      return true
    })
    assert.equal(await isPortOpen(port), false, "the process was still stopped")
  })

  it("rejects when the port is not open", async () => {
    await assert.rejects(restartListener(await freePort()), (error: unknown) => {
      assert.ok(error instanceof SideCarControlError)
      assert.equal(error.code, "not_running")
      return true
    })
  })
})

function tempDir(): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "sidecar-test-"))
  tempDirs.add(dir)
  return dir
}

/** A shell command that starts a listener on `port`, as a user would configure. */
function listenCommand(port: number, extra = ""): string {
  return `${extra}exec ${JSON.stringify(process.execPath)} -e ${JSON.stringify(LISTEN_SCRIPT(port))}`
}

describe("restartListener with a start command", () => {
  it("runs the command after stopping an unsupervised process, logging its output", async () => {
    const port = await freePort()
    startedPorts.add(port)
    const logPath = path.join(tempDir(), "logs", "svc.log")
    await startListener(port)

    await restartListener(port, {
      graceMs: 3000,
      respawnMs: 8000,
      supervisorGraceMs: 400,
      startCommand: { command: listenCommand(port, "echo starting-svc; "), logPath },
    })

    assert.equal(await isPortOpen(port), true)
    assert.match(fs.readFileSync(logPath, "utf8"), /starting-svc/)
    assert.match(fs.readFileSync(logPath, "utf8"), /ready/)
  })

  it("does not run the command when a supervisor already brought the port back", async () => {
    const port = await freePort()
    await startSupervised(port)
    const marker = path.join(tempDir(), "ran")

    await restartListener(port, {
      graceMs: 3000,
      respawnMs: 8000,
      supervisorGraceMs: 6000,
      startCommand: { command: `touch ${marker}`, logPath: path.join(tempDir(), "svc.log") },
    })

    assert.equal(await isPortOpen(port), true)
    assert.equal(fs.existsSync(marker), false, "start command must not double-start a supervised SideCar")
  })

  it("starts a stopped SideCar that has a command", async () => {
    const port = await freePort()
    startedPorts.add(port)

    await restartListener(port, {
      respawnMs: 8000,
      startCommand: { command: listenCommand(port), logPath: path.join(tempDir(), "svc.log") },
    })

    assert.equal(await isPortOpen(port), true)
  })

  it("fails fast with start_failed when the command exits non-zero", async () => {
    const port = await freePort()
    const started = Date.now()

    await assert.rejects(
      restartListener(port, { respawnMs: 10000, startCommand: { command: "echo boom >&2; exit 3", logPath: path.join(tempDir(), "svc.log") } }),
      (error: unknown) => {
        assert.ok(error instanceof SideCarControlError)
        assert.equal(error.code, "start_failed")
        assert.match(error.message, /exit code 3/)
        return true
      },
    )
    assert.ok(Date.now() - started < 5000, "must not wait out the full timeout")
  })

  it("reports start_failed when the command runs but never opens the port", async () => {
    const port = await freePort()
    await assert.rejects(
      restartListener(port, { respawnMs: 700, startCommand: { command: "sleep 3", logPath: path.join(tempDir(), "svc.log") } }),
      (error: unknown) => error instanceof SideCarControlError && error.code === "start_failed",
    )
  })
})

describe("startSideCar", () => {
  it("runs the command for a stopped SideCar, without a supervisor grace period", async () => {
    const port = await freePort()
    startedPorts.add(port)
    const started = Date.now()

    await startSideCar(port, { command: listenCommand(port), logPath: path.join(tempDir(), "svc.log") }, 8000)

    assert.equal(await isPortOpen(port), true)
    assert.ok(Date.now() - started < 2500, "must not wait out a supervisor window")
  })

  it("is a successful no-op when already running, and does not run the command", async () => {
    const port = await freePort()
    await startListener(port)
    const marker = path.join(tempDir(), "ran")

    await startSideCar(port, { command: `touch ${marker}`, logPath: path.join(tempDir(), "svc.log") })

    assert.equal(fs.existsSync(marker), false)
    assert.equal(await isPortOpen(port), true, "the running process is left alone")
  })

  it("reports no_start_command when stopped and nothing is configured", async () => {
    await assert.rejects(startSideCar(await freePort(), undefined), (error: unknown) => {
      assert.ok(error instanceof SideCarControlError)
      assert.equal(error.code, "no_start_command")
      return true
    })
  })
})

describe("start command working directory", () => {
  it("runs the command in the configured directory", async () => {
    const port = await freePort()
    startedPorts.add(port)
    const dir = fs.realpathSync(tempDir())
    const logPath = path.join(tempDir(), "svc.log")

    await restartListener(port, {
      respawnMs: 8000,
      startCommand: { command: listenCommand(port, "pwd; "), logPath, cwd: dir },
    })

    assert.ok(fs.readFileSync(logPath, "utf8").split("\n").includes(dir), "pwd must print the configured directory")
  })

  it("fails with start_failed, without running anything, when the directory is missing", async () => {
    const port = await freePort()
    const dir = tempDir()
    const marker = path.join(dir, "ran")

    await assert.rejects(
      restartListener(port, {
        startCommand: { command: `touch ${marker}`, logPath: path.join(dir, "svc.log"), cwd: path.join(dir, "missing") },
      }),
      (error: unknown) => {
        assert.ok(error instanceof SideCarControlError)
        assert.equal(error.code, "start_failed")
        assert.match(error.message, /Working directory does not exist/)
        return true
      },
    )
    assert.equal(fs.existsSync(marker), false)
  })

  it("rejects a file used as the working directory", async () => {
    const dir = tempDir()
    const file = path.join(dir, "file.txt")
    fs.writeFileSync(file, "x")
    await assert.rejects(
      restartListener(await freePort(), { startCommand: { command: "true", logPath: path.join(dir, "svc.log"), cwd: file } }),
      (error: unknown) => error instanceof SideCarControlError && error.code === "start_failed",
    )
  })

  it("expands ~ and resolves relative paths", () => {
    assert.equal(resolveStartCwd("~"), os.homedir())
    assert.equal(resolveStartCwd("~/svc"), path.join(os.homedir(), "svc"))
    assert.equal(resolveStartCwd("  sub/dir "), path.resolve("sub/dir"))
    assert.equal(resolveStartCwd("/abs/path"), "/abs/path")
  })
})

describe("SideCarManager.control", () => {
  function createManager(
    records: Array<{ id: string; name: string; port: number; startCommand?: string }>,
    options: { respawnMs?: number } = {},
  ) {
    const patches: unknown[] = []
    const published: Array<{ type: string; sidecar?: SideCar }> = []
    const now = new Date().toISOString()
    const manager = new SideCarManager({
      settings: {
        getOwner: () => ({
          sidecars: records.map((record) => ({
            ...record,
            kind: "port",
            insecure: true,
            prefixMode: "strip",
            createdAt: now,
            updatedAt: now,
          })),
        }),
        mergePatchOwner: (_scope: string, _owner: string, patch: unknown) => patches.push(patch),
      } as never,
      eventBus: { publish: (event: { type: string; sidecar?: SideCar }) => published.push(event) } as never,
      logger: { warn: () => undefined, info: () => undefined, error: () => undefined, debug: () => undefined } as never,
      ...options,
    })
    return { manager, published, patches }
  }

  it("stops each port once for SideCars that share it, and isolates failures", async () => {
    const port = await freePort()
    const child = await startListener(port)
    const exited = new Promise<void>((resolve) => child.once("exit", () => resolve()))
    const { manager, published } = createManager([
      { id: "admin", name: "Admin", port },
      { id: "admin-sidecar", name: "Admin Sidecar", port },
    ])
    await manager.list()

    const results = await manager.control("stop", ["admin", "admin-sidecar", "missing", "admin"])

    assert.deepEqual(
      results.map((result) => [result.id, result.ok, result.status, result.code]),
      [
        ["admin", true, "stopped", undefined],
        ["admin-sidecar", true, "stopped", undefined],
        ["missing", false, "stopped", "not_found"],
      ],
    )
    await exited
    assert.ok(
      published.some((event) => event.type === "sidecar.updated" && event.sidecar?.status === "stopped"),
      "a status event must be published so the UI refreshes",
    )
  })

  it("reports a restart that nothing relaunched as a failure with the real status", async () => {
    const port = await freePort()
    await startListener(port)
    const { manager } = createManager([{ id: "solo", name: "Solo", port }], { respawnMs: 500 })
    await manager.list()

    const [result] = await manager.control("restart", ["solo"])

    assert.equal(result?.ok, false)
    assert.equal(result?.code, "not_respawned")
    assert.equal(result?.status, "stopped")
  })

  it("restarts a stopped SideCar with its start command and persists the command on update", async () => {
    const port = await freePort()
    startedPorts.add(port)
    const cwd = process.cwd()
    process.chdir(tempDir())
    try {
      const { manager, published, patches } = createManager([{ id: "svc", name: "Svc", port }])
      await manager.list()

      const updated = await manager.update("svc", { startCommand: `  ${listenCommand(port)}  ` })
      assert.equal(updated.startCommand, listenCommand(port), "command is trimmed")
      assert.ok(JSON.stringify(patches.at(-1)).includes("startCommand"), "command is persisted")
      assert.ok(published.some((event) => event.sidecar?.startCommand), "other UIs are notified of the edit")

      const [result] = await manager.control("restart", ["svc"])
      assert.deepEqual([result?.ok, result?.status], [true, "running"])
      assert.ok(fs.existsSync(path.join(process.cwd(), "logs", "svc.log")))

      const cleared = await manager.update("svc", { startCommand: "" })
      assert.equal(cleared.startCommand, undefined, "empty string clears the command")
    } finally {
      process.chdir(cwd)
    }
  })

  it("starts stopped SideCars in a batch, isolating the ones with no command", async () => {
    const port = await freePort()
    const idle = await freePort()
    const running = await freePort()
    startedPorts.add(port)
    await startListener(running)
    const cwd = process.cwd()
    process.chdir(tempDir())
    try {
      const { manager } = createManager([
        { id: "stopped-with-cmd", name: "A", port, startCommand: listenCommand(port) },
        { id: "stopped-no-cmd", name: "B", port: idle },
        { id: "already-running", name: "C", port: running },
      ])
      await manager.list()

      const results = await manager.control("start", ["stopped-with-cmd", "stopped-no-cmd", "already-running"])

      assert.deepEqual(
        results.map((result) => [result.id, result.ok, result.status, result.code]),
        [
          ["stopped-with-cmd", true, "running", undefined],
          ["stopped-no-cmd", false, "stopped", "no_start_command"],
          ["already-running", true, "running", undefined],
        ],
      )
    } finally {
      process.chdir(cwd)
    }
  })

  it("persists startCwd, runs the restart in it, and clears it with an empty string", async () => {
    const port = await freePort()
    startedPorts.add(port)
    const workDir = fs.realpathSync(tempDir())
    const cwd = process.cwd()
    process.chdir(tempDir())
    try {
      const { manager, patches } = createManager([{ id: "svc", name: "Svc", port }])
      await manager.list()

      const updated = await manager.update("svc", { startCommand: listenCommand(port, "pwd; "), startCwd: `  ${workDir}  ` })
      assert.equal(updated.startCwd, workDir, "cwd is trimmed")
      assert.ok(JSON.stringify(patches.at(-1)).includes("startCwd"), "cwd is persisted")

      const [result] = await manager.control("restart", ["svc"])
      assert.equal(result?.ok, true)
      const log = fs.readFileSync(path.join(process.cwd(), "logs", "svc.log"), "utf8")
      assert.ok(log.split("\n").includes(workDir), "the manager must pass the cwd through")

      assert.equal((await manager.update("svc", { startCwd: "" })).startCwd, undefined)
    } finally {
      process.chdir(cwd)
    }
  })
})
