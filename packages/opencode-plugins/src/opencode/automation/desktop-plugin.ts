import type { Plugin } from "@opencode/plugin"
import { createDeveloperToolTransform } from "../automation-plugin"
import { followPresence } from "../desktop-plugin-presence"

const browserGuideKey = "codenomad.browser"
const legacyOpenGuide = "tabs.list/open and navigate/back/forward/reload are supported; open and navigate accept credential-free HTTP(S) URLs. Use tabs.open({url}) whether or not the conversation is displayed; omit focus."
const availability = `Each desktop window can have at most one native primary preview per session. Direct desktop previews also support up to eight floating child windows (site popups and additional tabs.open({url, focus?}) calls), each with its own tabID, generation and refs. Proxied previews stay single-tab. Across windows, automation prefers an available page, then an active preview, then the window it used most recently.
tabs.list/open/focus/close and navigate/back/forward/reload are supported; open and navigate accept credential-free HTTP(S) URLs. Use tabs.open({url, focus?}) whether or not the conversation is displayed: the first call opens the primary preview, and additional calls on a direct preview open floating child windows where focus controls activation only. tabs.focus focuses a child window or selects the primary tab without switching conversations; tabs.close closes a child window (closing the primary preview is unsupported).`
const guideIntro = "OpenCode's browser skill documents tools.browser.* in Code Mode. The notes below describe CodeNomad's preview."
const guideBody = `snapshot returns a bounded page accessibility outline with refs; find narrows it by text.
Refs expire when the document changes, including on navigation or a submission that changes the document.
Windows Rune (WebView2) supports PNG screenshots and native pointer, wheel, keyboard (press) and text input. macOS and Linux Rune (WebKit) lack those operations but support scripted selection in native HTML select controls.
click uses a script for boxless left-click targets and native select options. fill uses a scripted value setter for controls such as date and color inputs.
Native pointer and text input produce trusted events. Scripted clicks and value setters can emit untrusted events (isTrusted=false), which anti-bot checks can detect and framework-controlled inputs may ignore.
fill sets text (including accents) in one call where supported; fill_form batches text, select and check fields. console and network diagnostics depend on the preview engine.
Windows Rune (WebView2) supports files.upload({tabID, ref, paths}) on a file input ref (up to eight files, 5 MiB total). Agent clicks do not open native file pickers.
evaluate is available in direct Windows Rune (WebView2) previews, for the main page or a live element ref. Proxied previews refuse evaluation, and frameID is unsupported.
wait({selector}) and wait({ref}) use evaluate, so they are unavailable in WebKit and proxied previews. Waits for text, textGone, URL, load and delays do not require evaluate.`
const legacyUnsupported = "tabs.open({path}), navigate({path}), tabs.close, files.drop, right-click, clipboard shortcuts and snapshot's interactive: true are unsupported."
const currentUnsupported = "tabs.open({path}), navigate({path}), tabs.close on the primary preview, files.drop, right-click, clipboard shortcuts and snapshot's interactive: true are unsupported."
const guideFooter = "Refusal messages identify the unsupported operation or option and point to supported alternatives."
const formatGuide = (top: string, unsupported: string) =>
  `${guideIntro}\n${top}\n${guideBody}\n${unsupported}\n${guideFooter}`
const browserGuide = formatGuide(availability, currentUnsupported)

const wrapGuide = (guide: string) => `<context key="${browserGuideKey}">\n${guide}\n</context>`
const guideBlock = wrapGuide(browserGuide)
const previousGuideBlocks = [
  `A session exposes at most one visible preview. tabs.focus only returns that tab; it cannot reveal a hidden preview or switch conversations.
tabs.list/open and navigate/back/forward/reload are supported; open and navigate accept credential-free HTTP(S) URLs. Opening a preview in the background (focus: false) is unavailable.`,
  `A session exposes at most one owned preview, including while its conversation is in the background. tabs.focus only returns that tab; it does not switch conversations.
${legacyOpenGuide}`,
  `Each desktop window can have at most one native preview per session. Across windows, automation prefers an available page, then an active preview, then the window it used most recently. tabs.focus only returns the selected browser tab; it does not switch conversations.
${legacyOpenGuide}`,
].map(previous => wrapGuide(formatGuide(previous, legacyUnsupported)))

// OpenCode renders entries as keyed blocks in the prefix and as system messages
// in chronological history. Those history messages can lack stored metadata.
const guideUpdate = /^(?:The context under "codenomad\.browser" changed and supersedes the previous value:\n)?(<context key="codenomad\.browser">\n[\s\S]*?^<\/context>)$|^The context under "codenomad\.browser" no longer applies\. Disregard it\.$/m

export async function registerBrowserGuide(ctx: Plugin.Context): Promise<() => Promise<void>> {
  const lifetime = new AbortController()
  const putGuide = async (sessionID: Parameters<typeof ctx.session.instructions.entry.put>[0]["sessionID"]) => {
    if (lifetime.signal.aborted) return
    try {
      await ctx.session.instructions.entry.put({ sessionID, key: browserGuideKey, value: browserGuide },
        { signal: AbortSignal.any([lifetime.signal, AbortSignal.timeout(2_000)]) })
    } catch { /* An advisory entry must not block a model request. */ }
  }
  const guide = typeof ctx.session?.hook === "function" && typeof ctx.session.instructions?.entry?.put === "function"
    ? await ctx.session.hook("context", async ({ sessionID, system, messages, options }) => {
      let latest: string | undefined
      let upgrade = false
      const keepLatest = (text: string) => {
        const match = guideUpdate.exec(text)
        if (!match) return text
        if (latest !== undefined) return text.replace(match[0], "").trim()
        latest = match[1] ?? ""
        if (previousGuideBlocks.includes(latest)) {
          upgrade = true
          const previous = latest
          latest = guideBlock
          return text.replace(previous, guideBlock)
        }
        return text
      }
      for (let index = messages.length - 1; index >= 0; index--) {
        const message = messages[index]
        if (message.role !== "system" || !message.content.some(part => part.type === "text" && guideUpdate.test(part.text))) continue
        const content = message.content.slice()
        for (let i = content.length - 1; i >= 0; i--) {
          const part = content[i]
          if (part.type !== "text") continue
          const text = keepLatest(part.text)
          if (text) content[i] = { ...part, text }
          else content.splice(i, 1)
        }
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
      // Claude builds its system prompt from this option, not from late changes to `system`.
      const claude = options.claudeCodeInstructions
      if (typeof claude === "string" && guideUpdate.exec(claude)?.[1] !== (latest ?? guideBlock)) {
        options.claudeCodeInstructions = [claude.replace(guideUpdate, "").trim(), latest ?? guideBlock].filter(Boolean).join("\n\n")
      }
      if (latest === undefined) system.push({ type: "text", text: guideBlock })
      else if (!upgrade) return
      await putGuide(sessionID)
    }) : undefined
  const created = guide && typeof ctx.event?.subscribe === "function" ? (async () => {
    for await (const { data } of ctx.event.subscribe({ types: ["session.created"], signal: lifetime.signal })) {
      if (data.projectID === ctx.location.project.id && data.location.directory === ctx.location.directory
        && data.location.workspaceID === ctx.location.workspaceID) await putGuide(data.sessionID)
    }
  })().catch(() => undefined) : undefined
  return async () => {
    lifetime.abort()
    await created
    await guide?.dispose()
  }
}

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
          const disposeGuide = await registerBrowserGuide(ctx)
          return async () => {
            await disposeGuide()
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
