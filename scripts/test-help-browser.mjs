import assert from "node:assert/strict"
import { before, after, test } from "node:test"
import { createServer } from "node:http"
import { mkdtemp, mkdir, readFile, rm, stat } from "node:fs/promises"
import { tmpdir } from "node:os"
import { extname, join, relative, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import { chromium } from "playwright"
import { buildHelp, TRANSLATION_PROBLEMS } from "./build-help.mjs"

const root = fileURLToPath(new URL("../", import.meta.url))
const args = process.argv.slice(2)
const contentIndex = args.indexOf("--content")
const content = contentIndex === -1 ? resolve(root, "docs/help") : resolve(args[contentIndex + 1])
if (contentIndex !== -1) args.splice(contentIndex, 2)
assert.deepEqual(args, [], "only --content <source-directory> is supported")
const screenshotRoot = join(tmpdir(), "codenomad-help")
let output, server, browser, base, site, screenshots

before(async () => {
  const temporaryRoot = process.platform === "win32" ? join(tmpdir(), "opencode") : tmpdir()
  await mkdir(temporaryRoot, { recursive: true })
  output = await mkdtemp(join(temporaryRoot, "codenomad-help-browser-"))
  await mkdir(screenshotRoot, { recursive: true })
  screenshots = await mkdtemp(join(screenshotRoot, "captures-"))
  const release = JSON.parse(await readFile(resolve(root, "scripts/fixtures/help-release.json"), "utf8"))
  const built = await buildHelp({ content, output, release })
  assert.deepEqual(built.problems.filter((problem) => !TRANSLATION_PROBLEMS.has(problem.kind)), [])
  site = built.site
  const types = { ".md": "text/markdown; charset=utf-8", ".html": "text/html; charset=utf-8", ".css": "text/css; charset=utf-8", ".js": "text/javascript; charset=utf-8", ".json": "application/json", ".png": "image/png", ".svg": "image/svg+xml", ".jpg": "image/jpeg", ".webp": "image/webp", ".mp4": "video/mp4" }
  server = createServer(async (req, res) => {
    try {
      const url = new URL(req.url, "http://localhost")
      if (!url.pathname.startsWith("/CodeNomad/")) throw new Error("not a project-site path")
      let file = resolve(output, decodeURIComponent(url.pathname.slice("/CodeNomad/".length)))
      if (relative(output, file).startsWith("..")) throw new Error("not a help path")
      if ((await stat(file)).isDirectory()) file = join(file, "index.html")
      res.setHeader("Content-Type", types[extname(file)] ?? "application/octet-stream")
      res.end(await readFile(file))
    } catch {
      res.writeHead(404).end()
    }
  })
  await new Promise((ready) => server.listen(0, "127.0.0.1", ready))
  base = `http://127.0.0.1:${server.address().port}/CodeNomad/`
  browser = await chromium.launch({ executablePath: process.env.CODENOMAD_BROWSER_PATH || undefined })
})
after(async () => {
  try { await browser?.close() } finally {
    if (server) await new Promise((done) => server.close(done))
    if (output) await rm(output, { recursive: true, force: true })
  }
})

for (const locale of ["en", "he", "ne", "ja", "zh-Hans"]) for (const colorScheme of ["light", "dark"]) for (const [size, viewport] of [
  ["desktop", { width: 1440, height: 1000 }], ["intermediate", { width: 1024, height: 900 }], ["narrow", { width: 800, height: 900 }], ["mobile", { width: 390, height: 844 }],
]) test(`${locale}: ${size} ${colorScheme} chrome, navigation and keyboard access`, async (ctx) => {
  // Navigation can abort the tour download. Its playback has a dedicated test below.
  const page = await browser.newPage({ viewport, colorScheme, reducedMotion: "reduce" })
  const errors = [], failedRequests = [], remoteRequests = []
  page.on("pageerror", (error) => errors.push(error.message))
  page.on("requestfailed", (request) => failedRequests.push(request.url()))
  page.on("request", (request) => { if (!request.url().startsWith(base)) remoteRequests.push(request.url()) })
  try {
    await page.goto(`${base}${locale}/`)
    await page.evaluate(() => document.fonts.ready)
    assert.equal(await page.locator("html").getAttribute("dir"), locale === "he" ? "rtl" : "ltr")
    assert.equal(await page.locator(".sidebar a[aria-current=page]").first().getAttribute("href"), "index.html")
    assert.ok(await page.locator("article h1").isVisible())
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true, "no page-wide horizontal overflow")
    assert.ok(await page.locator(".footer-links a[href='sponsor.html']").isVisible())
    assert.deepEqual(await page.locator(".header-inner a:visible, .header-tools > :visible").evaluateAll((elements) => elements.filter((element) => {
      const box = element.getBoundingClientRect()
      return box.left < 0 || box.right > document.documentElement.clientWidth
    }).map((element) => element.textContent)), [], "every header item stays inside the viewport")
    assert.equal(await page.locator(".brand").evaluate((element) => getComputedStyle(element).borderRadius), "0px")
    if (size === "mobile") {
      assert.equal(await page.locator('.topics').getAttribute('open'), null)
      assert.equal(await page.locator('.outline details').getAttribute('open'), null)
      assert.ok(await page.locator('pre').evaluateAll((elements) => elements.every(element => getComputedStyle(element).overflowX === 'auto')), 'code blocks allow local horizontal scrolling')
      for (const selector of ['#help-query', '.search-controls button']) assert.ok((await page.locator(selector).boundingBox()).height >= 44)
    }
    assert.ok(await page.locator(size === 'desktop' ? '.outline-wide' : '.outline summary').isVisible(), 'outline remains available at every width')
    if (size !== 'mobile') assert.ok(await page.locator('.topics-wide a').first().isVisible(), 'desktop navigation is expanded without JavaScript')
    const sidebar = await page.locator(".sidebar").boundingBox(), main = await page.locator("main").boundingBox()
    if (size === "desktop") assert.ok(locale === "he" ? sidebar.x > main.x : sidebar.x < main.x, "sidebar mirrors in RTL")
    const path = join(screenshots, `${locale}-${size}-${colorScheme}.png`)
    await page.screenshot({ path, fullPage: true })
    ctx.diagnostic(path)
    await page.keyboard.press("Tab")
    assert.equal(await page.locator(":focus").getAttribute("class"), "skip-link")
    await page.keyboard.press("Enter")
    assert.equal(await page.locator(":focus").getAttribute("id"), "content")
    await page.locator('.brand').focus()
    await page.keyboard.press('Control+k')
    assert.equal(await page.locator(':focus').getAttribute('id'), 'help-query')
    for (const selector of ['#help-query', '.search-controls button']) {
      const indicator = await page.locator(selector).evaluate(element => {
        const style = getComputedStyle(element)
        return { visible: element.matches(':focus-visible'), width: style.outlineWidth, style: style.outlineStyle, offset: style.outlineOffset, color: style.outlineColor }
      })
      assert.equal(indicator.visible, true)
      assert.equal(indicator.width, '2px')
      assert.equal(indicator.style, 'solid')
      assert.equal(indicator.offset, '-3px', 'search focus stays inside the control, away from labels and neighbours')
      assert.notEqual(indicator.color, 'rgba(0, 0, 0, 0)')
      if (selector === '#help-query') await page.keyboard.press('Tab')
    }
    await page.keyboard.press('Shift+Tab')
    const term = (await page.locator('article h2').first().innerText()).slice(0, 3)
    await page.locator('#help-query').fill(term)
    const queryBox = await page.locator('#help-query').boundingBox()
    await page.mouse.click(queryBox.x + queryBox.width - 10, queryBox.y + queryBox.height / 2)
    assert.equal(await page.locator('#help-query').inputValue(), term, 'the native right-edge cancel affordance must not clear the query')
    await page.locator('#help-results a').first().waitFor()
    assert.ok((await page.locator('#help-results a').count()) > 0, 'substring search supports non-Latin languages')
    await page.keyboard.press('ArrowUp')
    assert.equal(await page.locator('#help-results a[data-selected]').getAttribute('href'), await page.locator('#help-results a').last().getAttribute('href'), 'Up starts at the final result')
    await page.keyboard.press('ArrowDown')
    assert.equal(await page.locator('#help-results a[data-selected]').count(), 1)
    const searchPath = join(screenshots, `${locale}-${size}-${colorScheme}-search.png`)
    await page.screenshot({ path: searchPath, fullPage: true })
    assert.equal(await page.locator('#help-query').evaluate((element) => {
      const event = new KeyboardEvent('keydown', { key: 'ArrowDown', isComposing: true, bubbles: true, cancelable: true })
      element.dispatchEvent(event); return event.defaultPrevented
    }), false, 'composition is not intercepted')
    assert.equal(await page.evaluate(() => {
      const event = new KeyboardEvent('keydown', { key: 'f', ctrlKey: true, bubbles: true, cancelable: true })
      document.dispatchEvent(event); return event.defaultPrevented
    }), false, 'browser find is unchanged')
    await page.keyboard.press('Escape')
    assert.equal(await page.locator(':focus').getAttribute('class'), 'brand')
    assert.equal(await page.locator('.search-results').isVisible(), false)
    await page.keyboard.press('Control+k')
    await page.locator('#help-query').fill('zzzz$&')
    assert.equal(await page.locator('#help-results a').count(), 0)
    assert.ok((await page.locator('.search-status').innerText()).includes('zzzz$&'))
    await page.screenshot({ path: join(screenshots, `${locale}-${size}-${colorScheme}-no-results.png`), fullPage: true })
    await page.locator('.search-controls button').click()
    assert.equal(await page.locator('#help-query').inputValue(), '')
    await page.locator('#help-query').fill(term)
    await page.locator('#help-results a').first().waitFor()
    const target = await page.locator('#help-results a').first().getAttribute('href')
    await page.keyboard.press('ArrowDown')
    await page.keyboard.press('Enter')
    await page.waitForURL(`${base}${locale}/${target}`)
    await page.goto(`${base}${locale}/`)
    await page.keyboard.press('Escape')
    await page.locator(".language-menu summary").click()
    assert.equal(await page.locator(".language-menu a").count(), site.locales.length)
    await page.locator('.language-menu a[hreflang="fr"]').click()
    assert.equal(page.url(), `${base}fr/index.html`)
    assert.equal(await page.locator("html").getAttribute("lang"), "fr")
    assert.deepEqual(errors, [])
    assert.deepEqual(failedRequests, [])
    assert.deepEqual(remoteRequests, [], "no third-party runtime requests")
  } finally { await page.close() }
})

