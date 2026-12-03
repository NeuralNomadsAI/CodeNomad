import assert from "node:assert/strict"
import { after, before, test } from "node:test"
import { chromium, type Browser, type Page } from "playwright"
import { borrowFixture } from "./fixture-borrow"
import { armFixtureNavigationBudget } from "./fixture-navigation-budget"
import { OFFLINE_FRAME_PERMISSIONS } from "../../src/lib/offline-html-frame"
import { PREVIEW_HARNESS_CSP } from "../../src/lib/workspace-html-preview-document"
import path from "node:path"
import { fileURLToPath } from "node:url"

let browser: Browser, url: string
before(async () => {
  const fixture = await borrowFixture({ name: "workspace-html", routes: [{ path: "/fixture", html:
    '<html><meta name="viewport" content="width=device-width, initial-scale=1"><body><div id="root"></div><script type="module" src="/tests/browser/fixtures/workspace-html.tsx"></script></body></html>' }] })
  url = fixture.url
  browser = await chromium.launch({ executablePath: process.env.CODENOMAD_BROWSER_PATH || undefined })
  armFixtureNavigationBudget(browser)
})
after(async () => { await browser?.close() })
async function open() {
  const page = await browser.newPage({ viewport: { width: 1100, height: 900 } })
  page.setDefaultTimeout(20_000)
  const errors: string[] = [], requests: string[] = [], responses: string[] = []
  const failed: { url: string, error: string }[] = []
  page.on("pageerror", error => errors.push(error.message))
  page.on("request", request => requests.push(request.url()))
  page.on("requestfailed", request => failed.push({ url: request.url(), error: request.failure()?.errorText ?? "" }))
  page.on("response", response => responses.push(response.url()))
  const monacoPublic = fileURLToPath(new URL("../../src/renderer/public", import.meta.url))
  await page.context().route(new RegExp("^[^?#]*//[^/]+/monaco(/vs/|\\.worker\\.js)"), route =>
    route.fulfill({ path: path.join(monacoPublic, decodeURIComponent(new URL(route.request().url()).pathname)) }))
  await page.route("**/api/**", route => route.fulfill({ json: {} }))
  await page.goto(url)
  await page.waitForFunction(() => Boolean((window as any).fixture), undefined, { timeout: 60_000 })
  return { page, errors, requests, responses, failed }
}
// The sealed outer frame carries the harness; the sandboxed preview document lives in its nested iframe.
const outer = (page: Page) => page.locator(".workspace-html-frame")
const preview = (page: Page) => page.frameLocator(".workspace-html-frame").frameLocator("iframe")
const inner = (page: Page) => page.frames().find(frame => frame.parentFrame()?.url() === "about:srcdoc")!
const openFile = (page: Page, value: string, name = "report.html") => page.evaluate(([value, name]) => (window as any).fixture.file(value, name), [value, name] as const)
const showSource = (page: Page) => page.getByRole("button", { name: "Show source", exact: true }).click()
const showPreview = (page: Page) => page.getByRole("button", { name: "Preview HTML", exact: true }).click()

test("html files open rendered in a sealed frame and keep the editable source switch", async () => {
  const { page, errors } = await open()
  try {
    await openFile(page, `<h1 id="title">Report</h1><script>document.body.dataset.ran = "yes"</script>`)
    await preview(page).locator("#title").waitFor()
    assert.equal(await outer(page).getAttribute("sandbox"), "allow-scripts")
    assert.equal(await outer(page).getAttribute("title"), "report.html")
    assert.equal(await outer(page).getAttribute("referrerpolicy"), "no-referrer")
    assert.equal(await outer(page).getAttribute("allow"), OFFLINE_FRAME_PERMISSIONS)
    const srcdoc = await outer(page).getAttribute("srcdoc")
    assert.ok(srcdoc!.startsWith(`<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${PREVIEW_HARNESS_CSP}">`), "srcdoc starts with the harness prefix")
    assert.equal(srcdoc!.includes("frame-src 'none'"), true)
    assert.equal(await preview(page).locator("body").getAttribute("data-ran"), "yes")
    await showSource(page)
    await page.locator(".monaco-editor").waitFor()
    assert.equal(await outer(page).count(), 0)
    await showPreview(page)
    await preview(page).locator("#title").waitFor()
    assert.equal(await page.evaluate(() => (window as any).fixture.reads()), 1)
    await openFile(page, "<p>h</p>", "page.HTM")
    await preview(page).locator("p").filter({ hasText: "h" }).waitFor()
    assert.deepEqual(errors, [])
  } finally { await page.close() }
})

