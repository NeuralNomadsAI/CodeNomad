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
function domTest(name: string, run: (page: Page) => Promise<void>, engine = chromium) {
  test(name, { skip: !existsSync(engine.executablePath()) }, async () => {
    const browser = await engine.launch({ channel: engine === chromium ? "chromium" : undefined, headless: true })
    try { await run(await browser.newPage({ offline: true })) }
    finally { await browser.close() }
  })
}

for (const engine of [chromium, webkit]) {
  domTest(`WebKit reader on ${engine.name()}: only the prepared field receives the text`, async page => {
    await page.setContent(`<input aria-label="Name" value="old"><textarea aria-label="Note" contenteditable></textarea>
      <section tabindex="-1"><div role="textbox" aria-label="Draft" contenteditable>old</div></section>
      <input aria-label="Secret" type="password"><aside></aside><iframe srcdoc="<input aria-label='Child'>"></iframe>`)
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
    // The host can take back the keyboard without changing the DOM's active field.
    beforeInsert = () => page.evaluate(() => {
      document.queryCommandEnabled = () => false
      const field = document.activeElement
      if (field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement) field.setSelectionRange(0, 0)
      else getSelection()!.removeAllRanges()
    })
    assert.equal((await type("Name", "remplacé")).value, "remplacé")
    assert.equal((await type("Name", " à la fin", false)).value, "remplacé à la fin")
    assert.equal((await type("Note", "")).value, "")
    assert.equal((await type("Note", "un\ndeux")).value, "un\ndeux")
    assert.equal((await type("Draft", "été")).value, "été")
    beforeInsert = () => page.focus("section")
    await assert.rejects(type("Draft", "wrong field"), /cannot take focus/)
    assert.equal(await page.innerText("section"), "été")
    beforeInsert = () => page.focus("textarea")
    await assert.rejects(type("Name", "wrong field"), /cannot take focus/)
    assert.equal(await page.inputValue("textarea"), "un\ndeux")
    assert.equal(await page.inputValue("input:first-of-type"), "remplacé à la fin")
    beforeInsert = () => page.locator("input[type=password]").evaluate(el => el.setAttribute("disabled", ""))
    await assert.rejects(type("Secret", "too late"), /disabled/)
    assert.equal(await page.inputValue("input[type=password]"), "privé")
    beforeInsert = () => page.locator("textarea").evaluate(el => el.setAttribute("readonly", ""))
    await assert.rejects(type("Note", "too late"), /read-only/)
    beforeInsert = () => page.locator("input:first-of-type").evaluate(el => el.setAttribute("type", "checkbox"))
    await assert.rejects(type("Name", "too late"), /not a text field/)
    beforeInsert = () => page.locator("[aria-label=Draft]").evaluate(el => el.replaceWith(el.cloneNode(true)))
    await assert.rejects(type("Draft", "replaced"), /no longer in the page/)
    assert.equal(await page.innerText("section"), "été")
  }, engine)
}

domTest("preview links stay in place while a sign-in POST can reply to its opener", async page => {
  const context = page.context()
  context.setDefaultTimeout(5000)
  await context.addInitScript({ content: readFileSync(new URL("../src/page_js/tab.js", import.meta.url), "utf8") })
  const requests: string[] = []
  await context.route("**/*", route => {
    const request = route.request()
    if (request.resourceType() !== "document") return route.abort()
    const path = new URL(request.url()).pathname
    requests.push(`${request.method()} ${path} ${request.postData() ?? ""}`.trim())
    return route.fulfill({ contentType: "text/html", body: path === "/return" || path === "/reply"
      ? `<script>opener.postMessage(location.pathname, "https://preview.test"); window.close()</script>`
      : `<input value="draft"><a href="/link" target="_blank">Link</a>
         <a href="/ordinary">Ordinary</a>
         <a href="https://login.test/reply" rel="opener" target="_blank">Reply</a>
         <button onclick="window.open('/tab', '_blank')">Tab</button>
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
  await page.getByText("Private").click()
  await page.waitForURL("https://preview.test/private")
  await page.getByRole("textbox").fill("unfinished")
  await page.getByText("Reply").click()
  await page.waitForFunction(() => document.title === "/reply")
  await page.getByText("Sign in").click()
  await page.waitForFunction(() => document.title === "/return")
  assert.equal(page.url(), "https://preview.test/private")
  assert.equal(await page.getByRole("textbox").inputValue(), "unfinished")
  assert.deepEqual(requests, [
    "GET /", "GET /link", "GET /ordinary", "GET /link", "GET /tab", "GET /private",
    "GET /reply", "POST /return proof=fixture",
  ])
})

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