for (const locale of ["en", "fr", "de", "es", "he", "ja", "ne", "ru", "tr", "zh-Hans"]) test(`${locale}: every article fits its width`, async (ctx) => {
  const page = await browser.newPage({ colorScheme: "light" })
  try {
    let wideTables = 0
    for (const width of locale === "en" ? [390, 1440] : [390]) {
      await page.setViewportSize({ width, height: 900 })
      for (const slug of site.sections.flatMap(section => section.pages)) {
        await page.goto(`${base}${locale}/${slug}.html`)
        assert.equal(await page.locator("article h1").count(), 1, slug)
        assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), `${slug} overflows at ${width}px`)
        if (width === 390) wideTables += await page.locator('.table-scroll').evaluateAll((elements) => elements.filter((element) => element.scrollWidth > element.clientWidth).length)
        // Table columns keep whole words: a word outside code never spans two lines. Chinese and Japanese wrap anywhere.
        if (locale === "ja" || locale === "zh-Hans") continue
        const splitWords = await page.evaluate(() => {
          const split = []
          for (const cell of document.querySelectorAll("article th, article td")) {
            const walker = document.createTreeWalker(cell, NodeFilter.SHOW_TEXT)
            for (let node = walker.nextNode(); node; node = walker.nextNode()) {
              if (node.parentElement.closest("code")) continue
              for (const match of node.data.matchAll(/[\p{L}\p{N}]+/gu)) {
                const range = document.createRange()
                range.setStart(node, match.index)
                range.setEnd(node, match.index + match[0].length)
                if (new Set([...range.getClientRects()].map(rect => Math.round(rect.top))).size > 1) split.push(match[0])
              }
            }
          }
          return split
        })
        assert.deepEqual(splitWords, [], `${slug} splits table words at ${width}px`)
        if (locale !== "en") continue
        if (slug === "server" && width === 390 || slug === "missions" && width === 1440) {
          const path = join(screenshots, `${slug}-${width}.png`)
          await page.screenshot({ path, fullPage: true })
          ctx.diagnostic(path)
        }
      }
    }
    assert.ok(wideTables > 0, 'wide tables scroll locally')
  } finally { await page.close() }
})

