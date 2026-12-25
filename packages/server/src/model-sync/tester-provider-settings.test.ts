import assert from "node:assert/strict"
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { after, afterEach, before, describe, it } from "node:test"

// resolveApiKey reads auth.json / opencode.json / config.yaml from HOME; keep
// it away from the real ones. These must be set before the dynamic import below.
const home = mkdtempSync(join(tmpdir(), "model-sync-provider-settings-"))
process.env.HOME = home
process.env.XDG_DATA_HOME = join(home, "data")
// Explicit, because Bun's os.homedir() keeps the HOME the process started with.
process.env.CLI_CONFIG = join(home, ".config", "codenomad", "config.json")
delete process.env.OPENCODE_API_KEY
delete process.env.OPENCODE_GO_API_KEY
const originalCwd = process.cwd()
process.chdir(home)
after(() => process.chdir(originalCwd))

// auth.json holds a stale stored login key for both OpenCode providers.
const dataHome = join(home, "data", "opencode")
mkdirSync(dataHome, { recursive: true })
writeFileSync(
  join(dataHome, "auth.json"),
  JSON.stringify({
    opencode: { type: "api", key: "sk-stale-auth-opencode" },
    "opencode-go": { type: "api", key: "sk-stale-auth-go" },
    openrouter: { type: "api", key: "sk-stale-auth-openrouter" },
  }),
)

// The env-settings page persists its variables in config.yaml.
const configDir = join(home, ".config", "codenomad")
mkdirSync(configDir, { recursive: true })
writeFileSync(
  join(configDir, "config.yaml"),
  ["server:", "  environmentVariables:", "    OPENCODE_API_KEY: sk-from-settings-page", ""].join("\n"),
)

let settings: typeof import("./tester-provider-settings")
before(async () => {
  settings = await import("./tester-provider-settings")
})

afterEach(() => {
  delete process.env.OPENCODE_API_KEY
  delete process.env.OPENCODE_GO_API_KEY
})

describe("resolveApiKey precedence", () => {
  it("prefers an explicitly passed key over every other source", () => {
    assert.equal(settings.resolveApiKey("opencode", "sk-explicit"), "sk-explicit")
  })

  it("prefers the env-settings page value over a stale auth.json key", () => {
    // Regression: OPENCODE_API_KEY set in .env / the env-settings page was
    // shadowed by the auth.json login key, so tests kept failing auth.
    assert.equal(settings.resolveApiKey("opencode"), "sk-from-settings-page")
  })

  it("prefers the server process env over auth.json when no settings value exists", () => {
    process.env.OPENROUTER_API_KEY = "sk-from-process-env"
    try {
      assert.equal(settings.resolveApiKey("openrouter"), "sk-from-process-env")
    } finally {
      delete process.env.OPENROUTER_API_KEY
    }
  })

  it("falls back to auth.json when no env var is set anywhere", () => {
    assert.equal(settings.resolveApiKey("openrouter"), "sk-stale-auth-openrouter")
  })

  it("uses the shared OPENCODE_API_KEY env name for OpenCode Go as well", () => {
    // models.dev declares OPENCODE_API_KEY for both opencode and opencode-go,
    // so the settings-page value resolves for Go too (before its own
    // OPENCODE_GO_API_KEY and before the stale auth.json Go key).
    process.env.OPENCODE_GO_API_KEY = "sk-go-process-env"
    try {
      assert.equal(settings.resolveApiKey("opencode-go"), "sk-from-settings-page")
    } finally {
      delete process.env.OPENCODE_GO_API_KEY
    }
  })

  it("returns undefined for a provider with no key anywhere", () => {
    assert.equal(settings.resolveApiKey("nvidia"), undefined)
  })
})
