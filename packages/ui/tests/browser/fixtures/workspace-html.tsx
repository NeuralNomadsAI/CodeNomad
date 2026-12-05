import { createSignal, Show } from "solid-js"
import { render } from "solid-js/web"
import { WorkspaceFileView } from "../../../src/components/workspace-file-view"
import { ConfigProvider, updatePreferences } from "../../../src/stores/preferences"
import { I18nProvider } from "../../../src/lib/i18n"
import { ThemeProvider } from "../../../src/lib/theme"
import { serverApi } from "../../../src/lib/api-client"
import { invalidateFilesystemCaches } from "../../../src/lib/filesystem-events"
import "../../../src/index.css"

serverApi.fetchConfigOwner = async () => ({ settings: { locale: "en" } }) as any
serverApi.patchConfigOwner = async (_owner, patch) => patch as any
serverApi.fetchStateOwner = async () => ({}) as any
let file = "<h1>Report</h1>"
let reads = 0
const writes: string[] = []
serverApi.previewWorkspaceFile = async () => { reads++; return { contents: file, encoding: "utf8" } as any }
serverApi.writeWorkspaceFile = async (_id: string, _path: string, contents: string) => { writes.push(contents) }
// The reader's target identity change remounts it; hold the target in a signal and pass the
// keyed value as a static prop so its identity survives re-renders instead of being rebuilt
// per access, which the reader's target guard would reject.
const [target, setTarget] = createSignal<{ sessionId: string; slug: string; directory: string; path: string }>()
const open = (path: string) => setTarget({ sessionId: "session", slug: "root", directory: "/repo", path })
render(() => <ConfigProvider><I18nProvider><ThemeProvider>
  <main style={{ padding: "16px", "max-width": "1000px", height: "850px", display: "flex", "flex-direction": "column" }}>
    <Show when={target()} keyed>{current =>
      <WorkspaceFileView instanceId="html-preview" target={current} active onClose={() => setTarget(undefined)} />}
    </Show>
  </main>
</ThemeProvider></I18nProvider></ConfigProvider>, document.getElementById("root")!)
void updatePreferences({ locale: "en" })
;(window as any).fixture = {
  file(value: string, name = "report.html") { file = value; open(name) },
  setFile(value: string) { file = value },
  binary() { file = "\u0000\u0001"; open("blob.html") },
  invalidate() { invalidateFilesystemCaches("html-preview") },
  reads: () => reads,
  writes: () => writes,
}