test("page code is opaque, offline and cannot reach the app", async () => {
  const { page, errors, responses, failed } = await open()
  let routed = 0
  try {
    await page.route("https://html-exfil.invalid/**", async route => { routed++; await route.abort() })
    await openFile(page, `<div id="probe"></div><script>
(async () => {
  const report = {}
  const check = (key, fn) => { try { report[key] = String(fn()) } catch { report[key] = "blocked" } }
  check("parent", () => window.parent.document)
  check("storage", () => window.localStorage)
  check("cookie", () => document.cookie)
  check("origin", () => window.origin)
  check("eval", () => eval("1"))
  try { await fetch("https://html-exfil.invalid/fetch-probe"); report.fetch = "fetched" } catch { report.fetch = "blocked" }
  document.getElementById("probe").textContent = JSON.stringify(report)
})()
</script>
<script src="https://html-exfil.invalid/app.js"></script>
<img src="https://html-exfil.invalid/img.png">
<link rel="stylesheet" href="https://html-exfil.invalid/style.css">
<script>
const script = document.createElement("script")
script.src = "./app.js"
document.head.appendChild(script)
const image = document.createElement("img")
image.src = "/local.png"
document.body.appendChild(image)
</script>`)
    await preview(page).locator("#probe").filter({ hasText: "origin" }).waitFor()
    assert.deepEqual(JSON.parse((await preview(page).locator("#probe").textContent())!), {
      parent: "blocked", storage: "blocked", cookie: "blocked", origin: "null", eval: "blocked", fetch: "blocked",
    })
    await page.waitForTimeout(300)
    const blocked = failed.filter(entry => entry.error === "csp")
    for (const fragment of ["html-exfil.invalid/app.js", "html-exfil.invalid/img.png", "html-exfil.invalid/style.css", "workspace-html/app.js", "local.png"]) {
      assert.equal(blocked.some(entry => entry.url.includes(fragment)), true, `${fragment} fails with a csp error`)
      assert.equal(responses.some(url => url.includes(fragment)), false, `${fragment} is never served`)
    }
    assert.equal(routed, 0)
    assert.deepEqual(errors, [])
  } finally { await page.close() }
})

test("inline data: images decode in the preview", async () => {
  const { page, errors } = await open()
  const refusals: string[] = []
  page.on("console", message => { if (message.type() === "error" || message.type() === "warning") refusals.push(message.text()) })
  try {
    await openFile(page, `<img id="dot" alt="" src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7">`)
    await preview(page).locator("#dot").waitFor({ state: "attached" })
    const decoded = await inner(page).waitForFunction(() => (document.getElementById("dot") as HTMLImageElement).naturalWidth > 0, undefined, { timeout: 5_000 }).then(() => true, () => false)
    assert.equal(decoded, true, `the inline image never decoded; console: ${refusals.join(" | ")}`)
    assert.deepEqual(errors, [])
  } finally { await page.close() }
})

test("fragment links scroll in place and other links never navigate", async () => {
  const { page, errors, requests, responses } = await open()
  try {
    await openFile(page, `<a id="toc" href="#sec">toc</a><a id="rel" href="/other.html">rel</a><a id="ext" href="https://html-exfil.invalid/x">ext</a><a id="blank" href="/x" target="_blank">blank</a><a id="js" href="javascript:top.pwned=1">js</a><div style="height:3000px"></div><h1 id="sec">sec</h1>`)
    await preview(page).locator("#toc").waitFor()
    const frames = page.frames().length
    await preview(page).locator("#toc").click()
    await inner(page).waitForFunction(() => scrollY > 2000)
    for (const id of ["rel", "ext", "blank", "js"]) await preview(page).locator(`#${id}`).click()
    await page.waitForTimeout(300)
    assert.equal(inner(page).url(), "about:srcdoc")
    assert.equal(page.frames().length, frames)
    assert.equal(requests.some(url => url.includes("/other.html") || url.includes("html-exfil.invalid")), false)
    assert.equal(responses.some(url => url.includes("/other.html") || url.includes("html-exfil.invalid")), false)
    assert.equal(await page.evaluate(() => (window as any).pwned), undefined)
    assert.deepEqual(errors, [])
  } finally { await page.close() }
})