test("root redirects to browser language with regional Chinese and legacy Hebrew matching", async () => {
  for (const [language, expected] of [["fr-CA", "fr"], ["zh-TW", "zh-Hans"], ["iw-IL", "he"]]) {
    const context = await browser.newContext()
    await context.addInitScript(`Object.defineProperty(navigator, "languages", { value: [${JSON.stringify(language)}] })`)
    try {
      const page = await context.newPage()
      await page.goto(base)
      await page.waitForURL(`${base}home/${expected}.html`)
      assert.equal(await page.locator("html").getAttribute("lang"), expected)
      await page.locator(".language-menu summary").click()
      await page.locator('a[hreflang="en"]').click()
      await page.goto(base)
      assert.equal(await page.locator("html").getAttribute("lang"), "en", "explicit language choice survives a return to the site")
    } finally { await context.close() }
  }
})

test("English is reachable even when storage is disabled and the browser prefers French", async () => {
  const page = await browser.newPage({ locale: "fr-CA" })
  try {
    await page.addInitScript(() => Object.defineProperty(window, "localStorage", { get() { throw new Error("storage disabled") } }))
    await page.goto(`${base}#missions`)
    await page.waitForURL(`${base}home/fr.html#missions`)
    await page.locator(".language-menu summary").click()
    await page.locator('a[hreflang="en"]').click()
    assert.equal(await page.locator("html").getAttribute("lang"), "en")
  } finally { await page.close() }
})

