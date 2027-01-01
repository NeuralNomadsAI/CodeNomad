import assert from "node:assert/strict"
import { existsSync, readFileSync } from "node:fs"
import { test } from "node:test"
import { chromium, webkit, type Page } from "playwright"
import { performAction } from "./actions"
import { operationDriver } from "./driver"
import type { SemanticNode } from "./protocol"

const registry = JSON.parse(readFileSync(new URL("./functions.generated.json", import.meta.url), "utf8"))
const reader = readFileSync(new URL("./webkit/read.generated.js", import.meta.url), "utf8")

// Run the shipped programs on a real DOM, without a desktop, network or saved profile.
function domTest(name: string, run: (page: Page) => Promise<void>, engine = chromium, offline = true) {
  test(name, { skip: !existsSync(engine.executablePath()) }, async () => {
    const browser = await engine.launch({ channel: engine === chromium ? "chromium" : undefined, headless: true })
    try { await run(await browser.newPage({ offline })) }
    finally { await browser.close() }
  })
}

for (const engine of [chromium, webkit]) {
  domTest(`WebKit reader on ${engine.name()}: only the prepared field receives the text`, async page => {
    await page.setContent(`<input aria-label="Name" value="old"><textarea aria-label="Note" contenteditable></textarea>
      <section tabindex="-1"><div role="textbox" aria-label="Draft" contenteditable>old</div></section>
      <div contenteditable>prefix <span aria-label="Part" role="textbox" contenteditable>old</span> suffix</div>
      <input aria-label="Secret" type="password"><input aria-label="Contact" type="email" value="old@example.org"><aside></aside>
      <iframe srcdoc="<input aria-label='Child'><div aria-label='Child draft' role='textbox' contenteditable>before</div>"></iframe>`)
    await page.locator("aside").evaluate(el => {
      const nested = el.attachShadow({ mode: "open" }).appendChild(document.createElement("section"))
      nested.attachShadow({ mode: "open" }).innerHTML = `<div role="textbox" aria-label="Shadow" contenteditable>old</div>`
    })
    const checkpoint = async () => {}
    let expectedDocument: string | undefined
    let beforeInsert: (() => Promise<unknown>) | undefined
    const driver = operationDriver("webkit", async operation => {
      if (operation.op === "insert-text" || (operation.op === "call" && operation.function === "delete-selection"))
        await beforeInsert?.()
      const reply = await page.evaluate(({ src, request }) => JSON.parse(new Function("request", src)(request)),
        { src: reader, request: JSON.stringify({ ...operation, expectedDocument }) })
      expectedDocument ??= reply.document
      assert.equal(reply.document, expectedDocument)
      return reply.result
    }, checkpoint)
    const nodes = await driver.tree()
    const type = (name: string, text: string, clear = true) => {
      const node = nodes.find(n => n.name === name && n.role === "textbox")?.node
      assert.ok(node, name)
      return performAction({ driver, checkpoint, markAutomation: false },
        { kind: "type", ref: `e${node}`, backendNodeId: node, text, clear })
    }
    assert.equal((await type("Name", "café")).value, "café")
    assert.equal((await type("Name", " 漢🙂", false)).value, "café 漢🙂")
    assert.equal((await type("Note", "un\ndeux")).value, "un\ndeux")
    assert.equal((await type("Draft", "été")).value, "été")
    assert.equal((await type("Shadow", "日")).value, "日")
    assert.equal((await type("Child", "enfant")).value, "enfant")
    assert.equal((await type("Secret", "privé")).value, "•••••")
    // Email inputs expose no selection offsets, even with an active caret.
    beforeInsert = () => page.keyboard.press("ArrowRight")
    assert.equal((await type("Contact", "new@example.org")).value, "new@example.org")
    assert.equal((await type("Contact", "")).value, "")
    // The host can take back the keyboard without changing the DOM's active field.
    beforeInsert = () => page.evaluate(() => {
      const doc = document.querySelector("iframe") === document.activeElement
        ? document.querySelector("iframe")!.contentDocument! : document
      const field = doc.activeElement
      if (field?.matches("input,textarea")) (field as HTMLInputElement).setSelectionRange(0, 0)
      else if (field?.getAttribute("aria-label") === "Draft") doc.getSelection()!.collapse(field, 0)
      else doc.getSelection()!.removeAllRanges()
    })
    assert.equal((await type("Name", "remplacé")).value, "remplacé")
    assert.equal((await type("Name", " à la fin", false)).value, "remplacé à la fin")
    assert.equal((await type("Note", "")).value, "")
    assert.equal((await type("Note", "un\ndeux")).value, "un\ndeux")
    assert.equal((await type("Draft", "été")).value, "été")
    assert.equal((await type("Draft", " !", false)).value, "été !")
    assert.equal((await type("Draft", "été")).value, "été")
    assert.equal((await type("Shadow", "月")).value, "月")
    assert.equal((await type("Child", " !", false)).value, "enfant !")
    assert.equal((await type("Child draft", "après")).value, "après")
    await page.focus("body > div")
    assert.equal((await type("Part", "ici")).value, "ici")
    assert.equal(await page.locator("body > div").textContent(), "prefix ici suffix")
    // Both engines remove the empty span during deletion. Its neighbours must survive.
    await assert.rejects(type("Part", ""), /field value could not be read/)
    assert.match(await page.locator("body > div").textContent() ?? "", /^prefix\s+suffix$/)
    beforeInsert = () => page.focus("section")
    await assert.rejects(type("Draft", "wrong field"), /cannot take focus/)
    assert.equal(await page.innerText("section"), "été")
    beforeInsert = () => page.focus("textarea")
    await assert.rejects(type("Name", "wrong field"), /cannot take focus/)
    await assert.rejects(type("Name", ""), /cannot take focus/)
    assert.equal(await page.inputValue("textarea"), "un\ndeux")
    assert.equal(await page.inputValue("input:first-of-type"), "remplacé à la fin")
    beforeInsert = () => page.locator("input[type=password]").evaluate(el => el.setAttribute("disabled", ""))
    await assert.rejects(type("Secret", "too late"), /disabled/)
    assert.equal(await page.inputValue("input[type=password]"), "privé")
    beforeInsert = () => page.locator("textarea").evaluate(el => el.setAttribute("readonly", ""))
    await assert.rejects(type("Note", "too late"), /read-only/)
    beforeInsert = () => page.locator("input:first-of-type").evaluate(el => el.setAttribute("type", "email"))
    await assert.rejects(type("Name", "too late", false), /not a text field|cannot take focus/)
    assert.equal(await page.inputValue("input:first-of-type"), "remplacé à la fin")
    beforeInsert = () => page.locator("input:first-of-type").evaluate(el => el.setAttribute("type", "checkbox"))
    await assert.rejects(type("Name", "too late"), /not a text field/)
    beforeInsert = () => page.locator("[aria-label=Draft]").evaluate(el => el.replaceWith(el.cloneNode(true)))
    await assert.rejects(type("Draft", "replaced"), /no longer in the page/)
    assert.equal(await page.innerText("section"), "été")
  }, engine)
}