test("a page that navigates itself returns the reader to source without a request", async () => {
  const { page, errors, requests } = await open()
  try {
    await openFile(page, `<p id="stay">stay</p>`)
    await preview(page).locator("#stay").waitFor()
    // A leaving report spoofed from the host page (wrong nonce, own window) must not unmount the frame.
    await page.evaluate(() => window.postMessage({ type: "codenomad-preview:leaving", nonce: "spoofed" }, "*"))
    await page.waitForTimeout(200)
    assert.equal(await outer(page).count(), 1)
    // Each guard alone must hold too: a wrong nonce from inside the preview frame, whose source is a foreign window.
    await inner(page).evaluate(() => top.postMessage({ type: "codenomad-preview:leaving", nonce: "spoofed" }, "*"))
    await page.waitForTimeout(200)
    assert.equal(await outer(page).count(), 1)
    // And the real nonce, read from the attribute-escaped lead inside the harness srcdoc, posted from the app page itself.
    const nonce = /const nonce = &quot;([\w-]+)&quot;/.exec(await outer(page).getAttribute("srcdoc") ?? "")?.[1]
    assert.ok(nonce, "the harness srcdoc carries the render nonce")
    await page.evaluate(nonce => window.postMessage({ type: "codenomad-preview:leaving", nonce }, "*"), nonce)
    await page.waitForTimeout(200)
    assert.equal(await outer(page).count(), 1)
    for (const [html, target] of [
      [`<p id="here">here</p><script>setTimeout(() => { location.href = "/late.html" }, 300)</script>`, "/late.html"],
      [`<head><script>location.href = "/early.html"</script></head><p id="here">here</p>`, "/early.html"],
      [`<meta http-equiv="refresh" content="0;url=/refreshed.html"><p id="here">here</p>`, "/refreshed.html"],
      [`<p id="here">here</p><script>setTimeout(() => location.reload(), 300)</script>`, null],
    ] as const) {
      await openFile(page, html)
      await page.locator(".monaco-editor").waitFor()
      assert.equal(await outer(page).count(), 0)
      if (target) assert.equal(requests.some(url => url.includes(target)), false, `no request for ${target}`)
    }
    assert.deepEqual(errors, [])
  } finally { await page.close() }
})

test("an author policy cannot disable link handling or the leaving report", async () => {
  const { page, errors, requests } = await open()
  try {
    await openFile(page, `<meta http-equiv="Content-Security-Policy" content="script-src https:"><a id="toc" href="#sec">toc</a><div style="height:3000px"></div><h1 id="sec">sec</h1>`)
    await preview(page).locator("#toc").waitFor()
    await preview(page).locator("#toc").click()
    await inner(page).waitForFunction(() => scrollY > 2000)
    await page.waitForTimeout(300)
    assert.equal(await outer(page).count(), 1)
    await openFile(page, `<meta http-equiv="Content-Security-Policy" content="script-src https:"><meta http-equiv="refresh" content="0;url=/refreshed.html"><p id="here">here</p>`)
    await page.locator(".monaco-editor").waitFor()
    assert.equal(await outer(page).count(), 0)
    assert.equal(requests.some(url => url.includes("/refreshed.html")), false)
    assert.deepEqual(errors, [])
  } finally { await page.close() }
})

