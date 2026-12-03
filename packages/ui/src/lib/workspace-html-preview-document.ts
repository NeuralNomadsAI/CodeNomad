import { OFFLINE_FRAME_CSP, OFFLINE_FRAME_PERMISSIONS, OFFLINE_FRAME_SANDBOX } from "./offline-html-frame"

/** The embedder's policy: frame-src 'none' is what stops the preview frame from navigating itself, even via a script
 * that runs before the first load. A srcdoc document also inherits this policy, so img-src and font-src must carry
 * the shared offline allowances here too, or the intersection would narrow the preview's own policy to 'none'. */
export const PREVIEW_HARNESS_CSP: string =
  "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; frame-src 'none'; base-uri 'none'"

/** Message the preview lead posts to the top window on pagehide, tagged with the render nonce. */
export const PREVIEW_LEAVING_MESSAGE = "codenomad-preview:leaving"

/** Escapes the bytes that could end the srcdoc attribute; & first so the entities introduced below are not escaped twice. */
export function escapeAttribute(value: string): string {
  return value.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll('"', "&quot;")
}

/** Lead script of a preview document: reports pagehide with the render nonce and keeps link clicks inside the page. */
export function previewLead(nonce: string): string {
  // JSON encoding keeps quotes and backslashes intact; replacing "<" keeps no author byte from closing the element.
  const embeddedNonce = JSON.stringify(nonce).replaceAll("<", "\\u003c")
  return `<script>(() => {
  const nonce = ${embeddedNonce}, post = type => top.postMessage({ type, nonce }, "*")
  addEventListener("pagehide", () => post(${JSON.stringify(PREVIEW_LEAVING_MESSAGE)}))
  addEventListener("click", event => {
    const anchor = event.target.closest && event.target.closest("a[href]")
    if (!anchor) return
    event.preventDefault()
    const href = anchor.getAttribute("href") || ""
    if (!href.startsWith("#")) return
    let id = ""
    try { id = decodeURIComponent(href.slice(1)) } catch {}
    const target = id ? document.getElementById(id) || document.getElementsByName(id)[0] : null
    if (target) target.scrollIntoView()
    else scrollTo(0, 0)
  }, true)
})()</script>`
}

/** Inner preview document: lead script, shared offline policy, opaque canvas, then the author bytes. */
export function previewDocument(html: string, nonce: string): string {
  return (
    `<!doctype html><meta charset="utf-8">` +
    previewLead(nonce) +
    `<meta http-equiv="Content-Security-Policy" content="${OFFLINE_FRAME_CSP}">` +
    `<style>:root{background-color:Canvas}</style>` +
    html
  )
}

/** Harness document that mounts a preview document in a second, sealed frame. Carries no script. */
export function previewHarness(document: string): string {
  return (
    `<!doctype html><meta charset="utf-8">` +
    `<meta http-equiv="Content-Security-Policy" content="${PREVIEW_HARNESS_CSP}">` +
    `<style>html,body{margin:0;height:100%;background:Canvas}iframe{display:block;width:100%;height:100%;border:0}</style>` +
    `<iframe sandbox="${OFFLINE_FRAME_SANDBOX}" referrerpolicy="no-referrer" allow="${OFFLINE_FRAME_PERMISSIONS}" srcdoc="${escapeAttribute(document)}"></iframe>`
  )
}
