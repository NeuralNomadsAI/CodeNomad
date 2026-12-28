import { test, expect } from "bun:test"
import { readFile } from "node:fs/promises"
import { chromium } from "playwright"

const runtime = (await readFile(new URL("./runtime.html", import.meta.url), "utf8"))
  .replace("__CN_PREVIEW_BASE__", "/previews/T")
  .replace("__CN_PREVIEW_ORIGIN__", "http://localhost:3000")

test("a parked preview leaves the keyboard alone and resumes only uncancelled frames", async () => {
  const browser = await chromium.launch({ headless: true, executablePath: chromium.executablePath() })
  try {
    const page = await browser.newPage()
    const url = "https://preview.test/previews/T/"
    await page.route(url, route => route.fulfill({
      contentType: "text/html",
      body: `<!doctype html><head><script>window.tick = requestAnimationFrame.bind(window)</script>${runtime}</head>
        <input><svg tabindex="0"></svg>`,
    }))
    // Keep the frame displayed so Chromium keeps delivering ticks as WebKit does when hidden.
    await page.setContent("<input><iframe></iframe>")
    const wrapper = page.frames()[1]
    await wrapper.setContent(`<script>
      window.shown = []
      addEventListener("message", ({data}) => {
        if (data.type === "codenomad-preview-pageshow") shown.push(data.documentID)
        if (data.action === "load") window.loaded = data.documentID
      })
    </script><iframe sandbox="allow-scripts" src="${url}"></iframe>`)
    await wrapper.waitForFunction(() => window.loaded && shown.includes(loaded))
    const guest = page.frame({ url })
    const show = visible => page.evaluate(visible => window.frames[0].frames[0].postMessage({
      type: "codenomad-preview-visibility", base: "/previews/T", visible,
    }, "*"), visible)
    await page.locator("input").fill("draft")
    await show(false)
    await guest.waitForFunction(() => document.documentElement.inert, null, { polling: 50 })
    expect(await guest.evaluate(async () => {
      document.querySelector("input").focus()
      document.querySelector("svg").focus()
      window.drawn = []
      const id = requestAnimationFrame(() => drawn.push("cancelled"))
      requestAnimationFrame(() => drawn.push("kept"))
      await new Promise(tick)
      cancelAnimationFrame(String(id))
      return drawn
    })).toEqual([])
    await page.keyboard.type(" 42")
    expect(await page.locator("input").inputValue()).toBe("draft 42")
    await show(true)
    await guest.waitForFunction(() => drawn.length > 0)
    expect(await guest.evaluate(() => drawn)).toEqual(["kept"])
    await guest.locator("input").fill("back")
    expect(await guest.locator("input").inputValue()).toBe("back")

    // Independent updates keep arriving, unlike a loop requesting its own next frame.
    await guest.evaluate(() => {
      window.paints = 0
      requestAnimationFrame(function paint() { paints++; requestAnimationFrame(paint) })
    })
    await guest.waitForFunction(() => paints >= 2)
    await show(false)
    await guest.waitForFunction(() => document.documentElement.inert, null, { polling: 50 })
    const paused = await guest.evaluate(() => paints)
    const remaining = await guest.evaluate(async () => {
      window.updates = []
      for (let i = 0; i < 10; i++) {
        requestAnimationFrame(() => updates.push(i))
        await new Promise(tick)
      }
      return 10 - updates.length
    })
    expect(remaining).toBeLessThanOrEqual(1)
    expect(await guest.evaluate(() => paints)).toBe(paused)
    await show(true)
    await guest.waitForFunction(previous => paints > previous && updates.length >= 10, paused)
    expect(await guest.evaluate(() => updates)).toEqual([0, 1, 2, 3, 4, 5, 6, 7, 8, 9])
  } finally {
    await browser.close()
  }
}, 15000)

