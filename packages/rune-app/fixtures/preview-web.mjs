// Build -p codenomad-rune-app --example preview-web --features test-support --target wasm32-unknown-unknown.
// wasm-bindgen --target web --out-name probe --out-dir "$CARGO_TARGET_DIR/preview-web" "$CARGO_TARGET_DIR/wasm32-unknown-unknown/debug/examples/preview-web.wasm"
import assert from "node:assert/strict"
import { readFile } from "node:fs/promises"
import { join } from "node:path"
import { chromium } from "playwright"

const bundle = join(process.env.CARGO_TARGET_DIR ?? "target", "preview-web")
const runtime = await readFile(new URL("../../server-rs/src/previews/runtime.html", import.meta.url), "utf8")
const isolated = "http://11111111-1111-4111-8111-111111111111.preview.localhost:47991"
const base = "/previews/22222222-2222-4222-8222-222222222222"

async function fixture(page, owner) {
  await page.route("**/*", async route => {
    const request = route.request()
    const { origin, pathname } = new URL(request.url())
    if (origin === owner && pathname === "/")
      return route.fulfill({ contentType: "text/html", body: "<!doctype html><body>" })
    if (origin === owner && ["/probe.js", "/probe_bg.wasm"].includes(pathname))
      return route.fulfill({ path: join(bundle, pathname.slice(1)) })
    if (![isolated, owner].includes(origin) || !pathname.startsWith(base + "/")) return route.abort()

    const dedicated = origin !== owner
    const expected = dedicated ? origin : "null"
    const sender = request.headers().origin
    if (sender && sender !== expected) return route.fulfill({ status: 404 })
    const headers = {
      "access-control-allow-origin": expected,
      "content-security-policy": `sandbox allow-scripts allow-forms allow-modals allow-popups allow-downloads${dedicated ? " allow-same-origin" : ""}; frame-ancestors 'self' ${owner}`,
    }
    if (dedicated) headers["cross-origin-resource-policy"] = "same-origin"
    if (pathname === base + "/module.js")
      return route.fulfill({ headers, contentType: "text/javascript", body: "window.moduleReady = true" })
    if (pathname === base + "/data") return route.fulfill({ headers, body: "ready" })
    const bridge = runtime.replace("__CN_PREVIEW_BASE__", base).replace("__CN_PREVIEW_ORIGIN__", "http://localhost:3000")
    return route.fulfill({ headers, contentType: "text/html", body: `<!doctype html><head>${bridge}</head>
      <button>Save</button><script type=module src="./module.js"></script>
      <script>window.fetched = fetch("/data").then(r => r.text()).catch(() => "failed")</script>` })
  })
  await page.goto(owner)
  await page.evaluate(async () => {
    window.probe = await import("/probe.js")
    await probe.default()
  })
}

const browser = await chromium.launch({
  headless: true, executablePath: process.env.CODENOMAD_BROWSER_PATH ?? chromium.executablePath(),
})
try {
  for (const [owner, origin] of [["http://127.0.0.1:48991", isolated], ["https://app.test", "https://app.test"]]) {
    const page = await browser.newPage()
    page.setDefaultTimeout(4000)
    await fixture(page, owner)
    const url = `${origin}${base}/`
    const check = async mount => {
      const loaded = page.waitForEvent("framenavigated", frame => frame.url() === url)
      await page.evaluate(mount, url)
      const guest = await loaded
      await guest.waitForLoadState()
      assert.deepEqual(await guest.evaluate(async () => ({
        moduleReady: !!window.moduleReady, fetched: await window.fetched, origin: self.origin,
      })), { moduleReady: true, fetched: "ready", origin: origin === owner ? "null" : origin })
      return guest
    }
    if (origin !== owner) {
      await check(url => {
        const control = document.createElement("iframe")
        control.sandbox = "allow-scripts allow-same-origin"
        control.src = url
        document.body.append(control)
      })
      await page.evaluate(() => document.querySelector("iframe").remove())
    }
    const guest = await check(url => probe.ensure(url, false, true))
    await page.waitForFunction(() => probe.document_id())
    assert.deepEqual(await page.evaluate(() => probe.events()), ["/"])
    await page.evaluate(({ url, base, expected }) => {
      const shell = window.frames[0]
      probe.ensure(url, false, true)
      if (shell !== window.frames[0]) throw Error("stable frame was replaced")
      const data = {
        type: "codenomad-preview-comment", kind: "select", base, documentID: probe.document_id(),
        target: { pagePath: "/", tagName: "stale" },
      }
      const current = { source: shell.frames[0], origin: expected, data }
      for (const change of [
        { source: window }, { origin: location.origin }, { origin: expected === "null" ? "https://other.test" : "null" },
        { origin: expected + "1" }, { data: { ...data, base: base + "1" } }, { data: { ...data, documentID: "previous" } },
      ]) shell.dispatchEvent(new MessageEvent("message", { ...current, ...change }))
    }, { url, base, expected: origin === owner ? "null" : origin })
    assert.deepEqual(await page.evaluate(() => probe.events()), [])
    await guest.evaluate(() => document.querySelector("button").click())
    await page.waitForFunction(() => probe.events().includes("button"))
    await page.evaluate(({ url, owner, dedicated }) => {
      const old = window.frames[0]
      probe.ensure(url, false, true)
      if (window.frames[0] === old || probe.document_id()) throw Error("old capability was reused")
      const guest = window.frames[0].document.querySelector("iframe")
      if (guest.sandbox.contains("allow-same-origin") || guest.getAttribute("allow") !== "microphone 'none'; camera 'none'")
        throw Error("application-host frame permissions changed")
      const sidecar = (src, restricted) => {
        probe.ensure(src, true, restricted)
        return document.querySelector("iframe").sandbox.contains("allow-same-origin")
      }
      const local = `${owner}/sidecars/test/`
      if (!sidecar(local, false) || sidecar(local, true) || !sidecar(dedicated, true) || sidecar(url, true))
        throw Error("trusted and restricted SideCars shared permissions")
    }, { url: `${owner}${base}2/`, owner, dedicated: `${isolated}${base}/` })
    await page.close()
    console.log("Web preview OK:", origin === owner ? "opaque path" : "dedicated origin")
  }
} finally {
  await browser.close()
}
