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

async function withFixture(scenario: string, run: (page: Page) => Promise<void>) {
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
    await page.goto(`${url}?scenario=${scenario}`, { waitUntil: "domcontentloaded", timeout: 90_000 })
    await page.waitForFunction(() => Boolean((window as any).fixture))
    await run(page)
    assert.deepEqual(errors, [])
  } catch (error) {
    console.error("Shell message fixture failure", scenario, errors, (await page.locator("main").allTextContents()).join("").slice(0, 2000))
    throw error
  } finally { await context.close() }
}

test("a shell message renders its command and output in the transcript", () => withFixture("default", async page => {
  const transcript = page.locator("main")
  await transcript.getByText("echo SHELL_MODE_FIXTURE_OK").waitFor()
  await transcript.getByText("SHELL_MODE_FIXTURE_OK").first().waitFor()
}))

test("a shell message block is addressable for timeline clicks, search jumps and scroll tracking", () => withFixture("default", async page => {
  for (const partId of ["shell-success", "shell-running", "shell-failed"]) {
    const block = page.locator(`.tool-call-message[data-part-id="${partId}"]`)
    await block.waitFor()
    assert.equal(await block.count(), 1)
    assert.ok((await block.boundingBox())?.height, `${partId} block must occupy layout`)
  }
  const command = page.locator('.tool-call-message[data-part-id="shell-success"]')
  await command.getByText("echo SHELL_MODE_FIXTURE_OK").waitFor()
}))

test("a running shell message shows its command with a running status", () => withFixture("default", async page => {
  const transcript = page.locator("main")
  await transcript.getByText("sleep 30").waitFor()
  await transcript.locator('[data-part-id="shell-running"]').getByText("Running", { exact: true }).waitFor()
}))

test("a failed shell message keeps its output and exit status", () => withFixture("default", async page => {
  const transcript = page.locator("main")
  await transcript.getByText("grep missing-word /fixture/notes.txt").waitFor()
  await transcript.getByText("grep: /fixture/notes.txt: No such file or directory").waitFor()
  await transcript.getByText("Command exited with code 2").waitFor()
}))

test("user shell messages stay visible when agent shell tools are hidden by the Nothing preset", () => withFixture("hidden-tools", async page => {
  // The agent's bash tool call disappears with the Nothing preset…
  await page.locator('.tool-call-message[data-part-id="shell-success"]').waitFor()
  assert.equal(await page.locator('[data-part-id="agent-shell-tool"]').count(), 0)
  assert.equal(await page.locator("main").getByText("git status --short").count(), 0)
  // …while every user-run shell message keeps a visible, expandable card.
  for (const partId of ["shell-success", "shell-running", "shell-failed"]) {
    const card = page.locator(`.tool-call-message[data-part-id="${partId}"]`)
    await card.waitFor()
    assert.ok((await card.boundingBox())?.height, `${partId} card must stay visible`)
  }
  await page.locator('.tool-call-message[data-part-id="shell-success"] .tool-call-header-toggle').click()
  await page.locator('.tool-call-message[data-part-id="shell-success"]').getByText("echo SHELL_MODE_FIXTURE_OK").waitFor()
}))
