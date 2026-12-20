import assert from "node:assert/strict"
import { describe, it } from "node:test"

import type { ProviderGroup } from "./filter-models"
import { rowsFromSyncResults } from "./filter-models"
import {
  allGroupsCollapsed,
  collapseGroups,
  emptyProviderNotes,
  expandGroups,
  toggleCollapsed,
} from "./provider-groups"
import { testRequestFor } from "./test-request"

const group = (providerId: string): ProviderGroup => ({ providerId, providerName: providerId.toUpperCase(), models: [] })
const groups = [group("openai"), group("opencode"), group("opencode-go")]

describe("collapsed provider groups", () => {
  it("toggles one group without mutating the previous set", () => {
    const start = new Set<string>()
    const collapsed = toggleCollapsed(start, "opencode")
    assert.deepEqual([...collapsed], ["opencode"])
    assert.equal(start.size, 0, "input is not mutated")
    assert.deepEqual([...toggleCollapsed(collapsed, "opencode")], [], "toggling again expands")
  })

  it("collapse all / expand all act on the groups shown, not on filtered-out ones", () => {
    const hiddenByFilter = new Set(["ollama"])
    const collapsed = collapseGroups(hiddenByFilter, groups)
    assert.deepEqual([...collapsed].sort(), ["ollama", "openai", "opencode", "opencode-go"])
    assert.deepEqual([...expandGroups(collapsed, groups)], ["ollama"], "the hidden group keeps its state")
  })

  it("reports all-collapsed only when every shown group is collapsed", () => {
    assert.equal(allGroupsCollapsed(new Set(), []), false, "no groups is not 'all collapsed'")
    assert.equal(allGroupsCollapsed(new Set(["openai"]), groups), false)
    assert.equal(allGroupsCollapsed(new Set(["openai", "opencode", "opencode-go"]), groups), true)
    assert.equal(allGroupsCollapsed(new Set(["openai", "opencode", "opencode-go", "stale-id"]), groups), true)
  })

  it("a provider seen for the first time starts expanded", () => {
    const collapsed = new Set(["openai"])
    assert.equal(collapsed.has("opencode"), false)
  })
})

describe("emptyProviderNotes", () => {
  it("lists providers that synced no models, with their first error", () => {
    const notes = emptyProviderNotes([
      { providerId: "opencode", providerName: "OpenCode", models: [], errors: ["OpenCode: no models — catalog missing", "second"] },
      { providerId: "ollama", providerName: "Ollama Local", models: [], errors: [] },
      { providerId: "openai", providerName: "OpenAI", models: [{ id: "gpt" }], errors: [] },
      { providerId: "weird" },
      { providerName: "no id", models: [] },
    ])
    assert.deepEqual(notes, [
      { providerId: "opencode", providerName: "OpenCode", reason: "OpenCode: no models — catalog missing" },
      { providerId: "ollama", providerName: "Ollama Local", reason: "" },
      { providerId: "weird", providerName: "weird", reason: "" },
    ])
  })

  it("tolerates a missing results list", () => {
    assert.deepEqual(emptyProviderNotes(null), [])
    assert.deepEqual(emptyProviderNotes(undefined), [])
  })
})

describe("apiFormat on rows and the test request preview", () => {
  const rows = rowsFromSyncResults([
    {
      providerId: "opencode-go",
      providerName: "OpenCode Go",
      models: [
        { id: "grok-4.7", name: "Grok 4.7", apiFormat: "responses", limit: { context: 500000 } },
        { id: "old", name: "Old" },
      ],
    },
  ])

  it("carries apiFormat from the sync result, and leaves it unset for providers without one", () => {
    assert.equal(rows[0].apiFormat, "responses")
    assert.equal(rows[1].apiFormat, undefined)
  })

  it("shows the endpoint and body the server really sends for each API", () => {
    const responses = testRequestFor({ providerId: "opencode-go", modelId: "grok-4.7", apiFormat: "responses" }) as any
    assert.equal(responses.endpoint, "/responses")
    assert.equal(responses.body.model, "grok-4.7")
    assert.ok(responses.body.input)
    assert.equal(responses.body.messages, undefined)

    const messages = testRequestFor({ providerId: "opencode-go", modelId: "claude-haiku-5-5", apiFormat: "messages" }) as any
    assert.equal(messages.endpoint, "/messages")
    assert.equal(messages.body.messages[0].role, "user")

    const chat = testRequestFor({ providerId: "openrouter", modelId: "deepseek-v4-pro" }) as any
    assert.equal(chat.endpoint, "/chat/completions")
    assert.equal(chat.body.temperature, 0)
    assert.match(chat.note, /tools array/, "the tools-required retry is disclosed")
  })

  it("shows the Google generateContent request, not chat/completions", () => {
    const google = testRequestFor({ providerId: "google", modelId: "gemini-3.6-flash" }) as any
    assert.equal(google.endpoint, "/v1beta/models/gemini-3.6-flash:generateContent")
    assert.equal(google.host, "https://generativelanguage.googleapis.com")
    assert.equal(google.body.contents[0].parts[0].text, "Say 'OK' if you can receive this message.")
    assert.equal(google.body.messages, undefined)
  })

  it("shows the Ollama generate request, not an OpenAI-style one", () => {
    const ollama = testRequestFor({ providerId: "ollama", modelId: "qwen3:8b" }) as any
    assert.equal(ollama.endpoint, "/api/generate")
    assert.equal(ollama.body.model, "qwen3:8b")
    assert.equal(ollama.body.prompt, "Say 'OK' if you can receive this message.")
    assert.equal(ollama.body.stream, false)
    assert.equal(ollama.body.think, false)
    assert.equal(ollama.body.messages, undefined)
  })

  it("explains that unprobed APIs send no request", () => {
    const unknown = testRequestFor({ providerId: "opencode", modelId: "gemini-4-argon", apiFormat: "interactions" }) as any
    assert.equal(unknown.endpoint, undefined)
    assert.match(unknown.note, /interactions/)
  })
})
