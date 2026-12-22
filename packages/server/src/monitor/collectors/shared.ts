import type { ChannelConversation, ChannelMessage, ChannelStatusRow, MonitorAlert } from "../types.js"

/** What every collector hands the service. */
export interface CollectorResult {
  channels: ChannelStatusRow[]
  conversations: ChannelConversation[]
  alerts: MonitorAlert[]
}

export function clip(text: string | null | undefined, max = 280): string | null {
  if (!text) return null
  const trimmed = text.replace(/\s+/g, " ").trim()
  if (!trimmed) return null
  return trimmed.length <= max ? trimmed : `${trimmed.slice(0, max - 1)}…`
}

export function iso(value: number | string | null | undefined): string | null {
  if (value === null || value === undefined || value === "") return null
  const ms = typeof value === "number" ? value : Date.parse(value)
  return Number.isFinite(ms) && ms > 0 ? new Date(ms).toISOString() : null
}

export function textMessages(messages: ChannelMessage[]): ChannelMessage[] {
  return messages.filter((message) => message.content.trim().length > 0)
}