test("hostile markup cannot leave the preview frame", async () => {
  const { page, errors } = await open()
  try {
    await openFile(page, `"><script>top.pwned=1</script><iframe srcdoc="x"></iframe><p id="inside">ok</p>`)
    await preview(page).locator("#inside").waitFor()
    await page.waitForTimeout(300)
    assert.equal(await outer(page).count(), 1)
    // Every frame beyond the page itself stays a sealed about:srcdoc document; nothing navigates anywhere real.
    assert.deepEqual(page.frames().map(frame => frame.url()).slice(1).filter(frameUrl => frameUrl !== "about:srcdoc"), [])
    assert.equal(await page.evaluate(() => (window as any).pwned), undefined)
    // The sandbox's cross-origin refusal of the hostile property set is the only page error.
    assert.equal(errors.length, 1)
    assert.match(errors[0]!, /Blocked a frame with origin/)
  } finally { await page.close() }
})

test("empty, whitespace and binary HTML keep the reader working", async () => {
  const { page, errors } = await open()
  try {
    for (const value of ["", "   \n"]) {
      await openFile(page, value)
      // An empty document has no visible box; the frame mounts with an attached empty body.
      await preview(page).locator("body").waitFor({ state: "attached" })
      assert.equal(await outer(page).count(), 1)
      assert.equal((await preview(page).locator("body").innerText()).trim(), "")
      await showSource(page)
      await page.locator(".monaco-editor").waitFor()
      await showPreview(page)
      await preview(page).locator("body").waitFor({ state: "attached" })
    }
    await page.evaluate(() => (window as any).fixture.binary())
    await page.getByText("Preview unavailable for this binary file.", { exact: true }).waitFor()
    assert.equal(await outer(page).count(), 0)
    assert.equal(await page.locator(".monaco-editor").count(), 0)
    assert.equal(await page.getByRole("button", { name: "Show source", exact: true }).count(), 0)
    assert.deepEqual(errors, [])
  } finally { await page.close() }
})

test("source edits reach the preview, Save writes, and a disk refresh re-renders", async () => {
  const { page, errors } = await open()
  try {
    await openFile(page, `<h1 id="title">Report</h1>`)
    await preview(page).locator("#title").waitFor()
    await showSource(page)
    await page.locator(".monaco-editor").waitFor()
    await page.locator(".workspace-file-view .view-lines").click({ position: { x: 8, y: 8 } })
    await page.keyboard.press("Control+End")
    await page.keyboard.type(`<p id="draft">Draft</p>`)
    await showPreview(page)
    await preview(page).locator("#draft").waitFor()
    await showSource(page)
    await page.locator(".monaco-editor").waitFor()
    await page.getByRole("button", { name: /^Save/ }).click()
    await page.waitForFunction(() => (window as any).fixture.writes().at(-1)?.includes(`id="draft"`) === true, undefined, { polling: 250 })
    await showPreview(page)
    await preview(page).locator("body").waitFor()
    const before = await page.evaluate(() => (window as any).fixture.reads())
    await page.evaluate(() => {
      (window as any).fixture.setFile(`<p id="fresh">fresh</p>`)
      ;(window as any).fixture.invalidate()
    })
    await preview(page).locator("#fresh").waitFor()
    assert.ok((await page.evaluate(() => (window as any).fixture.reads())) > before, "the invalidation rereads the file")
    assert.deepEqual(errors, [])
  } finally { await page.close() }
})

test("the page paints its own canvas", async () => {
  const { page, errors } = await open()
  try {
    await page.emulateMedia({ colorScheme: "dark" })
    await openFile(page, `<p id="plain">plain</p>`)
    await preview(page).locator("#plain").waitFor()
    assert.equal(await inner(page).evaluate(() => getComputedStyle(document.documentElement).backgroundColor), "rgb(255, 255, 255)")
    await openFile(page, `<meta name="color-scheme" content="dark light"><p id="dark">dark</p>`)
    await preview(page).locator("#dark").waitFor()
    assert.notEqual(await inner(page).evaluate(() => getComputedStyle(document.documentElement).backgroundColor), "rgb(255, 255, 255)")
    assert.notEqual(await outer(page).evaluate(element => getComputedStyle(element).backgroundColor), "rgba(0, 0, 0, 0)")
    assert.deepEqual(errors, [])
  } finally { await page.close() }
})