test("the selected topic stays in view and the outline follows jumps in either direction", async () => {
  const page = await browser.newPage({ viewport: { width: 1440, height: 800 } })
  try {
    await page.goto(`${base}en/server.html`)
    const current = await page.locator(".topics-wide [aria-current]").boundingBox()
    assert.ok(current.y >= 0 && current.y + current.height <= 800)
    for (const index of [2, 0]) {
      const link = page.locator(".outline-wide a").nth(index)
      await link.click()
      await page.locator('.outline-wide a[aria-current="location"]').and(link).waitFor({ timeout: 2000 })
    }
  } finally { await page.close() }
})

test("root language links and page navigation work without JavaScript", async (ctx) => {
  const context = await browser.newContext({ javaScriptEnabled: false, viewport: { width: 390, height: 844 } })
  try {
    const page = await context.newPage()
    await page.goto(base)
    assert.equal(await page.locator(".language-menu a").count(), site.locales.length)
    assert.ok(await page.locator("main h1").isVisible())
    assert.ok(await page.locator(".cap-tabs").isHidden())
    assert.equal(await page.locator(".showcase a:visible").getAttribute("href"), "assets/home/workspace-mobile.webp")
    assert.equal(await page.locator("[data-download]").first().getAttribute("href"), "en/download.html")
    const path = join(screenshots, "home-mobile.png")
    await page.screenshot({ path, fullPage: true })
    ctx.diagnostic(path)
    await page.locator(".language-menu summary").click()
    await page.locator('a[hreflang="he"]').click()
    assert.equal(page.url(), `${base}home/he.html`)
    await page.locator('main a[href="../he/index.html"]').first().click()
    assert.equal(page.url(), `${base}he/index.html`)
    assert.ok(await page.locator("article h1").isVisible())
    assert.equal(await page.locator('.help-search').isVisible(), false)
    await page.locator(".language-menu summary").click()
    await page.locator('.language-menu a[hreflang="en"]').click()
    assert.equal(page.url(), `${base}en/index.html`)
  } finally { await context.close() }
})

