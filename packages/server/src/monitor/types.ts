/**
 * Normalized channel monitor model (Ultron, wa, CodeNomad, NomadWorks, OpenCode → single shape).
 */

export type ChannelSource = "ultron" | "wa" | "codenomad" | "nomadworks" | "opencode"

export type ChannelHealth = "up" | "degraded" | "down" | "unknown"

export interface ChannelStatusRow {
  id: string
  source: ChannelSource
  label: string
  health: ChannelHealth
  detail?: string
  lastMessageAt?: string | null
  metadata?: Record<string, unknown>
}

export interface ChannelMessage {
  id: string
  role: "user" | "assistant" | "system" | "merchant" | "customer" | "ai" | "unknown"
  content: string
  at?: string | null
  direction?: "in" | "out"
}

export interface ChannelConversation {
  id: string
  source: ChannelSource
  channel: string
  peerId: string
  title: string
  preview?: string | null
  status?: string | null
  unreadCount?: number
  lastMessageAt?: string | null
  updatedAt?: string | null
}

export interface MonitorAlert {
  id: string
  severity: "info" | "warning" | "error" | "critical"
  code: string
  title: string
  message: string
  at: number
  source?: ChannelSource
}

export interface MonitorSnapshot {
  updatedAt: number
  channels: ChannelStatusRow[]
  conversations: ChannelConversation[]
  alerts: MonitorAlert[]
}

export interface MonitorConversationsResponse {
  conversations: ChannelConversation[]
  updatedAt: number
}

export interface MonitorChannelsResponse {
  channels: ChannelStatusRow[]
  updatedAt: number
}