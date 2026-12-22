import type { messageStorage } from "../message-storage"

export const PAGE_SIZE = 200
export const MESSAGE_BYTES = 16 * 1024 * 1024
export const WINDOW_BYTES = 24 * 1024 * 1024
export const YIELD_EVERY = 64
export const FILTER_SCAN_BATCH = 256
export const FILTER_MAX_SCAN = 16384
export const FILTER_FETCH_BATCH = 32
export const FILTER_FETCH_BATCH_BYTES = 8 * 1024 * 1024

export type MessageStorage = ReturnType<typeof messageStorage>
export type NavigationRow = Record<string, unknown>
export type BlockedResult = { status: "blocked"; reason: "conflict" | "unsupported_storage" }

// Unary `+` disqualifies session_id indexes so SQLite plans `id IN (...)` batches via the primary
// key on un-ANALYZEd databases instead of walking the whole session, while still checking ownership.
export const batchIdWhere = (count: number) => `+session_id=? AND id IN (${Array(count).fill("?").join(",")})`