test("the product page keeps the four previews, the video and the theme usable in each language", async () => {
  for (const locale of site.locales) {
    const page = await browser.newPage({ locale: "en", colorScheme: "light" })
    const errors = []
    page.on("pageerror", error => errors.push(error.message))
    page.on("request", request => { if (!request.url().startsWith(base)) errors.push(request.url()) })
    try {
      await page.goto(base + (locale === "en" ? "" : `home/${locale}.html`))
      await page.evaluate(() => document.fonts.ready)
      const tab = page.locator('[role="tab"][aria-selected="true"]')
      for (const width of [1440, 800, 390]) {
        await page.setViewportSize({ width, height: 900 })
        for (const name of ["workspaces", "missions", "phone", "direct"]) {
          assert.equal(await tab.getAttribute("id"), `tab-${name}`)
          assert.ok(await page.locator(`#panel-${name}`).isVisible())
          assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), `${locale}, ${width}, ${name}`)
          const shots = page.locator(`#panel-${name} img:visible`)
          assert.equal(await shots.count(), ["phone", "direct"].includes(name) ? 2 : 1, `${locale}, ${width}, ${name}`)
          await shots.evaluateAll(images => Promise.all(images.map(image => image.decode())))
          await tab.press(locale === "he" ? "ArrowLeft" : "ArrowRight")
        }
        const box = await page.locator('video').boundingBox()
        assert.ok(Math.abs(box.width / box.height - 16 / 9) < 0.02)
      }
      if (locale === "en") {
        await page.locator("video").evaluate(video => video.play())
        await page.waitForFunction(() => document.querySelector("video").currentTime > 0.1)
      }
      await page.locator(".theme-toggle").click()
      await page.locator('main a[href$="/index.html"]').first().click()
      assert.equal(await page.locator("html").getAttribute("data-theme"), "dark")
      assert.equal(await page.locator("html").getAttribute("lang"), locale)
      assert.deepEqual(errors, [])
    } finally { await page.close() }
  }
})

test("home download links offer suitable release files or the localized download page", async () => {
  const { assets } = JSON.parse(await readFile(resolve(root, "scripts/fixtures/help-release.json"), "utf8"))
  for (const [platform, arch, id] of [
    ["Windows", "Win32", "rune-windows-x64"], ["Linux", "Linux x86_64", "rune-linux-x64"],
    ["Linux", "Linux aarch64"], ["macOS", "MacIntel"], ["iOS", "iPhone"], ["Android", "Linux armv8l"],
  ]) {
    const page = await browser.newPage()
    try {
      await page.addInitScript(({ platform, arch }) => {
        Object.defineProperty(navigator, "userAgentData", { value: { platform } })
        Object.defineProperty(navigator, "platform", { value: arch })
      }, { platform, arch })
      await page.goto(`${base}home/fr.html`)
      const targets = await page.locator("[data-download]").evaluateAll(links => links.map(link => link.href))
      const expected = id ? assets[id].url : `${base}fr/download.html`
      assert.deepEqual(targets, [expected, expected], `${platform} ${arch}`)
    } finally { await page.close() }
  }
})

test("the download button reveals one platform, fits narrow screens, and stays hidden without JavaScript", async (ctx) => {
  const linux = `for (const [key, value] of Object.entries({ userAgentData: { platform: "Linux", mobile: false }, platform: "Linux x86_64", maxTouchPoints: 0 })) Object.defineProperty(Navigator.prototype, key, { get: () => value })`
  for (const width of [1440, 390]) {
    const context = await browser.newContext({ viewport: { width, height: 900 } })
    await context.addInitScript(linux)
    try {
      const page = await context.newPage()
      const errors = []
      page.on("pageerror", (error) => errors.push(error.message))
      await page.goto(`${base}en/download.html`)
      await page.locator('[data-download-os="linux"] .download-main').waitFor()
      assert.equal(await page.locator(".download-primary [data-download-os]:visible").count(), 1)
      const button = await page.locator('[data-download-os="linux"] .download-main').boundingBox()
      assert.ok(button.height >= 44, "the button keeps a 44px target")
      if (width === 390) {
        assert.ok(button.width >= (await page.locator("article").boundingBox()).width - 1, "the button spans narrow screens")
        assert.ok(await page.locator("pre").evaluateAll((elements) => elements.some(element => element.scrollWidth > element.clientWidth)), "long code scrolls locally")
      }
      assert.equal(await page.locator(".download-main").first().evaluate((element) => getComputedStyle(element).borderRadius), "0px")
      assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth))
      assert.deepEqual(errors, [])
      const path = join(screenshots, `download-${width}.png`)
      await page.screenshot({ path, fullPage: true })
      ctx.diagnostic(path)
    } finally { await context.close() }
  }
  const context = await browser.newContext({ javaScriptEnabled: false })
  try {
    const page = await context.newPage()
    await page.goto(`${base}en/download.html`)
    assert.equal(await page.locator(".download-primary").isVisible(), false)
    assert.equal(await page.locator("article table").count(), 2, "desktop/mobile and standalone server tables are both rendered")
    assert.ok(await page.locator("article table").first().isVisible(), "the full table is the download path without JavaScript")
    assert.ok(await page.locator("article table").nth(1).isVisible(), "the standalone server table is visible without JavaScript")
  } finally { await context.close() }
})

