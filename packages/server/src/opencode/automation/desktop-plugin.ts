import type { Plugin } from "@opencode/plugin"
import { createDeveloperToolTransform } from "../automation-plugin"
import { followPresence } from "../desktop-plugin-presence"

const browserGuideKey = "codenomad.browser"
const browserGuide = `OpenCode's browser skill documents tools.browser.* in Code Mode. The notes below describe CodeNomad's preview.
A session exposes at most one visible preview. tabs.focus only returns that tab; it cannot reveal a hidden preview or switch conversations.
tabs.list/open and navigate/back/forward/reload are supported; open and navigate accept credential-free HTTP(S) URLs.
snapshot returns a bounded page accessibility outline with refs; find narrows it by text.
Refs expire when the document changes, including on navigation or a submission that changes the document.
Windows Rune (WebView2) supports PNG screenshots and native pointer, wheel, keyboard (press) and text input. macOS and Linux Rune (WebKit) lack those operations but support scripted selection in native HTML select controls.
click uses a script for boxless left-click targets and native select options. fill uses a scripted value setter for controls such as date and color inputs.
Native pointer and text input produce trusted events. Scripted clicks and value setters can emit untrusted events (isTrusted=false), which anti-bot checks can detect and framework-controlled inputs may ignore.
fill sets text (including accents) in one call where supported; fill_form batches text, select and check fields. console and network diagnostics depend on the preview engine.
Windows Rune (WebView2) supports files.upload({tabID, ref, paths}) on file inputs and evaluate for page inspection. Agent clicks do not open native file pickers.
tabs.open({path}), navigate({path}), tabs.close, files.drop, right-click, clipboard shortcuts and snapshot's interactive: true are unsupported.
Refusal messages identify the unsupported operation or option and point to supported alternatives.`

// OpenCode renders entries as keyed blocks in the prefix and as system messages
// in chronological history. Those history messages can lack stored metadata.
const guideUpdate = /^(?:The context under "codenomad\.browser" changed and supersedes the previous value:\n)?<context key="codenomad\.browser">\n[\s\S]*?^<\/context>$|^The context under "codenomad\.browser" no longer applies\. Disregard it\.$/m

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
            ? await ctx.session.hook("context", async ({ sessionID, system, messages }) => {
              let seen = false
              const keepLatest = (text: string) => {
                if (!guideUpdate.test(text)) return text
                if (seen) return text.replace(guideUpdate, "").trim()
                seen = true
                return text
              }
              for (let index = messages.length - 1; index >= 0; index--) {
                const message = messages[index]
                if (message.role !== "system" || !message.content.some(part => part.type === "text" && guideUpdate.test(part.text))) continue
                const content = message.content
                  .map(part => part.type === "text" ? { ...part, text: keepLatest(part.text) } : part)
                  .filter(part => part.type !== "text" || part.text !== "")
                if (content.length || message.tools) messages[index] = { ...message, content }
                else messages.splice(index, 1)
              }
              for (let index = system.length - 1; index >= 0; index--) {
                const part = system[index]
                const text = keepLatest(part.text)
                if (text === part.text) continue
                if (text) system[index] = { ...part, text }
                else system.splice(index, 1)
              }
              if (seen) return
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
