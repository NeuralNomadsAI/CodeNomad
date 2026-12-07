import type { Plugin } from "@opencode/plugin"
import { createDeveloperToolTransform } from "../automation-plugin"
import { followPresence } from "../desktop-plugin-presence"

const browserGuideKey = "codenomad.browser"
const browserGuide = `OpenCode's browser skill documents tools.browser.* in Code Mode. The notes below describe CodeNomad's preview.
A session exposes at most one visible preview. tabs.list/open/focus and navigate/back/forward/reload are supported; open and navigate accept credential-free HTTP(S) URLs.
snapshot returns a bounded page accessibility outline with refs; find narrows it by text. screenshot captures the visible preview as PNG.
Refs expire when the document changes, including on navigation or a submission that changes the document.
click, hover, drag, scroll, select, check and wait are supported. console and network diagnostics depend on the preview engine.
fill sets text (including accents) in one call; fill_form batches text, select and check fields. press sends a single key or chord.
In Windows Rune (WebView2), files.upload({tabID, ref, paths}) sets files on a file input. Agent clicks do not open native file pickers.
In Windows Rune (WebView2), evaluate can inspect page state when snapshots are insufficient.
Native clicks and text input produce trusted events. Scripted clicks and value changes lack trusted input events (isTrusted=false); anti-bot checks can detect them and framework-controlled inputs may ignore them.
tabs.open({path}), tabs.close, files.drop, right-click, clipboard shortcuts and snapshot's interactive: true are unsupported.
Refusal messages identify the unsupported operation or option and point to supported alternatives.`

// Definitions follow backend presence. Per-session routing remains authoritative.
export function desktopPlugin(presenceDirectory: string | readonly string[]): Plugin.Plugin {
  return {
    id: "codenomad.automation",
    setup: (ctx) => {
      // Keep inspected host identity across backend restart/presence reconciliation.
      // In-flight native tool snapshots may still finish their reconnect wait.
      const addDeveloperTools = createDeveloperToolTransform()
      return followPresence(presenceDirectory, async () => {
        const tools = await ctx.tool.transform((editor) => {
          addDeveloperTools(editor)
        })
        try {
          const guide = typeof ctx.session?.hook === "function" && typeof ctx.session.instructions?.entry?.put === "function"
            ? await ctx.session.hook("context", async ({ sessionID, system }) => {
              if (system.some(part => part.text.includes(browserGuide))) return
              // The native entry list was already read for this request.
              system.push({ type: "text", text: `<context key="${browserGuideKey}">\n${browserGuide}\n</context>` })
              try {
                await ctx.session.instructions.entry.put({ sessionID, key: browserGuideKey, value: browserGuide },
                  { signal: AbortSignal.timeout(2_000) })
              } catch { /* An advisory entry must not block a model request. */ }
            }) : undefined
          return async () => {
            guide?.dispose()
            await tools.dispose()
          }
        } catch (error) {
          await tools.dispose()
          throw error
        }
      })
    },
  }
}