test("funding buttons are square 44px targets that span narrow screens, in both directions", async (ctx) => {
  const [channel] = JSON.parse(await readFile(resolve(root, "docs/help/funding.json"), "utf8"))
  for (const locale of ["en", "he"]) for (const width of [1440, 390]) {
    const page = await browser.newPage({ viewport: { width, height: 900 } })
    const label = JSON.parse(await readFile(resolve(root, `docs/help/i18n/${locale}.json`), "utf8")).funding.action.replace("{channel}", channel.name)
    try {
      await page.goto(`${base}${locale}/sponsor.html`)
      const button = page.locator(".funding a").first()
      assert.equal(await button.innerText(), label, `${locale}/sponsor: the label keeps its spaces around the channel name`)
      const box = await button.boundingBox()
      assert.ok(box.height >= 44, `${locale}/sponsor: 44px target`)
      assert.equal(await button.evaluate((element) => getComputedStyle(element).borderRadius), "0px")
      if (width === 390) assert.ok(box.width >= (await page.locator("article").boundingBox()).width - 1, `${locale}/sponsor: the button spans narrow screens`)
      assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), `${locale}/sponsor: no overflow at ${width}px`)
      const path = join(screenshots, `sponsor-${locale}-${width}.png`)
      await page.screenshot({ path, fullPage: true })
      ctx.diagnostic(path)
    } finally { await page.close() }
  }
})

test("the home tour plays muted on wide screens, and narrow screens or reduced motion get only the poster", async (ctx) => {
  for (const [name, viewport, reducedMotion, plays] of [
    ["wide", { width: 1440, height: 900 }, "no-preference", true],
    ["wide-reduced-motion", { width: 1440, height: 900 }, "reduce", false],
    ["narrow", { width: 720, height: 900 }, "no-preference", false],
    ["mobile", { width: 390, height: 844 }, "no-preference", false],
  ]) {
    const context = await browser.newContext({ viewport, reducedMotion })
    try {
      const page = await context.newPage()
      const errors = [], videoRequests = []
      page.on("pageerror", (error) => errors.push(error.message))
      page.on("request", (request) => { if (request.url().endsWith(".mp4")) videoRequests.push(request.url()) })
      await page.goto(`${base}en/`)
      const video = page.locator(".tour video"), poster = page.locator(".tour img"), caption = page.locator(".tour figcaption a")
      assert.equal(await caption.getAttribute("href"), "https://youtu.be/IGuOApJ6-Kc")
      assert.ok(await caption.isVisible(), `${name}: the full tour stays one link away`)
      if (plays) {
        await page.waitForFunction(() => { const element = document.querySelector(".tour video"); return element.currentTime > 0.5 && !element.paused }, null, { timeout: 10000 })
        assert.equal(await video.evaluate((element) => element.muted && element.loop), true)
        assert.equal(await video.evaluate((element) => new URL(element.currentSrc).pathname), "/CodeNomad/assets/media/codenomad-tour.mp4")
        assert.ok(await video.isVisible())
        assert.equal(await poster.isVisible(), false)
      } else {
        assert.equal(await video.evaluate((element) => element.currentSrc), "", `${name}: no source applies`)
        assert.equal(await video.isVisible(), false, `${name}: no player without a video`)
        assert.ok(await poster.isVisible(), `${name}: the poster takes its place`)
        assert.deepEqual(videoRequests, [], `${name}: the clip is never downloaded`)
      }
      const box = await (plays ? video : poster).boundingBox()
      assert.ok(Math.abs(box.width / box.height - 16 / 9) < 0.02, `${name}: 16:9 without distortion`)
      assert.ok(box.width <= (await page.locator("article").boundingBox()).width + 1)
      assert.equal(await page.locator(".action a").evaluate((element) => getComputedStyle(element).borderRadius), "0px")
      assert.ok((await page.locator(".action a").boundingBox()).height >= 44)
      assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), `${name}: no horizontal overflow`)
      assert.deepEqual(errors, [])
      const path = join(screenshots, `home-tour-${name}.png`)
      await page.screenshot({ path })
      ctx.diagnostic(path)
    } finally { await context.close() }
  }
})

