import { describe, expect, it } from "bun:test"
import { normalizeUltronChannels, normalizeUltronConversations } from "../collectors/ultron.js"
import { normalizeWaChannels, normalizeWaConversations } from "../collectors/wa.js"

describe("channel monitor normalization", () => {
  it("marks ultron down when unreachable", () => {
    const rows = normalizeUltronChannels(null, false)
    expect(rows[0]?.health).toBe("down")
    expect(rows[0]?.source).toBe("ultron")
  })

  it("maps ultron conversations", () => {
    const rows = normalizeUltronConversations({
      conversations: [{ channel_type: "telegram", sender_id: "u1", updated_at: "2026-01-01T00:00:00Z", preview: "hi" }],
    })
    expect(rows[0]?.id).toBe("ultron:telegram:u1")
    expect(rows[0]?.preview).toBe("hi")
  })

  it("maps wa status into channel row", () => {
    const rows = normalizeWaChannels({ engine: { live: true, error: null }, queueAlert: null }, true)
    expect(rows[0]?.health).toBe("up")
  })

  it("maps wa conversations", () => {
    const rows = normalizeWaConversations([
      {
        chat_id: "614@c.us",
        name: "Alex",
        status: "open",
        last_message_text: "ping",
        unread_count: 2,
      },
    ])
    expect(rows[0]?.title).toBe("Alex")
    expect(rows[0]?.unreadCount).toBe(2)
  })
})