// Android and iOS send the page engine's gestures to the reader, which dispatches them in the page.
async function gestures(page: Page) {
  const send = (request: object) => page.evaluate(({ src, request }) => JSON.parse(new Function("request", src)(request)),
    { src: reader, request: JSON.stringify(request) }) as Promise<{ document: string; result: any }>
  const { document: expectedDocument } = await send({ op: "checkpoint" })
  const checkpoint = async () => {}
  const driver = operationDriver("webkit", async operation => (await send({ ...operation, expectedDocument })).result, checkpoint)
  const nodes = await driver.tree()
  const session = { driver, checkpoint, markAutomation: false }
  const target = (name: string) => {
    const node = nodes.find(item => item.name === name && item.role !== "StaticText")?.node
    assert.ok(node, name)
    return { ref: `e${node}`, backendNodeId: node }
  }
  return { send, expectedDocument, session, target }
}
const log = (page: Page) => page.evaluate(() => (window as any).log.splice(0) as string[])

for (const engine of [chromium, webkit]) {
  domTest(`filling through a label reveals its field within a scroll area on ${engine.name()}`, async page => {
    await page.setContent(`<section style="height:100px;overflow:auto"><label for="draft">Draft</label>
      <div style="height:370px"></div><input id="draft"></section>`)
    const { session } = await gestures(page)
    const label = (await session.driver.tree()).find(item => item.role === "LabelText")?.node
    assert.ok(label)
    const fill = () => performAction(session, { kind: "type", ref: `e${label}`, backendNodeId: label, text: "Saved", clear: true })
    await page.locator("input").evaluate(field => { field.style.visibility = "hidden" })
    await assert.rejects(fill(), /cannot take focus/)
    assert.equal(await page.locator("section").evaluate(section => section.scrollTop), 0)
    await page.locator("input").evaluate(field => { field.style.visibility = "" })
    const result = await fill()
    assert.equal(result.value, "Saved")
    assert(await page.locator("input").evaluate(field => {
      const box = field.getBoundingClientRect()
      return document.elementFromPoint(box.x + 4, box.y + 4) === field
    }))
  }, engine)

  domTest(`phone gestures on ${engine.name()}: a click runs the control's default action once`, async page => {
    await page.setContent(`<button><span>Save</span></button> <a href="#next">Next</a> <input type="checkbox" aria-label="Agree">
      <label for="news">News</label><input type="checkbox" id="news" aria-label="Mail">
      <form onsubmit="log.push('submit'); return false"><button>Send</button></form>
      <details><summary>More</summary>Details</details>
      <button disabled><span>Off</span></button> <fieldset disabled><button>Blocked</button></fieldset>
      <svg role="button" aria-label="Icon" width="30" height="30" onclick="log.push('icon')"><rect width="30" height="30"/></svg>
      <input aria-label="Name"> <iframe srcdoc="<button onclick='parent.log.push(\`frame \${event.clientX}\`)'>Inner</button>"></iframe>`)
    await page.evaluate(() => {
      const log: string[] = (window as any).log = []
      for (const type of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"])
        document.addEventListener(type, event => log.push(`${type} ${(event.target as Element).localName} ${event.isTrusted}`), true)
    })
    await page.frameLocator("iframe").locator("button").waitFor()
    const { session, target } = await gestures(page)
    const click = (name: string) => performAction(session, { kind: "click", ...target(name) })

    await click("Save")
    assert.deepEqual(await log(page), ["pointerdown", "mousedown", "pointerup", "mouseup"]
      .map(type => `${type} span false`).concat("click span false"))
    assert.equal(await page.evaluate(() => document.activeElement?.textContent), "Save")
    await click("Next")
    assert.equal(await page.evaluate(() => location.hash), "#next")
    await click("Agree")
    assert.equal(await page.getByLabel("Agree").isChecked(), true)
    await click("Agree")
    assert.equal(await page.getByLabel("Agree").isChecked(), false)
    await page.evaluate(() => document.querySelector("label")!.scrollIntoView())
    const label = (await page.locator("label").boundingBox())!
    const { send, expectedDocument } = await gestures(page)
    for (const type of ["mousePressed", "mouseReleased"])
      await send({ op: "pointer", expectedDocument, event: { type, x: label.x + 2, y: label.y + 2, button: "left" } })
    assert.equal(await page.locator("#news").isChecked(), true)
    await log(page)

    const current = await gestures(page)
    const activate = (name: string) => performAction(current.session, { kind: "click", ...current.target(name) })
    await activate("Send")
    assert.equal((await log(page)).includes("submit"), true)
    await activate("More")
    assert.equal(await page.locator("details").getAttribute("open"), "")
    await log(page)
    await activate("Off")
    await activate("Blocked")
    assert.deepEqual(await log(page), [])
    await activate("Icon")
    assert.equal((await log(page)).includes("icon"), true)
    await activate("Name")
    assert.equal(await page.evaluate(() => document.activeElement?.getAttribute("aria-label")), "Name")
    await activate("Inner")
    const inner = (await log(page)).find(line => line.startsWith("frame "))
    const box = (await page.frameLocator("iframe").locator("button").boundingBox())!
    const frame = (await page.locator("iframe").boundingBox())!
    assert.ok(inner && Math.abs(Number(inner.slice(6)) - (box.x - frame.x - 2 + box.width / 2)) <= 1, inner)
    assert.equal(await page.evaluate(() => document.activeElement?.localName), "iframe")
  }, engine)

  domTest(`phone gestures on ${engine.name()}: hover enters and leaves like a mouse`, async page => {
    await page.setContent(`<ul id="menu" style="padding:20px"><li id="one"><a href="#1">One</a></li><li id="two"><a href="#2">Two</a></li></ul>`)
    await page.evaluate(() => {
      const log: string[] = (window as any).log = []
      for (const item of Array.from(document.querySelectorAll("ul, li, a")))
        for (const type of ["mouseover", "mouseout", "mouseenter", "mouseleave", "pointermove"])
          item.addEventListener(type, event => { if (event.eventPhase === 2) log.push(`${type} ${item.id || item.textContent}`) })
    })
    const { session, target } = await gestures(page)
    await performAction(session, { kind: "hover", ...target("One") })
    assert.deepEqual(await log(page), ["mouseover One", "mouseenter menu", "mouseenter one", "mouseenter One", "pointermove One"])
    await performAction(session, { kind: "hover", ...target("Two") })
    assert.deepEqual(await log(page),
      ["mouseout One", "mouseleave One", "mouseleave one", "mouseover Two", "mouseenter two", "mouseenter Two", "pointermove Two"])
    // A drag between two elements must not click either of them, or what holds them.
    await page.evaluate(() => document.addEventListener("click", () => (window as any).log.push("click"), true))
    await performAction(session, { kind: "drag", ...target("One"), to: target("Two") })
    assert.equal((await log(page)).includes("click"), false)
  }, engine)

  domTest(`phone gestures on ${engine.name()}: the wheel scrolls what a mouse wheel would`, async page => {
    await page.setContent(`<style>body{margin:0;height:3000px}div{overflow:auto;width:200px;height:100px;scroll-behavior:smooth}</style>
      <div aria-label="List" role="region"><p style="height:300px">Rows</p></div>
      <div aria-label="Strip" role="region"><p style="width:600px">Columns</p></div>
      <div aria-label="Map" role="region"><p style="height:300px">Map</p></div>`)
    await page.evaluate(() => {
      const log: string[] = (window as any).log = []
      document.querySelector('[aria-label="Map"]')!.addEventListener("wheel", event => {
        event.preventDefault()
        log.push(`wheel ${(event as WheelEvent).deltaY}`)
      }, { passive: false })
    })
    const { session, target } = await gestures(page)
    const scroll = (name: string | undefined, x: number, y: number) =>
      performAction(session, { kind: "scroll", delta: { x, y }, ...(name ? { target: target(name) } : {}) })
    const at = () => page.evaluate(() => {
      const [list, strip, map] = Array.from(document.querySelectorAll("div"))
      return [scrollY, list.scrollTop, strip.scrollLeft, map.scrollTop]
    })
    await scroll("List", 0, 50)
    await scroll("Strip", 40, 0)
    assert.deepEqual(await at(), [0, 50, 40, 0])
    await scroll("Map", 0, 60)
    assert.deepEqual(await log(page), ["wheel 60"])
    assert.deepEqual(await at(), [0, 50, 40, 0])
    await scroll(undefined, 0, 100)
    assert.deepEqual(await at(), [100, 50, 40, 0])
    // Aiming brings the list back into view; at its end the wheel chains to the page.
    await scroll("List", 0, 1000)
    await scroll("List", 0, 30)
    const [window, list] = await at()
    assert.equal(list, await page.evaluate(() => { const list = document.querySelector("div")!; return list.scrollHeight - list.clientHeight }))
    assert.equal(window, 30)
  }, engine)

  domTest(`phone gestures on ${engine.name()}: another document receives nothing`, async page => {
    await page.setContent("<button>Old</button>")
    await page.evaluate(() => {
      const log: string[] = (window as any).log = []
      for (const type of ["pointerover", "pointerdown", "pointerup", "click", "wheel"]) window.addEventListener(type, () => log.push(type), true)
    })
    const { send, expectedDocument } = await gestures(page)
    const event = (type: string) => ({ type, x: 10, y: 10, button: "left" })
    for (const proof of [undefined, "stale"]) {
      for (const type of ["mouseMoved", "mousePressed", "mouseReleased"])
        assert.deepEqual((await send({ op: "pointer", expectedDocument: proof, event: event(type) })).result, { refused: true })
      assert.deepEqual((await send({ op: "wheel", expectedDocument: proof,
        event: { type: "mouseWheel", x: 10, y: 10, deltaX: 0, deltaY: 1 } })).result, { refused: true })
    }
    assert.deepEqual(await log(page), [])
    // A press that replaces the page: its release must not reach the replacement.
    await page.evaluate(() => { document.querySelector("button")!.onmousedown = () => {
      const next = document.createElement("html")
      next.innerHTML = "<body><button>New</button></body>"
      document.replaceChild(next, document.documentElement)
    } })
    const press = await send({ op: "pointer", expectedDocument, event: event("mousePressed") })
    assert.deepEqual(press, { document: expectedDocument, result: {} })
    await log(page)
    const release = await send({ op: "pointer", expectedDocument, event: event("mouseReleased") })
    assert.notEqual(release.document, expectedDocument)
    assert.deepEqual(release.result, { refused: true })
    assert.deepEqual(await log(page), [])
  }, engine)

  domTest(`phone gestures on ${engine.name()}: ordinary _blank links navigate once in place while guards stay intact`, async page => {
    const context = page.context()
    context.setDefaultTimeout(5000)
    // Playwright's page.evaluate runs with user activation enabled; match Android's evaluateJavascript.
    await context.addInitScript(() => {
      Object.defineProperty(Navigator.prototype, "userActivation", {
        configurable: true,
        get: () => ({ isActive: false, hasBeenActive: false }),
      })
    })
    await context.addInitScript({ content: readFileSync(new URL("../src/page_js/tab.js", import.meta.url), "utf8") })
    const requests: string[] = []
    const mainRequests: string[] = []
    const popups: Page[] = []
    context.on("page", popup => popups.push(popup))
    const pages: Record<string, string> = {
      "/": `<a target="_blank" href="/end-plain"><span>Plain</span></a>`,
      "/end-plain": `<p>Arrived plain</p><a target="_blank" href="/old" id="rewrite">Rewrite</a>
        <script>
          let n = 0
          document.getElementById("rewrite").onclick = function (e) {
            n++
            const tgt = this.getAttribute("target")
            this.setAttribute("href", "/end-rewrite?n=" + n + "&trusted=" + e.isTrusted + "&active=" + navigator.userActivation.isActive + "&tgt=" + tgt)
          }
        </script>`,
      "/end-rewrite": `<p>Arrived rewrite</p>
        <a target="_blank" href="/never-cancel" onclick="event.preventDefault()">Cancel</a>
        <a target="_blank" href="#kept">Hash</a>`,
      "/base": `<base target="_blank"><a href="#base-hash">BaseHash</a><a href="/end-base">Base</a>`,
      "/end-base": `<p>Arrived base</p>`,
      "/guards": `<input aria-label="Draft">
        <a id="spontaneous-link" target="_blank" href="/spontaneous">Spontaneous</a>
        <a target="_blank" rel="opener" href="/opener-auth">Opener</a>
        <a target="signin" href="/named-auth">Named</a>
        <form method="post" target="_blank" action="/post-auth"><input type="hidden" name="k" value="v"><button type="submit">PostAuth</button></form>
        <a target="_blank" download href="/dl">Download</a>
        <a target="_blank" href="javascript:window.__jsRan=(window.__jsRan||0)+1" onclick="window.__jsClicked=(window.__jsClicked||0)+1">JsLink</a>
        <iframe srcdoc='<a target="_blank" href="https://preview.test/frame-link">FrameLink</a>'></iframe>
        <button onclick="window.open('/script-open', '_blank')">ScriptOpen</button>`,
    }
    await context.route("**/*", route => {
      const request = route.request()
      if (request.resourceType() !== "document") return route.abort()
      const url = new URL(request.url())
      const post = request.postData()
      const line = `${request.method()} ${url.pathname}${url.search}${post ? " " + post : ""}`
      requests.push(line)
      try { if (request.frame() === page.mainFrame()) mainRequests.push(line) } catch { /* popup navigation has no frame yet */ }
      const body = pages[url.pathname] ?? `<p>${url.pathname}</p>`
      return route.fulfill({ contentType: "text/html", body })
    })
    const click = async (name: string) => {
      const current = await gestures(page)
      await performAction(current.session, { kind: "click", ...current.target(name) })
    }

    await page.goto("https://preview.test/")
    await click("Plain")
    await page.waitForURL("https://preview.test/end-plain")
    assert.equal(popups.length, 0)

    await click("Rewrite")
    await page.waitForURL("https://preview.test/end-rewrite?n=1&trusted=false&active=false&tgt=_blank")
    assert.equal(popups.length, 0)

    await click("Cancel")
    await page.waitForTimeout(150)
    assert.equal(page.url(), "https://preview.test/end-rewrite?n=1&trusted=false&active=false&tgt=_blank")
    assert.equal(await page.locator('a[href="/never-cancel"]').getAttribute("target"), "_blank")
    assert.equal(popups.length, 0)

    await click("Hash")
    await page.waitForFunction(() => location.hash === "#kept")
    assert.equal(await page.locator('a[href="#kept"]').getAttribute("target"), "_blank")
    assert.equal(popups.length, 0)

    await page.goto("https://preview.test/base")
    await click("BaseHash")
    await page.waitForFunction(() => location.hash === "#base-hash")
    assert.equal(await page.locator('a[href="#base-hash"]').getAttribute("target"), null)
    assert.equal(popups.length, 0)

    await click("Base")
    await page.waitForURL("https://preview.test/end-base")
    assert.equal(popups.length, 0)

    await page.goto("https://preview.test/guards")
    await page.frameLocator("iframe").locator("a").waitFor()
    await page.getByLabel("Draft").evaluate(el => { (el as HTMLInputElement).value = "keep" })
    const stay = async () => {
      await page.waitForTimeout(150)
      assert.equal(page.url(), "https://preview.test/guards")
      assert.equal(await page.getByLabel("Draft").inputValue(), "keep")
      while (popups.length) await popups.pop()!.close().catch(() => {})
    }

    await page.evaluate(() => (document.getElementById("spontaneous-link") as HTMLAnchorElement).click())
    await stay()
    assert.equal(await page.locator("#spontaneous-link").getAttribute("target"), "_blank")

    await click("Opener")
    await stay()
    assert.equal(await page.locator('a[rel="opener"]').getAttribute("target"), "_blank")

    await click("Named")
    await stay()
    assert.equal(await page.locator('a[target="signin"]').getAttribute("target"), "signin")

    await click("PostAuth")
    await stay()

    await click("Download")
    await stay()
    assert.equal(await page.locator("a[download]").getAttribute("target"), "_blank")

    await click("JsLink")
    await stay()
    assert.equal(await page.evaluate(() => (window as any).__jsClicked), 1)
    assert.equal(await page.evaluate(() => (window as any).__jsRan), undefined)
    assert.equal(await page.locator('a[href^="javascript:"]').getAttribute("target"), "_blank")

    await click("FrameLink")
    await stay()
    assert.equal(await page.frameLocator("iframe").locator("a").getAttribute("target"), "_blank")

    await click("ScriptOpen")
    await stay()

    assert.equal(requests.filter(r => r === "GET /end-plain").length, 1)
    assert.equal(requests.filter(r => r.startsWith("GET /end-rewrite")).length, 1)
    assert.equal(requests.filter(r => r === "GET /end-base").length, 1)
    assert.equal(requests.filter(r => r.includes("/never-cancel")).length, 0)
    assert.equal(requests.filter(r => r === "GET /post-auth").length, 0)
    assert.equal(mainRequests.filter(r => r === "GET /post-auth" || r === "POST /post-auth k=v").length, 0)
    assert.equal(mainRequests.filter(r => r === "GET /spontaneous").length, 0)
    assert.equal(mainRequests.filter(r => r === "GET /script-open").length, 0)
    // Playwright WebKit rejects context.route() fulfillment when offline is true; every non-document request is aborted locally.
  }, engine, false)
}

for (const engine of [chromium, webkit]) {
  domTest(`preview links stay in place while a sign-in POST can reply to its opener (${engine.name()})`, async page => {
    const context = page.context()
    context.setDefaultTimeout(5000)
    await context.addInitScript({ content: readFileSync(new URL("../src/page_js/tab.js", import.meta.url), "utf8") })
    const requests: string[] = []
    await context.route("**/*", route => {
      const request = route.request()
      if (request.resourceType() !== "document") return route.abort()
      const path = new URL(request.url()).pathname
      requests.push(`${request.method()} ${path} ${request.postData() ?? ""}`.trim())
      return route.fulfill({ contentType: "text/html", body: ["/return", "/reply", "/named", "/popup"].includes(path)
        ? `<script>opener.postMessage(location.pathname, "https://preview.test"); window.close()</script>`
        : `<input value="draft"><a href="/link" target="_blank">Link</a>
           <a href="/ordinary">Ordinary</a>
           <a href="https://login.test/reply" rel="opener" target="_blank">Reply</a>
           <button onclick="window.open('/tab', '_blank')">Tab</button>
           <button onclick="open('/inline', '_blank', '')">Inline</button>
           <button onclick="open('https://login.test/popup', '_blank', 'popup')">Popup</button>
           <button onclick="open('https://login.test/named', undefined, '')">Named</button>
           <button onclick="window.open(new window.URL('/private', location.href), '_blank', 'noopener,noreferrer')">Private</button>
           <form method="post" target="_blank" rel="opener" action="https://login.test/return">
             <input type="hidden" name="proof" value="fixture"><button>Sign in</button>
           </form><script>onmessage = e => { if (e.origin === "https://login.test") document.title = e.data }</script>` })
    })
    await page.goto("https://preview.test/")
    await page.getByText("Link").click()
    await page.waitForURL("https://preview.test/link")
    await page.getByText("Ordinary").click({ button: "middle" })
    await page.waitForURL("https://preview.test/ordinary")
    await page.getByText("Link").click({ modifiers: ["ControlOrMeta"] })
    await page.waitForURL("https://preview.test/link")
    await page.getByText("Tab").click()
    await page.waitForURL("https://preview.test/tab")
    await page.getByText("Inline").click()
    await page.waitForURL("https://preview.test/inline")
    await page.getByText("Private").click()
    await page.waitForURL("https://preview.test/private")
    await page.getByRole("textbox").fill("unfinished")
    await page.getByText("Popup").click()
    await page.waitForFunction(() => document.title === "/popup")
    await page.getByText("Named").click()
    await page.waitForFunction(() => document.title === "/named")
    await page.getByText("Reply").click()
    await page.waitForFunction(() => document.title === "/reply")
    await page.getByText("Sign in").click()
    await page.waitForFunction(() => document.title === "/return")
    assert.equal(page.url(), "https://preview.test/private")
    assert.equal(await page.getByRole("textbox").inputValue(), "unfinished")
    assert.deepEqual(requests, [
      "GET /", "GET /link", "GET /ordinary", "GET /link", "GET /tab", "GET /inline", "GET /private",
      "GET /popup", "GET /named", "GET /reply", "POST /return proof=fixture",
    ])
    // Playwright WebKit rejects context.route() fulfillment when offline is true; every non-document request is aborted locally.
  }, engine, false)

  domTest(`trusted clicks stay in place even when userActivation.isActive is cleared (${engine.name()})`, async page => {
    const context = page.context()
    context.setDefaultTimeout(5000)
    await context.addInitScript(() => {
      Object.defineProperty(Navigator.prototype, "userActivation", {
        configurable: true,
        get: () => ({ isActive: false, hasBeenActive: true }),
      })
    })
    await context.addInitScript({ content: readFileSync(new URL("../src/page_js/tab.js", import.meta.url), "utf8") })
    const requests: string[] = []
    await context.route("**/*", route => {
      const request = route.request()
      if (request.resourceType() !== "document") return route.abort()
      const path = new URL(request.url()).pathname
      requests.push(`${request.method()} ${path}`)
      return route.fulfill({
        contentType: "text/html",
        body: `<a href="/link" target="_blank">Link</a>
          <button onclick="window.open('/tab', '_blank')">Tab</button>
          <button id="win-tab">WinTab</button>
          <script>
            window.addEventListener("click", event => {
              if (event.target?.id === "win-tab") window.open("/win-tab", "_blank")
            })
            window.unprompted = () => window.open('/unprompted', '_blank')
          </script>`,
      })
    })
    await page.goto("https://preview.test/")
    await page.getByText("Link").click()
    await page.waitForURL("https://preview.test/link")
    await page.getByText("Tab", { exact: true }).click()
    await page.waitForURL("https://preview.test/tab")
    await page.getByText("WinTab", { exact: true }).click()
    await page.waitForURL("https://preview.test/win-tab")
    // Unprompted script calls must not be rewritten to _self.
    const unprompted = page.waitForEvent("popup", { timeout: 1000 }).catch(() => null)
    await page.evaluate(() => (window as any).unprompted())
    const popup = await unprompted
    if (popup) await popup.close()
    assert.equal(page.url(), "https://preview.test/win-tab")
    assert.deepEqual(requests.slice(0, 4), ["GET /", "GET /link", "GET /tab", "GET /win-tab"])
    // Playwright WebKit rejects context.route() fulfillment when offline is true; every non-document request is aborted locally.
  }, engine, false)
}

for (const engine of ["cdp", "webkit"] as const) {
  domTest(`${engine}: exact-value selection refuses an option repurposed during focus`, async page => {
    for (const change of [false, true]) {
      await page.setContent('<select><option value="a">A</option><option value="b">B</option></select>')
      const observed = await page.evaluate(({ engine, change, reader, source }) => {
        const select = document.querySelector("select")!
        const events: string[] = []
        select.oninput = () => { events.push("input") }
        select.onchange = () => { events.push("change") }
        if (change) select.onfocus = () => { select.options[1].value = "c" }
        let refused = false
        if (engine === "webkit") {
          const send = (request: object) => JSON.parse(new Function("request", reader)(JSON.stringify(request)))
          const tree = send({ op: "tree" })
          const expectedDocument = tree.document
          const node = tree.result.nodes.find((item: SemanticNode) => item.role === "combobox").node
          const { handle } = send({ op: "resolve", node, expectedDocument }).result
          refused = !!send({ op: "call", function: "select-values", handle, args: [["b"]], expectedDocument }).result.exception
        } else {
          try { new Function(`return (${source})`)().call(select, ["b"]) }
          catch (error) {
            if (!/codenomad:(options-changed|no-option)/.test(String(error))) throw error
            refused = true
          }
        }
        return { value: select.value, events, refused }
      }, { engine, change, reader, source: registry["select-values"].source })
      assert.deepEqual(observed, change
        ? { value: "a", events: [], refused: true }
        : { value: "b", events: ["input", "change"], refused: false })
    }
  })
}

domTest("a truncated field read preserves complete Unicode characters", async page => {
  await page.setContent("<input>")
  const value = await page.evaluate(source => {
    const input = document.querySelector("input")!
    input.value = "a".repeat(198) + "🙂x"
    return new Function(`return (${source})`)().call(input) as string
  }, registry["read-value"].source)
  assert.ok(value.endsWith("…") && value.length <= 200)
  assert.doesNotMatch(value, /[\ud800-\udfff]/u)
})

async function tree(page: Page): Promise<SemanticNode[]> {
  return page.evaluate(src => JSON.parse(new Function("request", src)('{"op":"tree"}')).result.nodes, reader)
}

async function wait(page: Page, text: string, gone: boolean) {
  const checkpoint = async () => {}
  const driver = operationDriver("webkit", operation => page.evaluate(({ src, request }) =>
    JSON.parse(new Function("request", src)(request)).result, { src: reader, request: JSON.stringify(operation) }), checkpoint)
  return performAction({ driver, checkpoint, markAutomation: false }, { kind: "wait", text, gone, timeoutMs: 0 })
}

domTest("WebKit wait can read the document after a full 20000-node snapshot", async page => {
  const count = await page.evaluate(src => {
    document.body.innerHTML = "<span></span>".repeat(19_997) + "Ready"
    return JSON.parse(new Function("request", src)('{"op":"tree"}')).result.nodes.length
  }, reader)
  assert.equal(count, 20_000)
  assert.equal((await wait(page, "Ready", false)).found, true)
})

domTest("WebKit keeps the last usable refs after an oversized UTF-8 snapshot", async page => {
  const result = await page.evaluate(src => {
    const read = new Function("request", src)
    document.body.innerHTML = "<button>Save</button><section hidden></section>"
    const button = document.querySelector("button")!
    const panel = document.querySelector("section")!
    panel.textContent = "漢".repeat(3_000_000)
    const before = JSON.parse(read('{"op":"tree"}'))
    const node = before.result.nodes.find((item: SemanticNode) => item.role === "button").node
    const resolve = () => JSON.parse(read(JSON.stringify({ op: "resolve", expectedDocument: before.document, node }))).result.handle
    const original = resolve()
    button.hidden = true
    panel.hidden = false
    let refused = false
    try { read('{"op":"tree"}') }
    catch (error) { refused = /too large/.test(String(error)) }
    button.hidden = false
    panel.hidden = true
    return { refused, retained: !!original && resolve() === original }
  }, reader)
  assert.deepEqual(result, { refused: true, retained: true })
})

domTest("WebKit excludes collapsed details from ancestor names and wait", async page => {
  await page.setContent("<table><tbody><tr><td><details><summary>More</summary>Secret</details></td></tr></tbody></table>")
  const names = async () => (await tree(page)).filter(n => n.role === "row" || n.role === "cell").map(n => n.name)
  assert.deepEqual(await names(), ["More", "More"])
  assert.equal((await wait(page, "Secret", true)).found, false)
  await page.locator("tr").evaluate(el => el.setAttribute("aria-label", "Order"))
  assert.deepEqual(await names(), ["Order", "More"])
  await page.locator("tr").evaluate(el => el.setAttribute("aria-label", ""))
  assert.deepEqual(await names(), ["More", "More"])
  await page.locator("details").evaluate(el => el.setAttribute("open", ""))
  assert.deepEqual(await names(), ["More Secret", "More Secret"])
  assert.equal((await wait(page, "Secret", false)).found, true)
})

domTest("WebKit keeps the referenced name source across collapsed disclosures", async page => {
  await page.setContent(`<div id="d">Order<details><summary>More</summary>Hidden</details></div>
    <button aria-labelledby="d">Wrong</button><input aria-labelledby="d">
    <input aria-describedby="d" aria-label="Delivery">`)
  const controls = async () => (await tree(page)).filter(n => n.role === "button" || n.role === "textbox")
  const before = await controls()
  assert.deepEqual(before.map(n => n.name), ["Order More", "Order More", "Delivery"])
  assert.equal(before[2].description, "Order More")
  assert.equal((await wait(page, "Hidden", true)).found, false)
  await page.locator("details").evaluate(el => el.setAttribute("aria-label", "Options"))
  assert.deepEqual((await controls()).map(n => n.name), ["Order Options", "Order Options", "Delivery"])
  await page.setContent(`<label id="d" for="field">Order<details><summary>More</summary>Hidden</details></label>
    <input id="field"><span id="extra" hidden>Now</span><button aria-labelledby="d extra">Wrong</button>`)
  assert.deepEqual((await controls()).map(n => n.name), ["Order More", "Order More Now"])
})

domTest("WebKit keeps a disclosure's own explicit label in ancestor names", async page => {
  await page.setContent('<table><tr><td><details aria-label="Options"><summary>More</summary>Secret</details></td></tr></table>')
  const nodes = await tree(page)
  assert.deepEqual(nodes.filter(n => n.role === "row" || n.role === "cell" || n.role === "group").map(n => n.name),
    ["Options", "Options", "Options"])
  assert.equal((await wait(page, "Secret", true)).found, false)
})

domTest("WebKit uses the selected option label in ancestor names and wait", async page => {
  await page.setContent('<table><tr><td><select><option label="Blue">Old</option></select></td></tr></table>')
  const names = async () => (await tree(page)).filter(n => n.role === "row" || n.role === "cell" || n.role === "option").map(n => n.name)
  assert.deepEqual(await names(), ["Blue", "Blue", "Blue"])
  assert.equal((await wait(page, "Old", true)).found, false)
  assert.equal((await wait(page, "Blue", false)).found, true)
  await page.locator("select").evaluate(el => el.insertAdjacentHTML("beforeend", "<option>Red</option>"))
  assert.deepEqual(await names(), ["Blue", "Blue", "Blue", "Red"])
  await page.locator("option").first().evaluate(el => el.setAttribute("aria-label", "Azure"))
  assert.deepEqual(await names(), ["Azure", "Azure", "Azure", "Red"])
})

domTest("WebKit reader hides direct text and nested contents of a closed disclosure", async page => {
  await page.setContent("<details><summary>More</summary>Direct<span>Nested</span></details>")
  const names = async () => (await tree(page)).filter(n => n.role === "StaticText").map(n => n.name)
  assert.deepEqual(await names(), ["More"])
  await page.locator("details").evaluate(el => el.setAttribute("open", ""))
  assert.deepEqual(await names(), ["More", "Direct", "Nested"])
})

domTest("WebKit reader uses the displayed option label even before selection", async page => {
  await page.setContent('<select><option>A</option><option label="Blue" value="b">Old</option></select>')
  assert.deepEqual((await tree(page)).filter(n => n.role === "option").map(n => n.name), ["A", "Blue"])
})

domTest("WebKit nonliteral wait separates option labels but joins inline text", async page => {
  await page.setContent('<select><option label="Off">First</option><option label="Line">Second</option></select>')
  assert.equal((await wait(page, "OffLine", true)).found, false)
  assert.equal((await wait(page, "Off Line", false)).found, true)
  await page.setContent("<span>Off</span><span>Line</span>")
  assert.equal((await wait(page, "OffLine", false)).found, true)
})

domTest("WebKit reader keeps a visible control inside a visibility:hidden parent", async page => {
  await page.setContent('<div style="visibility:hidden"><button>Hidden</button><button style="visibility:visible">Shown</button></div>')
  assert.deepEqual((await tree(page)).filter(n => n.role === "button").map(n => n.name), ["Shown"])
})

domTest("WebKit text lookup follows the same visibility and option labels as the tree", async page => {
  await page.setContent(`<details><summary>More</summary>Closed</details>
    <div style="visibility:hidden">Hidden<span style="visibility:visible">Shown</span></div>
    <select><option label="Blue">Old</option></select>`)
  const found = await page.evaluate(src => {
    const read = new Function("request", src)
    const call = (name: string, args: string[], handle?: string) =>
      JSON.parse(read(JSON.stringify({ op: "call", function: name, args, handle }))).result
    const { handle } = call("document-root", [])
    return ["More", "Closed", "Hidden", "Shown", "Blue", "Old"].map(text => call("contains", [text], handle).value)
  }, reader)
  assert.deepEqual(found, [true, false, false, true, true, false])
})

domTest("WebKit reader can switch between two panels that each fit the tree limit", async page => {
  const result = await page.evaluate(src => {
    const read = new Function("request", src)
    const snapshot = () => JSON.parse(read('{"op":"tree"}'))
    const contents = "<span></span>".repeat(10_001)
    document.body.innerHTML = `<section>${contents}</section><section hidden>${contents}</section>`
    const [first, second] = document.querySelectorAll("section")
    const before = snapshot()
    first.hidden = true
    second.hidden = false
    const after = snapshot()
    const node = after.result.nodes.at(-1).node
    first.hidden = false
    let refused = false
    try { snapshot() } catch (error) { refused = /20000 nodes/.test(String(error)) }
    const resolved = JSON.parse(read(JSON.stringify({ op: "resolve", expectedDocument: after.document, node })))
    return {
      count: after.result.nodes.length, sameSize: before.result.nodes.length === after.result.nodes.length,
      distinct: before.result.nodes.at(-1).node !== node, refused, retained: !!resolved.result.handle,
    }
  }, reader)
  assert.ok(result.count >= 10_001 && result.sameSize)
  assert.ok(result.distinct && result.refused && result.retained)
})
