import { Show, onCleanup, type JSX } from "solid-js"
import { generateUUID } from "../lib/client-identity"
import { OFFLINE_FRAME_PERMISSIONS, OFFLINE_FRAME_SANDBOX } from "../lib/offline-html-frame"
import { PREVIEW_LEAVING_MESSAGE, previewDocument, previewHarness } from "../lib/workspace-html-preview-document"

/** Sealed offline preview of a workspace HTML file. The embedder's harness frame holds the
 * sandboxed page; a page that navigates itself reports pagehide with the render's nonce and
 * sends the reader back to the source. One frame instance per distinct html value. */
export function WorkspaceHtmlPreview(props: { html: string; title: string; onNavigate: () => void }): JSX.Element {
  return <Show keyed when={[props.html]}>{([html]) => {
    const nonce = generateUUID()
    let disposed = false
    const onMessage = (event: MessageEvent) => {
      if (disposed || event.source === window || event.data?.type !== PREVIEW_LEAVING_MESSAGE || event.data?.nonce !== nonce) return
      queueMicrotask(() => { if (!disposed) props.onNavigate() })
    }
    window.addEventListener("message", onMessage)
    onCleanup(() => { disposed = true; window.removeEventListener("message", onMessage) })
    return <iframe class="workspace-html-frame" title={props.title} sandbox={OFFLINE_FRAME_SANDBOX}
      referrerpolicy="no-referrer" allow={OFFLINE_FRAME_PERMISSIONS} srcdoc={previewHarness(previewDocument(html, nonce))} />
  }}</Show>
}
