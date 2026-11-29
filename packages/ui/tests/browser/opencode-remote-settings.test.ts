import assert from "node:assert/strict"
import { after, before, test } from "node:test"
import { chromium, type Browser, type Page } from "playwright"
import { borrowFixture } from "./fixture-borrow"
import { armFixtureNavigationBudget } from "./fixture-navigation-budget"

let browser: Browser, url: string
before(async () => {
  const fixture = await borrowFixture({
    name: "opencode-remote-settings",
    routes: [
      { path: "/fixture", html: '<html><body><div id="root"></div><script type="module" src="/src/main.tsx"></script></body></html>' },
    ],
  })
  url = fixture.url + "?preferences=opencode"
  browser = await chromium.launch({ executablePath: process.env.CODENOMAD_BROWSER_PATH || undefined })
  armFixtureNavigationBudget(browser)
})
after(async () => { await browser?.close() })

async function installHost(page: Page) {
  await page.addInitScript(() => {
    const w = window as any
    w.__name = (value: unknown) => value
    w.__CODENOMAD_RUNTIME_HOST__ = "electron"
    w.__CODENOMAD_WINDOW_CONTEXT__ = "preferences"
    w.request = { section: "opencode" }
    w.EventSource = class extends EventTarget { close() {} }
    w.electronAPI = {
      getPreferencesRequest: async () => w.request,
      acceptPreferencesRequest: (request: unknown) => { w.request = request },
      onPreferencesSection: () => () => {},
      onPreferencesCloseRequested: () => () => {},
      onPreferencesTransitionRequested: () => () => {},
      preferencesReady: async () => {},
      openPreferences: async () => {},
      selectServer: async () => {},
    }
  })
}

async function setupApi(page: Page, options: { withRemote?: boolean; remoteOffline?: boolean } = {}) {
  const requests: { owner: string; path: string; method: string; body: any }[] = []
  const errors: string[] = []
  let remoteOffline = options.remoteOffline ?? false
  const loginState: Record<string, "on" | "off"> = { local: "off", a: "on" }
  const logLevel: Record<string, string> = { local: "INFO", a: "WARN" }
  const updateStatus: Record<string, Record<string, unknown>> = {
    local: {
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
    },
    a: {
      state: "ready",
      serviceState: "restart_available",
      currentVersion: "2.4.2",
      daemonVersion: "2.4.1",
      minimumVersion: "2.4.2",
      recommendedVersion: "2.4.2",
      updateAvailable: false,
      canUpgrade: false,
      canRestart: true,
      canReload: true,
    },
  }

  page.on("pageerror", error => errors.push(error.message))
  await page.route(target => /^\/(?:api|workspaces)\//.test(target.pathname), async route => {
    const request = route.request()
    const parsed = new URL(request.url())
    const match = /^\/api\/backends\/([^/]+)(\/.*)$/.exec(parsed.pathname)
    const owner = match?.[1] ?? "local"
    const path = match?.[2] ?? parsed.pathname
    const method = request.method()
    const body = request.postData() ? JSON.parse(request.postData()!) : undefined
    requests.push({ owner, path, method, body })

    if (owner === "a" && remoteOffline) {
      return route.fulfill({ status: 503, json: { error: "unreachable" } })
    }

    if (path === "/api/meta") {
      return route.fulfill({
        json: {
          serverId: owner === "local" ? "server-local" : "server-a",
          apiContract: 1,
          ...(owner === "local" ? { localRequest: true, serversUsable: true, serversManageable: true, secretEntryAllowed: true } : {}),
        },
        headers: owner !== "local" ? { "X-CodeNomad-Backend-Authority": "a".repeat(43) } : {},
      })
    }

    if (path === "/api/storage/config/ui") {
      return route.fulfill({ json: { settings: { locale: "en", multiBackend: true } } })
    }
    if (path === "/api/storage/state/ui") {
      return route.fulfill({
        json: {
          remoteServers: owner === "local" && options.withRemote !== false
            ? [{ id: "a", name: "Buildbox", baseUrl: "http://buildbox.test", skipTlsVerify: false, createdAt: "", updatedAt: "" }]
            : [],
          opencodeBinaries: [],
        },
      })
    }
    if (path === "/api/storage/config/server") {
      if (method === "PATCH" && body?.logLevel) {
        logLevel[owner] = body.logLevel
      }
      return route.fulfill({
        json: {
          logLevel: logLevel[owner],
          opencodeBinary: body?.opencodeBinary ?? "opencode2",
        },
      })
    }
    if (path === "/api/storage/binaries/validate") {
      return route.fulfill({ json: { valid: true, version: owner === "a" ? "2.4.2-remote" : "2.4.2" } })
    }
    if (path === "/api/opencode/update") {
      return route.fulfill({ json: updateStatus[owner] })
    }
    if (path === "/api/opencode/service") {
      updateStatus[owner] = { ...updateStatus[owner], daemonVersion: "2.4.2", serviceState: "ready" }
      return route.fulfill({ json: updateStatus[owner] })
    }
    if (path === "/api/opencode/login-start") {
      if (method === "POST") {
        loginState[owner] = body?.enabled ? "on" : "off"
      }
      return route.fulfill({ json: { state: loginState[owner] } })
    }
    return route.fulfill({ json: {} })
  })

  return {
    requests,
    errors,
    setRemoteOffline: (value: boolean) => { remoteOffline = value },
  }
}

