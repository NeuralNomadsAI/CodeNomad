import assert from "node:assert/strict"
import { readFileSync } from "node:fs"
import test from "node:test"
import { runInNewContext } from "node:vm"

test("WebKit exposes popup intent without changing the opener or tab-only options", () => {
  const source = new URL("../crates/codenomad-desktop-webview/src/webkit-popup.js", import.meta.url)
  const child = {}
  let call
  function open(...args) {
    call = [this, ...args]
    return child
  }
  const window = { open }
  class Document {}
  Document.prototype.open = open
  const document = new Document()
  runInNewContext(readFileSync(source, "utf8"), { window, Document, document })
  for (const [options, expected] of [
    ["noopener,noreferrer", "noopener,noreferrer"],
    ["popup", "popup,toolbar=no"],
    ["width=600,height=800", "width=600,height=800,toolbar=no"],
    ["popup=no,width=600", "popup=no,width=600,toolbar=yes"],
  ]) {
    for (const owner of [window, document]) {
      assert.equal(owner.open("/authorize", "picker", options), child)
      assert.deepEqual(call, [owner, "/authorize", "picker", expected])
    }
  }
  for (const options of [undefined, null]) {
    assert.equal(window.open("/authorize", "picker", options), child)
    assert.deepEqual(call, [window, "/authorize", "picker", options])
    assert.equal(document.open("/authorize", "picker", options), child)
    assert.deepEqual(call, [document, "/authorize", "picker", `${options},toolbar=no`])
  }
  for (const args of [[], ["text/html"], ["text/html", "replace"]]) {
    document.open(...args)
    assert.deepEqual(call, [document, ...args])
  }
  const other = new Document()
  other.open("/authorize", "picker", "popup")
  assert.deepEqual(call, [other, "/authorize", "picker", "popup"])
})
