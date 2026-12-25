import { createSignal } from "solid-js"
import { getLogger } from "../lib/logger"

const log = getLogger("api")

const STORAGE_KEY = "codenomad:github:stars"
const CHECKED_AT_KEY = "codenomad:github:stars:checkedAt"
const REPO_API_URL = "https://api.github.com/repos/NeuralNomadsAI/CodeNomad"
// Anonymous GitHub API calls are limited to 60/hour per IP, and VPN/WARP IPs are shared.
const REFRESH_INTERVAL_MS = 24 * 60 * 60 * 1000

function readStoredStars(): number | null {
  if (typeof window === "undefined") return null
  const raw = window.localStorage.getItem(STORAGE_KEY)
  if (!raw) return null
  const value = Number(raw)
  if (!Number.isFinite(value) || value < 0) return null
  return Math.floor(value)
}

function storeStars(value: number): void {
  if (typeof window === "undefined") return
  window.localStorage.setItem(STORAGE_KEY, String(value))
}

function checkedRecently(): boolean {
  if (typeof window === "undefined") return false
  const age = Date.now() - Number(window.localStorage.getItem(CHECKED_AT_KEY))
  return age >= 0 && age < REFRESH_INTERVAL_MS
}

const [githubStars, setGithubStars] = createSignal<number | null>(readStoredStars())

let initialized = false

export async function initGithubStars(): Promise<void> {
  if (initialized) return
  initialized = true

  if (checkedRecently()) return

  try {
    // Recorded before the request so a 403 is not retried on every reload.
    if (typeof window !== "undefined") window.localStorage.setItem(CHECKED_AT_KEY, String(Date.now()))

    const response = await fetch(REPO_API_URL, {
      headers: {
        Accept: "application/vnd.github+json",
      },
    })
    if (!response.ok) {
      throw new Error(`GitHub API returned ${response.status}`)
    }

    const data = (await response.json()) as { stargazers_count?: unknown }
    const next = typeof data.stargazers_count === "number" ? data.stargazers_count : null
    if (next === null || !Number.isFinite(next) || next < 0) {
      return
    }
    const normalized = Math.floor(next)
    setGithubStars(normalized)
    storeStars(normalized)
  } catch (error) {
    log.warn("Failed to fetch GitHub stars", error)
  }
}

export { githubStars }