test("hides server selector when no remote servers are configured", async () => {
  const page = await browser.newPage({ viewport: { width: 920, height: 760 } })
  const f = await setupApi(page, { withRemote: false })
  await installHost(page)
  try {
    await page.goto(url)
    await page.getByText("OpenCode is connected.", { exact: true }).waitFor()
    assert.equal(await page.locator('button[aria-label="Server"]').count(), 0)
    assert.equal(await page.getByRole("button", { name: "View OpenCode logs", exact: true }).count(), 1)
    assert.deepEqual(f.errors, [])
  } finally {
    await page.close()
  }
})

test("manages a remote backend's OpenCode runtime and login-start on explicit selection while keeping host-only controls local", async () => {
  const page = await browser.newPage({ viewport: { width: 920, height: 800 } })
  const f = await setupApi(page, { withRemote: true })
  await installHost(page)
  try {
    await page.goto(url)
    await page.getByText("OpenCode is connected.", { exact: true }).waitFor()
    const serverTrigger = page.locator('button[aria-label="Server"]')
    await serverTrigger.waitFor()
    assert.equal(f.requests.some(req => req.owner === "a"), false, "observing saved servers never probes them")
    assert.equal(await page.getByText("OpenCode Binary", { exact: true }).count(), 1)
    assert.equal(await page.locator('button[aria-label="OpenCode Log Level"]').count(), 1)
    assert.equal(await page.getByRole("button", { name: "View OpenCode logs", exact: true }).count(), 1)

    await serverTrigger.click()
    await page.getByRole("option", { name: "Buildbox", exact: true }).click()

    // Remote OpenCode shows its own daemon version (2.4.1) and hides host-only cards.
    await page.getByText("2.4.1", { exact: true }).waitFor()
    assert.equal(await page.getByText("OpenCode Binary", { exact: true }).count(), 0)
    assert.equal(await page.locator('button[aria-label="OpenCode Log Level"]').count(), 0)
    assert.equal(await page.getByRole("button", { name: "View OpenCode logs", exact: true }).count(), 0)

    const beforeActions = f.requests.length
    await page.getByRole("button", { name: "Check status and updates", exact: true }).click()
    await page.getByRole("button", { name: "Restart shared service", exact: true }).click()
    await page.getByText("2.4.1", { exact: true }).waitFor({ state: "hidden" })

    const loginSwitch = page.getByRole("switch", { name: "Launch at startup", exact: true })
    await page.waitForFunction(() => !(document.querySelector("#opencode-login-start input[role=switch]") as HTMLInputElement)?.disabled)
    assert.equal(await loginSwitch.isChecked(), true)
    await loginSwitch.click()
    await page.waitForFunction(() => !(document.querySelector("#opencode-login-start input[role=switch]") as HTMLInputElement)?.checked)

    const afterActions = f.requests.slice(beforeActions)
    assert.ok(afterActions.some(req => req.owner === "a" && req.method === "GET" && req.path === "/api/opencode/update"))
    assert.ok(afterActions.some(req => req.owner === "a" && req.method === "POST" && req.path === "/api/opencode/service" && req.body?.restart === true))
    assert.ok(afterActions.some(req => req.owner === "a" && req.method === "POST" && req.path === "/api/opencode/login-start" && req.body?.enabled === false))
    assert.equal(afterActions.some(req => req.owner === "local" && req.path.startsWith("/api/opencode/")), false, "remote actions never mutate local backend")

    // Switching back to This computer restores the host-only controls cleanly.
    await serverTrigger.click()
    await page.getByRole("option", { name: "This computer", exact: true }).click()
    await page.getByRole("button", { name: "View OpenCode logs", exact: true }).waitFor()
    assert.equal(await page.getByText("OpenCode Binary", { exact: true }).count(), 1)
    assert.equal(await page.locator('button[aria-label="OpenCode Log Level"]').count(), 1)
    assert.deepEqual(f.errors, [])
  } finally {
    await page.close()
  }
})

test("shows an actionable unavailable state for an offline remote server and recovers on retry", async () => {
  const page = await browser.newPage({ viewport: { width: 920, height: 760 } })
  const f = await setupApi(page, { withRemote: true, remoteOffline: true })
  await installHost(page)
  try {
    await page.goto(url)
    await page.getByText("OpenCode is connected.", { exact: true }).waitFor()

    await page.locator('button[aria-label="Server"]').click()
    await page.getByRole("option", { name: "Buildbox", exact: true }).click()

    await page.getByText("Server unavailable", { exact: true }).waitFor()
    const retry = page.getByRole("button", { name: "Try again", exact: true })
    await retry.waitFor()

    f.setRemoteOffline(false)
    await retry.click()
    await page.getByText("2.4.1", { exact: true }).waitFor()
    assert.deepEqual(f.errors, [])
  } finally {
    await page.close()
  }
})
