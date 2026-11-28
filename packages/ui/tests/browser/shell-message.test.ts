import assert from "node:assert/strict"
import { after, before, test } from "node:test"
import { borrowFixture } from "./fixture-borrow"
import { chromium, type Browser, type Page } from "playwright"
import { armFixtureNavigationBudget } from "./fixture-navigation-budget"

let browser: Browser, url: string
before(async () => {
  const fixture = await borrowFixture({
      name: "shell-message",
      routes: [
        { path: "/fixture", html: "<html><body><div id=\"root\"></div><script type=\"module\" src=\"/tests/browser/fixtures/shell-message.tsx\"></script></body></html>" },
      ],
    })
  url = fixture.url
  browser = await chromium.launch({ executablePath: process.env.CODENOMAD_BROWSER_PATH || undefined })
  armFixtureNavigationBudget(browser)
})
after(async () => { await browser?.close() })

async function withFixture(run: (page: Page) => Promise<void>) {
  const context = await browser.newContext({ viewport: { width: 1100, height: 900 }, locale: "en-US",
    hasTouch: false, isMobile: false, permissions: ["clipboard-read", "clipboard-write"] })
  const page = await context.newPage()
  page.setDefaultTimeout(10_000)
  const errors: string[] = []
  page.on("pageerror", error => errors.push(error.stack ?? error.message))
  await page.route("**/api/**", route => route.fulfill({
    json: new URL(route.request().url()).pathname.endsWith("/permission-receipts") ? { receipts: [] } : {},
  }))
  try {
    await page.goto(`${url}`, { waitUntil: "domcontentloaded", timeout: 90_000 })
    await page.waitForFunction(() => Boolean((window as any).fixture))
    await run(page)
    assert.deepEqual(errors, [])
  } catch (error) {
    console.error("Shell message fixture failure", errors, (await page.locator("main").allTextContents()).join("").slice(0, 2000))
    throw error
  } finally { await context.close() }
}

test("a shell message renders its command and output in the transcript", () => withFixture(async page => {
  const transcript = page.locator("main")
  await transcript.getByText("echo SHELL_MODE_FIXTURE_OK").waitFor()
  await transcript.getByText("SHELL_MODE_FIXTURE_OK").first().waitFor()
}))

test("a running shell message shows its command with a running status", () => withFixture(async page => {
  const transcript = page.locator("main")
  await transcript.getByText("sleep 30").waitFor()
  await transcript.locator('.tool-call-message, .tool-call').first().waitFor()
  const running = page.locator('[data-part-id="shell-running"], [data-part-id*="shell-running"]')
  await running.getByText("Running", { exact: true }).waitFor()
}))

test("a failed shell message keeps its output and exit status", () => withFixture(async page => {
  const transcript = page.locator("main")
  await transcript.getByText("grep missing-word /fixture/notes.txt").waitFor()
  await transcript.getByText("grep: /fixture/notes.txt: No such file or directory").waitFor()
  await transcript.getByText("Command exited with code 2").waitFor()
}))