test.each(["https://preview.test", "https://preview.test:8443"])("absolute and relative requests use the preview origin %s", async origin => {
  const browser = await chromium.launch({ headless: true, executablePath: chromium.executablePath() })
  try {
    const page = await browser.newPage()
    const url = `${origin}/previews/T/`
    await page.context().route("**/*", route => route.request().url() === url
      ? route.fulfill({ contentType: "text/html", body: `<!doctype html><head>${runtime}</head>` })
      : route.abort())
    await page.goto(url)
    const requestUrl = async input => {
      const request = page.waitForRequest(req => req.resourceType() === "fetch", { timeout: 3000 })
      await page.evaluate(path => fetch(path).catch(() => {}), input)
      return (await request).url()
    }
    expect(await requestUrl("api")).toBe(`${url}api`)
    expect(await requestUrl("/api")).toBe(`${url}api`)
    expect(await requestUrl("http://localhost:3000/api")).toBe(`${url}api`)
    const link = await page.evaluate(() => {
      document.body.innerHTML = '<base href="/docs/"><a target="_blank" href="/chapter">Chapter</a>'
      const a = document.querySelector("a")
      a.onclick = event => event.preventDefault()
      a.click()
      return a.href
    })
    expect(link).toBe(`${url}chapter`)
    await page.context().route(`${url}login`, route => route.fulfill({
      contentType: "text/html", body: `<script>opener.postMessage(location.pathname, "*")</script>`,
    }))
    await page.evaluate(() => {
      document.body.insertAdjacentHTML("beforeend", `<button onclick="open('/login','auth','popup')">Sign in</button>`)
      onmessage = e => { if (typeof e.data === "string") document.title = e.data }
    })
    await page.click("button")
    await page.waitForFunction(() => document.title === "/previews/T/login", null, {timeout: 3000})
    expect(page.url()).toBe(url)
    const navigation = page.waitForRequest(req => req.isNavigationRequest(), { timeout: 3000 })
    await page.evaluate(() => { window.open("next?test=1", "_self") })
    expect((await navigation).url()).toBe(`${url}docs/next?test=1`)
  } finally {
    await browser.close()
  }
}, 15000)

test.each([
  ["#link", "reload"],
  ["#cancel", "reload"],
  ["result", "reload"],
  ["_self", "visit"],
  ["#retarget", "visit"],
  ["#scroll", "visit"],
  ["#resubmit", "visit"],
  ["#save", "visit"],
  ["#save-link", "visit"],
  ["#relative-link", "visit"],
  ["#absolute-link", "visit"],
])("after Back, %s leads to a %s in the guest", async (trigger, expected) => {
  const browser = await chromium.launch({ headless: true, executablePath: chromium.executablePath() })
  try {
    const page = await browser.newPage()
    const timeout = 3000
    page.setDefaultTimeout(timeout)
    const url = "https://preview.test/previews/T/"
    await page.route("**/*", route => [url, `${url}next`].includes(route.request().url())
      ? route.fulfill({
          contentType: "text/html",
          body: `<!doctype html><head>${runtime}${trigger.endsWith("-link") ? '<base target="_blank">' : ""}</head>
            <a id="link" href="/elsewhere">Cancel link</a>
            <a id="save-link" href="/elsewhere">Save link</a>
            <a id="relative-link" href="next" onclick="this.target='_self'">Relative</a><br>
            <a id="absolute-link" href="http://localhost:3000/next" onclick="this.target='_self'">Absolute</a><br>
            <iframe name="result"></iframe>
            <form method="post">
              <button id="cancel">Cancel submit</button>
              <button id="retarget" formtarget="_blank">Submit here</button>
              <button id="resubmit">Submit by script</button>
              <button id="scroll">Store scroll position</button>
              <button id="save">Save</button>
            </form>
            <script>
              async function handle(event) {
                const trigger = event.submitter ?? event.target.closest("a")
                console.debug("guest: " + event.type + " " + (trigger?.id ?? event.target.id))
                if (!trigger || trigger.target === "_self") return
                if (trigger.id === "retarget") {
                  trigger.formTarget = "_self"
                  return
                }
                if (trigger.id === "scroll") return history.replaceState({scroll: 0}, "")
                event.preventDefault()
                if (trigger.id === "resubmit") event.target.submit()
                if (trigger.id.startsWith("save")) {
                  await fetch("save", {method: "POST"})
                  location.assign("next")
                }
              }
              addEventListener("pointerdown", event => console.debug("guest: pointerdown " + event.target.id), true)
              addEventListener("click", handle)
              addEventListener("submit", handle)
            </script>`,
        })
      : route.abort())
    await page.route(`${url}save`, route => route.fulfill({
      body: "saved", headers: { "Access-Control-Allow-Origin": "null" },
    }))
    // Keep every target visible through both frames so a trusted click needs no nested scrolling after Back.
    await page.setContent('<iframe width="960" height="540"></iframe>')
    const wrapper = page.frames()[1]
    await wrapper.setContent(`<meta http-equiv="Content-Security-Policy" content="frame-src ${url}"><script>
      window.intents = []
      addEventListener("message", ({data, ports}) => {
        if (data.type === "codenomad-preview-visit-intent") intents.push("window")
        if (data.action === "traverse") window.ready = true
        if (data.action === "load" && window.ready) window.result = {reload: data.reload, intents: intents.slice().sort()}
        if (ports[0]) ports[0].onmessage = () => intents.push("port")
      })
    </script><iframe width="900" height="480" sandbox="allow-scripts allow-forms" src="${url}"></iframe>`)
    const guest = page.frame({ url })
    await guest.evaluate(() => {
      history.pushState("current", "", location.href)
      history.pushState("next", "", location.href)
      history.back()
    })
    await wrapper.waitForFunction(() => window.ready)
    const trace = []
    page.on("console", message => {
      if (message.text().startsWith("guest:")) trace.push(message.text())
    })
    page.on("pageerror", error => trace.push(error.message))
    page.on("request", request => trace.push(`${request.method()} ${request.url()}`))
    page.on("requestfailed", request => trace.push(`${request.url()} failed: ${request.failure()?.errorText}`))
    page.on("framenavigated", frame => {
      if (frame === guest) trace.push(`guest committed ${frame.url()}`)
    })
    if (trigger.startsWith("#")) {
      // After Back, Chromium can still route pointer input to the wrapper iframe.
      // Retry only movement until the guest sees the target, then click once.
      const target = guest.locator(trigger)
      const deadline = performance.now() + timeout
      do {
        const remaining = deadline - performance.now()
        if (remaining <= 0) throw new Error(`Guest never received hover on ${trigger} after Back`)
        await target.hover({ timeout: remaining })
      } while (!await target.evaluate(el => el.matches(":hover")))
      await target.click()
    } else {
      const target = trigger === "_self" ? guest : guest.childFrames()[0]
      const navigated = page.waitForEvent("framenavigated", frame => frame === target)
      await guest.evaluate(name => {
        const form = document.querySelector("form")
        form.target = name
        form.requestSubmit()
        form.target = name === "_self" ? "result" : "_self"
      }, trigger)
      await navigated
    }
    if (expected === "reload") await guest.evaluate(() => location.reload())
    try {
      await wrapper.waitForFunction(() => window.result)
    } catch (error) {
      const observed = await wrapper.evaluate(() => ({ intents, result: window.result })).catch(() => null)
      console.error("Guest load wait failed after Back", JSON.stringify({ trigger, trace, observed }))
      throw error
    }
    const result = await wrapper.evaluate(() => window.result)
    expect(result.reload).toBe(expected === "reload")
    if (expected === "reload") {
      await guest.evaluate(() => history.forward())
      await guest.waitForFunction(() => history.state === "next")
    } else {
      expect(result.intents).toEqual(["port", "window"])
      if (trigger.endsWith("-link")) expect(guest.url()).toBe(`${url}next`)
      await guest.evaluate(() => history.back())
      await guest.waitForFunction(() => history.state !== null)
      expect(await guest.evaluate(() => history.state)).toEqual(trigger === "#scroll" ? { scroll: 0 } : "current")
    }
  } finally {
    await browser.close()
  }
}, 15000)

