import assert from "node:assert/strict"
import { readFileSync } from "node:fs"
import test from "node:test"
import { runInNewContext } from "node:vm"

test("WebKit exposes popup intent without changing the opener or tab-only options", () => {
  const source = new URL("../crates/codenomad-desktop-webview/src/webkit-popup.js", import.meta.url)
  const child = {}
  let features
  const window = {
    open(url, name, options) {
      assert.equal(this, window)
      assert.equal(url, "/authorize")
      assert.equal(name, "picker")
      features = options
      return child
    },
  }
  runInNewContext(readFileSync(source, "utf8"), { window })
  for (const [options, expected] of [
    [undefined, undefined],
    ["noopener,noreferrer", "noopener,noreferrer"],
    ["popup", "popup,toolbar=no"],
    ["width=600,height=800", "width=600,height=800,toolbar=no"],
    ["popup=no,width=600", "popup=no,width=600,toolbar=yes"],
  ]) {
    assert.equal(window.open("/authorize", "picker", options), child)
    assert.equal(features, expected)
  }
})
