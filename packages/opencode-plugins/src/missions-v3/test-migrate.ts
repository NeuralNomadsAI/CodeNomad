import type { Schema } from "effect"
import type { MissionStorageAdapter } from "./store"

/** Earlier converters wrote no repair marker. */
export function forgetRepair(storage: { data: Map<string, Schema.Json> }) {
  for (const key of [...storage.data.keys()]) if (key.endsWith("_repaired_v2")) storage.data.delete(key)
}

export function createMemoryStorage(): MissionStorageAdapter & { data: Map<string, Schema.Json> } {
  const data = new Map<string, Schema.Json>()
  return {
    data,
    async get(key) {
      return data.get(key)
    },
    async set(key, value) {
      data.set(key, JSON.parse(JSON.stringify(value)) as Schema.Json)
    },
    async remove(key) {
      data.delete(key)
    },
    async scan({ prefix, after, limit = 100 }) {
      const keys = [...data.keys()].filter(k => k.startsWith(prefix) && (!after || k > after)).sort()
      const slice = keys.slice(0, limit)
      const entries = slice.map(key => ({ key, value: data.get(key)! }))
      const next = keys.length > limit ? slice.at(-1) : undefined
      return { entries, ...(next ? { next } : {}) }
    },
  }
}
