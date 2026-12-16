import assert from "node:assert/strict"
import { test } from "node:test"
import { registerBrowserGuide } from "./automation/desktop-plugin"

const custom = '<context key="codenomad.browser">\nCustom preview\n</context>'
const removal = 'The context under "codenomad.browser" no longer applies. Disregard it.'

for (const multipart of [false, true]) {
  test(`the latest browser guide removal wins across ${multipart ? "parts" : "messages"}`, async () => {
    const text = (value: string) => ({ type: "text", text: value })
    const messages = (multipart ? [["Before", custom, "Between", removal, "After"]] : [["Before", custom], ["Between", removal, "After"]])
      .map(parts => ({ role: "system", content: parts.map(text) }))
    const request = {
      sessionID: "ses_guide_fixture", messages, system: [text(custom)],
      options: { claudeCodeInstructions: `Keep this instruction\n\n${custom}` },
    }
    let hook!: (input: typeof request) => Promise<void>
    const puts: unknown[] = []
    const dispose = await registerBrowserGuide({ session: {
      hook: async (_kind: string, callback: typeof hook) => { hook = callback; return { dispose() {} } },
      instructions: { entry: { put: async (value: unknown) => { puts.push(value) } } },
    } } as never)
    try {
      await hook(request)
      assert.deepEqual({
        history: messages.flatMap(message => message.content.map(part => part.text)),
        system: request.system, claude: request.options.claudeCodeInstructions, puts,
      }, { history: ["Before", "Between", removal, "After"], system: [], claude: "Keep this instruction", puts: [] })
    } finally { await dispose() }
  })
}
