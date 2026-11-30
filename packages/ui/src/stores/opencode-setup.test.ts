import assert from "node:assert/strict"
import { describe, it } from "node:test"
import { createRoot } from "solid-js"
import type { OpenCodeUpdateStatus } from "../../../server/src/api-types"
import {
  createOpenCodeSetupController,
  localOpenCodeSetup,
  type OpenCodeSetupApi,
} from "./opencode-setup"

function status(overrides: Partial<OpenCodeUpdateStatus> = {}): OpenCodeUpdateStatus {
  return {
    state: "ready",
    serviceState: "ready",
    currentVersion: "2.4.2",
    daemonVersion: "2.4.2",
    minimumVersion: "2.4.2",
    recommendedVersion: "2.4.2",
    updateAvailable: false,
    canUpgrade: false,
    canRestart: true,
    canReload: true,
    ...overrides,
  } as OpenCodeUpdateStatus
}

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => { resolve = res; reject = rej })
  return { promise, resolve, reject }
}

describe("createOpenCodeSetupController", () => {
  it("routes status, update, restart and reload to the scoped backend without touching local state", async () => {
    const calls: string[] = []
    let current = status({ currentVersion: "2.4.1", daemonVersion: "2.4.1", updateAvailable: true, latestVersion: "2.4.2", canUpgrade: true })
    const api: OpenCodeSetupApi = {
      async fetchOpenCodeUpdateStatus(options) {
        calls.push(`get:${options?.recheck ? "recheck" : "cached"}`)
        return current
      },
      async updateOpenCode(options) {
        calls.push(`update:${options?.replaceLegacy ? "legacy" : "normal"}`)
        current = status({ currentVersion: "2.4.2", daemonVersion: "2.4.1", serviceState: "restart_available", updateAvailable: false, canUpgrade: false })
        return { success: true } as any
      },
      async startOpenCode(restart) {
        calls.push(restart ? "restart" : "start")
        current = status({ currentVersion: "2.4.2", daemonVersion: "2.4.2", serviceState: "ready" })
        return current
      },
      async reloadOpenCodeConfiguration() {
        calls.push("reload")
        return current
      },
    }

    await createRoot(async (dispose) => {
      try {
        const controller = createOpenCodeSetupController(() => api)
        await controller.refresh(false, true)
        assert.equal(controller.status()?.currentVersion, "2.4.1")
        assert.equal(controller.feedback(), "checked")
        assert.equal(localOpenCodeSetup.status(), undefined, "local setup singleton stays isolated")

        await controller.run("install")
        assert.equal(controller.status()?.daemonVersion, "2.4.2")
        assert.deepEqual(calls, ["get:recheck", "update:normal", "get:cached", "start"])

        await controller.run("reload")
        assert.equal(controller.feedback(), "reloaded")
        assert.deepEqual(calls, ["get:recheck", "update:normal", "get:cached", "start", "get:cached", "reload"])

        controller.dispose()
      } finally {
        dispose()
      }
    })
  })

  it("fences late replies after dispose or unavailable backend", async () => {
    const first = deferred<OpenCodeUpdateStatus>()
    const api: OpenCodeSetupApi = {
      fetchOpenCodeUpdateStatus: () => first.promise,
      updateOpenCode: async () => ({ success: true } as any),
      startOpenCode: async () => status(),
      reloadOpenCodeConfiguration: async () => status(),
    }

    await createRoot(async (dispose) => {
      try {
        const controller = createOpenCodeSetupController(() => api)
        const pending = controller.refresh()
        controller.dispose()
        first.resolve(status({ currentVersion: "2.4.2" }))
        await pending
        assert.equal(controller.status(), undefined, "disposed controller must ignore late status replies")
        assert.equal(controller.checkError(), false)

        const unavailable = createOpenCodeSetupController(() => undefined)
        await unavailable.refresh()
        assert.equal(unavailable.checkError(), true)
        unavailable.dispose()
      } finally {
        dispose()
      }
    })
  })
})
