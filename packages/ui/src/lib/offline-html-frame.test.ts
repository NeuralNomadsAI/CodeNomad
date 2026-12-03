import assert from "node:assert/strict"
import { test } from "node:test"
import { OFFLINE_FRAME_CSP, OFFLINE_FRAME_PERMISSIONS, OFFLINE_FRAME_SANDBOX, offlineHtmlDocument } from "./offline-html-frame"
import { panelExtensionDocument } from "../components/panel-extensions/frame-document"

test("the offline frame policy is the panel extension policy", () => {
  assert.equal(OFFLINE_FRAME_SANDBOX, "allow-scripts")
  assert.equal(OFFLINE_FRAME_CSP, "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src 'none'; base-uri 'none'; form-action 'none'; frame-src 'none'; object-src 'none'")
  assert.equal(OFFLINE_FRAME_PERMISSIONS, "camera 'none'; microphone 'none'; geolocation 'none'; clipboard-read 'none'; clipboard-write 'none'")
})

test("offlineHtmlDocument puts the policy before the author bytes", () => {
  const html = `<meta http-equiv="Content-Security-Policy" content="script-src https:"><p>Hi</p>`
  assert.equal(offlineHtmlDocument(html), `<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${OFFLINE_FRAME_CSP}">${html}`)
})

test("panel extension documents keep their shape on the shared policy", () => {
  const document = panelExtensionDocument("<p>Panel</p>", "handshake")
  assert.ok(document.startsWith(`<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${OFFLINE_FRAME_CSP}"><script>(() => {`))
  assert.ok(document.endsWith(`</script><p>Panel</p>`))
})