test("Copy page copies the page's Markdown, announces it, and needs JavaScript", async () => {
  for (const locale of ["en", "he"]) for (const width of [1440, 390]) {
    const context = await browser.newContext({ viewport: { width, height: 900 }, permissions: ["clipboard-read", "clipboard-write"] })
    try {
      const page = await context.newPage()
      const chrome = JSON.parse(await readFile(resolve(root, `docs/help/i18n/${locale}.json`), "utf8")).copyPage
      await page.goto(`${base}${locale}/install.html`)
      const button = page.getByRole("button", { name: chrome.label })
      assert.ok((await button.boundingBox()).height >= 44, "44px target")
      assert.equal(await button.evaluate((element) => getComputedStyle(element).borderRadius), "0px")
      await button.click()
      await page.waitForFunction((copied) => document.querySelector(".page-actions [role=status]").textContent === copied, chrome.copied)
      // The system clipboard may use CRLF.
      assert.equal((await page.evaluate(() => navigator.clipboard.readText())).replace(/\r\n/g, "\n"), await (await page.request.get(`${base}${locale}/install.md`)).text())
      await page.route("**/install.md", (route) => route.fulfill({ status: 503, body: "" }))
      await button.click()
      await page.waitForFunction((failure) => document.querySelector(".page-actions [role=status]").textContent === failure, chrome.failure)
    } finally { await context.close() }
  }
  const context = await browser.newContext({ javaScriptEnabled: false })
  try {
    const page = await context.newPage()
    await page.goto(`${base}en/install.html`)
    assert.equal(await page.locator(".page-actions").isVisible(), false)
  } finally { await context.close() }
})

test('search counts every match and lets the keyboard reach the last one', async () => {
  const page = await browser.newPage()
  try {
    const entries = Array.from({ length: 31 }, (_, i) => ({
      title: 'Topic', heading: `Section ${i + 1}`, text: '', href: `index.html#section-${i + 1}`,
    }))
    await page.route('**/search-index.json', route => route.fulfill({ json: entries }))
    await page.goto(`${base}en/`)
    await page.locator('#help-query').fill('topic')
    await page.locator('#help-results a').first().waitFor()
    assert.equal(await page.locator('.search-status').innerText(), '31 results')
    await page.keyboard.press('ArrowUp')
    assert.equal(await page.locator('#help-results a[data-selected]').getAttribute('href'), entries.at(-1).href)
    assert.match(await page.locator('.search-status').innerText(), /^31 results:/)
  } finally { await page.close() }
})

test('search restores the original focus after repeated shortcuts', async () => {
  const page = await browser.newPage()
  try {
    await page.goto(`${base}en/`)
    await page.locator('.brand').focus()
    await page.keyboard.press('Control+k')
    await page.keyboard.press('Control+k')
    assert.equal(await page.locator(':focus').getAttribute('id'), 'help-query')
    await page.keyboard.press('Escape')
    assert.equal(await page.locator('.search-results').isVisible(), false)
    assert.equal(await page.locator(':focus').getAttribute('class'), 'brand')
  } finally { await page.close() }
})

test('search failure is actionable and navigation remains usable', async () => {
  const page = await browser.newPage()
  try {
    await page.route('**/search-index.json', (route) => route.fulfill({ status: 503, body: '' }))
    await page.goto(`${base}en/`)
    await page.locator('#help-query').focus()
    await page.locator('#help-query').fill('sessions')
    await page.waitForFunction(() => document.querySelector('.search-status').textContent.includes('Reload'))
    assert.ok(await page.locator('.topics-wide a').first().isVisible())
  } finally { await page.close() }
})
