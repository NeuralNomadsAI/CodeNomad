import assert from "node:assert/strict"
import { test } from "node:test"
import { OFFLINE_FRAME_CSP, OFFLINE_FRAME_PERMISSIONS, OFFLINE_FRAME_SANDBOX } from "./offline-html-frame"
import { PREVIEW_HARNESS_CSP, PREVIEW_LEAVING_MESSAGE, previewDocument, previewHarness, previewLead } from "./workspace-html-preview-document"

test("previewDocument orders doctype, lead, policy, canvas, then the author bytes", () => {
  const document = previewDocument("<p>Report</p>", "nonce-1")
  assert.equal(document, `<!doctype html><meta charset="utf-8">${previewLead("nonce-1")}<meta http-equiv="Content-Security-Policy" content="${OFFLINE_FRAME_CSP}"><style>:root{background-color:Canvas}</style><p>Report</p>`)
})

test("the lead embeds the nonce safely and reports pagehide", () => {
  const lead = previewLead(`a"</script><script>top.pwned=1`)
  assert.equal(lead.startsWith("<script>"), true)
  assert.equal(lead.endsWith("</script>"), true)
  assert.equal(lead.split("<script").length, 2)
  assert.equal(lead.includes("<script>top.pwned=1"), false)
  assert.ok(lead.includes(JSON.stringify(PREVIEW_LEAVING_MESSAGE)))
  assert.equal(lead.includes("addEventListener(\"pagehide\""), true)
  assert.equal(lead.includes("addEventListener(\"click\""), true)
})

test("previewHarness seals navigation and carries no script", () => {
  assert.equal(PREVIEW_HARNESS_CSP, "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; frame-src 'none'; base-uri 'none'")
  const harness = previewHarness(previewDocument("<p>x</p>", "n"))
  assert.ok(harness.startsWith(`<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${PREVIEW_HARNESS_CSP}"><style>html,body{margin:0;height:100%;background:Canvas}iframe{display:block;width:100%;height:100%;border:0}</style>`))
  assert.equal(harness.endsWith(`</iframe>`), true)
  assert.equal(harness.includes("<script"), false)
  assert.ok(harness.includes(`<iframe sandbox="${OFFLINE_FRAME_SANDBOX}" referrerpolicy="no-referrer" allow="${OFFLINE_FRAME_PERMISSIONS}" srcdoc="`))
})

test("previewHarness escapes every author byte that could leave the attribute", () => {
  const payload = `"><script>top.pwned=1</script><iframe srcdoc="x">&lt;`
  const harness = previewHarness(payload)
  const attribute = / srcdoc="([^"]*)"><\/iframe>$/.exec(harness)?.[1]
  assert.ok(attribute)
  assert.equal(attribute!.includes("<"), false)
  assert.equal(attribute!.replaceAll("&quot;", `"`).replaceAll("&lt;", "<").replaceAll("&amp;", "&"), payload)
  assert.equal(harness.split("<iframe").length, 2)
})