test("comment selection keeps up to 120 Unicode code points without splitting emoji", async () => {
  const browser = await chromium.launch({ headless: true, executablePath: chromium.executablePath() })
  try {
    const page = await browser.newPage()
    const guest = "https://preview.test/previews/T/"
    await page.route("**/*", route => route.request().url() === guest
      ? route.fulfill({
          contentType: "text/html; charset=utf-8",
          body: `<!doctype html><head>${runtime}</head>
            <button>${"a".repeat(118)}😀</button><button>${"a".repeat(119)}😀</button>
            <button>${"😀".repeat(120)}x</button>
            <script>addEventListener("message", event => {
              if (event.data.type === "codenomad-preview-comment-mode")
                document.querySelectorAll("button").forEach(button => button.click())
            })</script>`,
        })
      : route.abort())
    await page.setContent("<iframe></iframe>")
    await page.evaluate(url => {
      const wrapper = frames[0]
      const frame = wrapper.document.createElement("iframe")
      frame.sandbox = "allow-scripts"
      window.labels = []
      frame.onload = () => frame.contentWindow.postMessage({
        type: "codenomad-preview-comment-mode", base: "/previews/T", enabled: true,
      }, "*")
      wrapper.addEventListener("message", ({ source, origin, data }) => {
        if (source !== frame.contentWindow || origin !== "null" || data.base !== "/previews/T") return
        if (data.type === "codenomad-preview-comment" && data.kind === "select") {
          window.labels.push(data.target.text)
        }
      })
      frame.src = url
      wrapper.document.body.append(frame)
    }, guest)
    await page.waitForFunction(() => window.labels.length === 3, null, { timeout: 3000 })
    const labels = await page.evaluate(() => window.labels.map(text => ({
      length: Array.from(text).length,
      last: Array.from(text).at(-1).codePointAt(0).toString(16),
    })))
    expect(labels[0]).toEqual({ length: 119, last: "1f600" })
    expect(labels[1]).toEqual({ length: 120, last: "1f600" })
    expect(labels[2]).toEqual({ length: 120, last: "1f600" })
  } finally {
    await browser.close()
  }
}, 15000)
