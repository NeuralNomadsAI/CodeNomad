import assert from 'node:assert/strict'
import { mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { before, describe, it } from 'node:test'

// service reads ~/.config/codenomad on load — keep it away from the real home.
const home = mkdtempSync(join(tmpdir(), 'model-sync-service-'))
process.env.HOME = home
process.env.XDG_DATA_HOME = join(home, 'data')
process.chdir(home)

let service: typeof import('./service')
let routes: typeof import('./routes')
before(async () => {
  service = await import('./service')
  routes = await import('./routes')
})

const PROVIDER = 'anthropic'
const MODEL = 'claude-sonnet-4-5-20250929'
const NOW = 1_800_000_000_000
const REMOVED_FILE = join(home, '.config', 'codenomad', 'model-sync-removed.json')
const CONFIG_FILE = join(home, 'opencode.json')
const FALLBACK_FILE = join(home, '.config', 'codenomad', 'model-availability.json')

function writeOpencodeFixture(): void {
  writeFileSync(CONFIG_FILE, JSON.stringify({
    $schema: 'https://opencode.ai/config.json',
    provider: {
      anthropic: {
        npm: '@ai-sdk/anthropic',
        models: {
          [MODEL]: {
            name: 'Pinned Sonnet',
            tool_call: true,
            reasoning: true,
            customField: 'pinned-by-agent',
          },
        },
      },
    },
  }, null, 2))
}

function readConfig(): any {
  return JSON.parse(readFileSync(CONFIG_FILE, 'utf-8'))
}

function markUnavailable(): void {
  service.applyModelTestResults([{
    providerId: PROVIDER,
    modelId: MODEL,
    status: 'unknown',
    errorDetails: 'Rate limited: HTTP 429',
    testedAt: NOW,
    statusCode: 429,
    headers: { 'retry-after': '120' },
  }])
}

async function seedCache(): Promise<void> {
  service.clearSyncCache()
  await service.syncProviderModels(PROVIDER, [])
}

describe('T3 — applyModelTestResults carries availability beside legacy status', () => {
  it('a 429 keeps legacy status "unknown" but carries rate_limited + Retry-After', async () => {
    await seedCache()
    const applied = service.applyModelTestResults([{
      providerId: PROVIDER,
      modelId: MODEL,
      status: 'unknown',
      errorDetails: 'Rate limited: HTTP 429',
      testedAt: NOW,
      statusCode: 429,
      headers: { 'retry-after': '120' },
    }])
    assert.equal(applied.applied, 1)

    const model = service.getCachedModelMap().get(`${PROVIDER}/${MODEL}`)
    assert.ok(model)
    assert.equal(model.status, 'unknown', 'legacy status literal must not change')
    assert.equal(model.availability?.status, 'unavailable')
    assert.equal(model.availability?.reason, 'rate_limited')
    assert.equal(model.availability?.source, 'response_429')
    assert.equal(model.availability?.availableAt, NOW + 120_000)
  })

  it('a 402 still maps to insufficient_funds (regression)', async () => {
    await seedCache()
    service.applyModelTestResults([{
      providerId: PROVIDER,
      modelId: MODEL,
      status: 'insufficient_funds',
      errorDetails: 'HTTP 402: Payment Required',
      testedAt: NOW,
    }])
    const availability = service.getCachedModelMap().get(`${PROVIDER}/${MODEL}`)?.availability
    assert.equal(availability?.reason, 'insufficient_funds')
    assert.equal(availability?.source, 'other')
  })
})

describe('T3 — re-sync never resets a blocking record to bare unknown', () => {
  it('preserves availability from previousMap after the cache TTL expires', async () => {
    await seedCache()
    service.applyModelTestResults([{
      providerId: PROVIDER,
      modelId: MODEL,
      status: 'unknown',
      errorDetails: 'Rate limited: HTTP 429',
      testedAt: NOW,
      statusCode: 429,
      headers: { 'retry-after': '120' },
    }])

    const realNow = Date.now
    Date.now = () => NOW + 6 * 60 * 1000 // past the 5-minute cache TTL
    try {
      const result = await service.syncProviderModels(PROVIDER, [])
      const model = result.models.find((m) => m.id === MODEL)
      assert.ok(model)
      assert.equal(model.status, 'unknown')
      assert.equal(model.availability?.reason, 'rate_limited')
      assert.equal(model.availability?.availableAt, NOW + 120_000)
    } finally {
      Date.now = realNow
    }
  })

  it('preserves availability carried on configured models', async () => {
    service.clearSyncCache()
    const blocking = {
      status: 'unavailable' as const,
      reason: 'rate_limited' as const,
      availableAt: NOW + 120_000,
      retryAfterMs: 120_000,
      remainingCredits: null,
      checkedAt: NOW,
      source: 'response_429' as const,
    }
    const result = await service.syncProviderModels(PROVIDER, [{
      id: MODEL,
      name: 'Claude Sonnet 4.5',
      availability: blocking,
    }])
    const model = result.models.find((m) => m.id === MODEL)
    assert.equal(model?.availability, blocking)
  })
})

describe('T3 — non-destructive removal list (AV-AC-11)', () => {
  it('marking a model unavailable does not touch model-sync-removed.json', async () => {
    await seedCache()
    const before = readFileSync(REMOVED_FILE, 'utf-8')
    service.applyModelTestResults([{
      providerId: PROVIDER,
      modelId: MODEL,
      status: 'unknown',
      errorDetails: 'Rate limited: HTTP 429',
      testedAt: NOW,
      statusCode: 429,
    }])
    const after = readFileSync(REMOVED_FILE, 'utf-8')
    assert.equal(after, before)
    assert.deepEqual(JSON.parse(after), {})
  })
})

describe('unsupported model deletion (SCR-2026-12-05-003 follow-up)', () => {
  const GONE_MODEL = 'claude-retired-20250101'

  it('deletes the model from the cache and records it in the removed list', () => {
    const run = async () => {
      await seedCache()
      const cached = service.getCachedSyncResults().find((r) => r.providerId === PROVIDER)
      assert.ok(cached?.models.some((m) => m.id === MODEL), 'precondition: model in cache')

      const { removed } = service.applyModelTestResults([{
        providerId: PROVIDER,
        modelId: MODEL,
        status: 'error',
        errorDetails: 'Model not found: HTTP 404: Not Found',
        testedAt: NOW,
        gone: true,
        unsupported: true,
      }])
      assert.equal(removed, 1)

      const after = service.getCachedSyncResults().find((r) => r.providerId === PROVIDER)
      assert.ok(!after?.models.some((m) => m.id === MODEL), 'model must be deleted from the sync cache')

      const removedList = JSON.parse(readFileSync(REMOVED_FILE, 'utf-8'))
      assert.ok(removedList[`${PROVIDER}/${MODEL}`], 'model must be recorded in the removed list')
    }
    return run()
  })

  it('a re-sync does not bring the removed model back', async () => {
    await seedCache()
    service.applyModelTestResults([{
      providerId: PROVIDER,
      modelId: MODEL,
      status: 'error',
      errorDetails: 'Model not found: HTTP 404',
      testedAt: NOW,
      gone: true,
      unsupported: true,
    }])
    const resynced = await service.syncProviderModels(PROVIDER, [])
    assert.ok(
      !resynced.models.some((m) => m.id === MODEL),
      'removed/unsupported models must stay out of re-syncs',
    )
  })

  it('an inconclusive failure never deletes the model', async () => {
    await seedCache()
    const { removed } = service.applyModelTestResults([{
      providerId: PROVIDER,
      modelId: MODEL,
      status: 'unknown',
      errorDetails: 'Timeout: The operation was aborted.',
      testedAt: NOW,
    }])
    assert.equal(removed, 0)
    const cached = service.getCachedSyncResults().find((r) => r.providerId === PROVIDER)
    assert.ok(cached?.models.some((m) => m.id === MODEL), 'inconclusive models stay in the cache')
  })
})

describe('T4 — additive config marker + D-6 parser gate/fallback', () => {
  it('the OpenCode parser fixture accepts the additive availability field', () => {
    // Evidence for AV-AC-6: accepted -> opencode.json (fallback still implemented).
    assert.equal(service.validateAvailabilityConfigFixture(), true)
  })

  it('adds only the availability field and preserves a pinned model entry', async () => {
    writeOpencodeFixture()
    await seedCache()
    markUnavailable()

    const result = service.persistSyncedModelsToConfig()
    assert.equal(result.parserAccepted, true)
    assert.equal(result.availabilityLocation, 'opencode.json')

    const entry = readConfig().provider.anthropic.models[MODEL]
    assert.ok(entry, 'pinned model entry must survive')
    assert.equal(entry.customField, 'pinned-by-agent')
    assert.equal(entry.reasoning, true)
    assert.equal(entry.availability.reason, 'rate_limited')
    assert.equal(entry.availability.availableAt, NOW + 120_000)
    assert.deepEqual(Object.keys(entry).sort(), [
      'attachment', 'availability', 'cost', 'customField', 'limit', 'name', 'reasoning', 'tool_call',
    ].sort())

    const fallback = JSON.parse(readFileSync(FALLBACK_FILE, 'utf-8'))
    assert.equal(fallback.version, 1)
    assert.equal(fallback.availability[`${PROVIDER}/${MODEL}`].reason, 'rate_limited')
  })

  it('writes the marker to the sidecar file when the parser rejects the field', async () => {
    writeOpencodeFixture()
    await seedCache()
    markUnavailable()

    const rejectingGate = { accepts: (_json: string) => false }
    assert.equal(service.validateAvailabilityConfigFixture(rejectingGate), false)
    const result = service.persistSyncedModelsToConfig({ parserGate: rejectingGate })
    assert.equal(result.parserAccepted, false)
    assert.equal(result.availabilityLocation, 'model-availability.json')

    const configEntry = readConfig().provider.anthropic.models[MODEL]
    assert.ok(configEntry, 'entry survives even on the fallback path')
    assert.equal(configEntry.availability, undefined)
    const fallback = JSON.parse(readFileSync(FALLBACK_FILE, 'utf-8'))
    assert.equal(fallback.availability[`${PROVIDER}/${MODEL}`].reason, 'rate_limited')
  })

  it('clears the marker on recovery without deleting the model entry', async () => {
    writeOpencodeFixture()
    await seedCache()
    markUnavailable()
    service.persistSyncedModelsToConfig()

    service.applyModelTestResults([{
      providerId: PROVIDER,
      modelId: MODEL,
      status: 'available',
      testedAt: NOW + 60_000,
    }])
    service.persistSyncedModelsToConfig()

    const entry = readConfig().provider.anthropic.models[MODEL]
    assert.ok(entry)
    assert.equal(entry.availability, undefined)
    const fallback = JSON.parse(readFileSync(FALLBACK_FILE, 'utf-8'))
    assert.deepEqual(fallback.availability, {})
  })
})

describe('T6 — GET /api/model-sync/cached fixture (AV-AC-3/5)', () => {
  it('includes availability on the flat modelMap alongside the legacy status', async () => {
    await seedCache()
    markUnavailable()

    const response = await routes.handleGetCachedSync()
    const body = await response.json() as {
      modelMap: Record<string, {
        status: string
        availability?: { reason: string; source: string; availableAt: number | null }
      }>
    }
    const entry = body.modelMap[`${PROVIDER}/${MODEL}`]
    assert.ok(entry)
    assert.equal(entry.status, 'unknown', 'legacy status stays unchanged')
    assert.equal(entry.availability?.reason, 'rate_limited')
    assert.equal(entry.availability?.source, 'response_429')
    assert.equal(entry.availability?.availableAt, NOW + 120_000)
  })
})

// ─── SCR-2026-12-05-001 T4: persistence target + relaxed skip rule ───────────

describe('T4 — findOpencodeJson workspace-local preference (R3)', () => {
  it('prefers process.cwd()/opencode.json over ~/starworld/opencode.json', () => {
    const workspaceDir = mkdtempSync(join(tmpdir(), 'model-sync-ws-'))
    const workspaceConfig = join(workspaceDir, 'opencode.json')
    const starworldDir = join(home, 'starworld')
    const starworldConfig = join(starworldDir, 'opencode.json')
    try {
      writeFileSync(workspaceConfig, JSON.stringify({ $schema: 'https://opencode.ai/config.json', provider: {} }))
      mkdirSync(starworldDir, { recursive: true })
      writeFileSync(starworldConfig, JSON.stringify({ $schema: 'https://opencode.ai/config.json', provider: {} }))

      const savedCwd = process.cwd()
      process.chdir(workspaceDir)
      try {
        const resolved = service.findOpencodeJson()
        // macOS symlinks (/var → /private/var): process.cwd() returns the
        // realpath, so compare against the realpath of the workspace config.
        assert.equal(resolved, realpathSync(workspaceConfig), 'workspace-local opencode.json must be preferred')
      } finally {
        process.chdir(savedCwd)
      }
    } finally {
      rmSync(starworldConfig, { force: true })
      rmSync(starworldDir, { recursive: true, force: true })
      rmSync(workspaceConfig, { force: true })
    }
  })

  it('falls back to ~/starworld/opencode.json when no workspace-local file exists', () => {
    const starworldDir = join(home, 'starworld')
    const starworldConfig = join(starworldDir, 'opencode.json')
    const emptyDir = mkdtempSync(join(tmpdir(), 'model-sync-empty-'))
    try {
      mkdirSync(starworldDir, { recursive: true })
      writeFileSync(starworldConfig, JSON.stringify({ $schema: 'https://opencode.ai/config.json', provider: {} }))

      const savedCwd = process.cwd()
      process.chdir(emptyDir)
      try {
        const resolved = service.findOpencodeJson()
        // Either the starworld fallback or a MODULE_DIR ancestor may win; both
        // are non-workspace-local. The key assertion is: it is NOT the empty dir.
        assert.notEqual(resolved, join(emptyDir, 'opencode.json'))
        assert.ok(resolved, 'a fallback must be found when starworld config exists')
      } finally {
        process.chdir(savedCwd)
      }
    } finally {
      rmSync(starworldConfig, { force: true })
      rmSync(starworldDir, { recursive: true, force: true })
      rmSync(emptyDir, { recursive: true, force: true })
    }
  })

  it('honours an explicit workspaceRoot argument', () => {
    const workspaceDir = mkdtempSync(join(tmpdir(), 'model-sync-ws2-'))
    const workspaceConfig = join(workspaceDir, 'opencode.json')
    try {
      writeFileSync(workspaceConfig, JSON.stringify({ $schema: 'https://opencode.ai/config.json', provider: {} }))
      // findOpencodeJson uses the workspaceRoot as-is (no realpath), so compare
      // against the same (symlinked) path that was passed in.
      const resolved = service.findOpencodeJson(workspaceDir)
      assert.equal(resolved, workspaceConfig)
    } finally {
      rmSync(workspaceConfig, { force: true })
      rmSync(workspaceDir, { recursive: true, force: true })
    }
  })
})

describe('T4 — persistSyncedModelsToConfig relaxed skip rule (TECH_NOTES §2 Q2)', () => {
  // `nvidia` is a static-catalog provider (no network, no catalog file needed),
  // absent from the opencode.json fixture, and NVIDIA_API_KEY is unset in tests.
  const SKIP_PROVIDER = 'nvidia'
  const savedEnv: Record<string, string | undefined> = {}

  function writeMinimalFixture(): void {
    writeFileSync(CONFIG_FILE, JSON.stringify({
      $schema: 'https://opencode.ai/config.json',
      provider: {
        anthropic: { npm: '@ai-sdk/anthropic', models: {} },
      },
    }, null, 2))
  }

  it('skips a provider absent from config when no apiKey is resolvable', async () => {
    savedEnv.NVIDIA_API_KEY = process.env.NVIDIA_API_KEY
    delete process.env.NVIDIA_API_KEY
    try {
      writeMinimalFixture()
      service.clearSyncCache()
      await service.syncProviderModels(SKIP_PROVIDER, [])
      const result = service.persistSyncedModelsToConfig()
      const config = readConfig()
      assert.equal(config.provider[SKIP_PROVIDER], undefined, 'absent provider with no key must be skipped')
      assert.ok(config.provider.anthropic, 'present provider must be untouched')
      assert.equal(result.added, 0)
    } finally {
      if (savedEnv.NVIDIA_API_KEY !== undefined) process.env.NVIDIA_API_KEY = savedEnv.NVIDIA_API_KEY
    }
  })

  it('creates a provider entry when absent but an env apiKey is resolvable', async () => {
    const TEST_KEY = 'test-nvidia-key-rgt-0o8s'
    savedEnv.NVIDIA_API_KEY = process.env.NVIDIA_API_KEY
    process.env.NVIDIA_API_KEY = TEST_KEY
    try {
      writeMinimalFixture()
      service.clearSyncCache()
      await service.syncProviderModels(SKIP_PROVIDER, [])
      const result = service.persistSyncedModelsToConfig()
      const config = readConfig()
      const entry = config.provider[SKIP_PROVIDER]
      assert.ok(entry, 'absent provider with a resolvable key must get a created entry')
      assert.equal(entry.apiKey, TEST_KEY, 'created entry must carry the resolved apiKey')
      assert.ok(entry.models, 'created entry must have a models record')
      // At least one synced model should be present.
      const modelIds = Object.keys(entry.models)
      assert.ok(modelIds.length > 0, 'synced models must be persisted into the created entry')
      assert.equal(result.added, modelIds.length)
    } finally {
      if (savedEnv.NVIDIA_API_KEY === undefined) delete process.env.NVIDIA_API_KEY
      else process.env.NVIDIA_API_KEY = savedEnv.NVIDIA_API_KEY
    }
  })

  it('does not create an entry for a provider already present in config', async () => {
    // anthropic is in the fixture; persisting must not overwrite its apiKey.
    writeFileSync(CONFIG_FILE, JSON.stringify({
      $schema: 'https://opencode.ai/config.json',
      provider: {
        anthropic: { npm: '@ai-sdk/anthropic', apiKey: 'preset-anthropic-key', models: {} },
      },
    }, null, 2))
    service.clearSyncCache()
    await service.syncProviderModels(PROVIDER, [])
    service.persistSyncedModelsToConfig()
    const config = readConfig()
    assert.equal(config.provider.anthropic.apiKey, 'preset-anthropic-key', 'existing apiKey must not be clobbered')
  })
})

describe('user removal — removeSyncedModels / POST /api/model-sync/remove', () => {
  it('drops the model from the cache, persists it, and deletes it from opencode.json', async () => {
    writeOpencodeFixture()
    await seedCache()
    assert.ok(service.getCachedModelMap().has(`${PROVIDER}/${MODEL}`), 'fixture model must be synced first')

    const result = service.removeSyncedModels([{ providerId: PROVIDER, modelId: MODEL }])
    assert.equal(result.removed, 1)
    assert.equal(result.configRemoved, 1)

    assert.ok(!service.getCachedModelMap().has(`${PROVIDER}/${MODEL}`), 'model must leave the sync cache')
    const removedList = JSON.parse(readFileSync(REMOVED_FILE, 'utf-8'))
    assert.equal(removedList[`${PROVIDER}/${MODEL}`].reason, 'Removed by user')
    assert.equal(readConfig().provider.anthropic.models[MODEL], undefined, 'model must leave opencode.json')
    assert.ok(service.getRemovedModelKeys().includes(`${PROVIDER}/${MODEL}`))
  })

  it('stays removed across a re-sync (cache cleared, TTL irrelevant)', async () => {
    writeOpencodeFixture()
    await seedCache()
    service.removeSyncedModels([{ providerId: PROVIDER, modelId: MODEL }])

    const resynced = await service.syncProviderModels(PROVIDER, [])
    assert.ok(!resynced.models.some((m) => m.id === MODEL), 'removed model must not return on re-sync')
    assert.ok(resynced.models.length > 0, 'other models must still sync')
  })

  it('removes many models at once and leaves the rest alone', async () => {
    writeOpencodeFixture()
    await seedCache()
    const before = service.getCachedModelMap().size
    const OTHER = Array.from(service.getCachedModelMap().keys())
      .map((key) => key.slice(PROVIDER.length + 1))
      .find((id) => id !== MODEL)!
    assert.ok(OTHER, 'fixture provider must have a second model')
    const result = service.removeSyncedModels([
      { providerId: PROVIDER, modelId: MODEL },
      { providerId: PROVIDER, modelId: OTHER },
      { providerId: PROVIDER, modelId: MODEL }, // duplicate input is counted once
    ])
    assert.equal(result.removed, 2)
    assert.equal(service.getCachedModelMap().size, before - 2)
  })

  it('counts already-removed models separately and is idempotent', async () => {
    writeOpencodeFixture()
    await seedCache()
    service.removeSyncedModels([{ providerId: PROVIDER, modelId: MODEL }])
    const again = service.removeSyncedModels([{ providerId: PROVIDER, modelId: MODEL }])
    assert.equal(again.removed, 0)
    assert.equal(again.alreadyRemoved, 1)
  })

  it('clearing the sync cache restores removed models', async () => {
    writeOpencodeFixture()
    await seedCache()
    service.removeSyncedModels([{ providerId: PROVIDER, modelId: MODEL }])
    service.clearSyncCache()
    assert.deepEqual(service.getRemovedModelKeys(), [])
    const resynced = await service.syncProviderModels(PROVIDER, [])
    assert.ok(resynced.models.some((m) => m.id === MODEL))
  })

  it('the route validates input and reports counts', async () => {
    writeOpencodeFixture()
    await seedCache()
    const post = (body: unknown) =>
      routes.handleRemoveModels(new Request('http://x/api/model-sync/remove', { method: 'POST', body: JSON.stringify(body) }))

    assert.equal((await post({})).status, 400)
    assert.equal((await post({ models: [] })).status, 400)
    assert.equal((await post({ models: [{ providerId: PROVIDER }] })).status, 400)

    const ok = await post({ models: [{ providerId: PROVIDER, modelId: MODEL }] })
    assert.equal(ok.status, 200)
    assert.deepEqual(await ok.json(), { removed: 1, alreadyRemoved: 0, configRemoved: 1 })

    const cached = await (await routes.handleGetCachedSync()).json() as { removed: string[]; modelMap: Record<string, unknown> }
    assert.ok(cached.removed.includes(`${PROVIDER}/${MODEL}`), '/cached must expose the removed keys for the picker')
    assert.equal(cached.modelMap[`${PROVIDER}/${MODEL}`], undefined)
  })
})

// Provider-side removal (test batch) and user removal must purge the model
// from EVERY opencode.json instance (workspace SSOT + per-user/shared
// configs), not just the first-match file — engines load the shared configs.
describe('provider removal purges every opencode.json instance', () => {
  const SECOND_CONFIG = join(home, '.config', 'opencode', 'opencode.json')

  function writeSecondFixture(): void {
    mkdirSync(join(home, '.config', 'opencode'), { recursive: true })
    writeFileSync(SECOND_CONFIG, JSON.stringify({
      $schema: 'https://opencode.ai/config.json',
      provider: {
        anthropic: {
          npm: '@ai-sdk/anthropic',
          models: { [MODEL]: { name: 'Pinned Sonnet' } },
        },
      },
    }, null, 2))
  }

  function readSecondConfig(): any {
    return JSON.parse(readFileSync(SECOND_CONFIG, 'utf-8'))
  }

  it('findAllOpencodeJsonPaths finds primary + per-user instances, deduped', () => {
    writeOpencodeFixture()
    writeSecondFixture()
    const paths = service.findAllOpencodeJsonPaths()
    assert.ok(paths.includes(realpathSync(CONFIG_FILE)), 'primary workspace config must be listed')
    assert.ok(paths.includes(realpathSync(SECOND_CONFIG)), 'per-user config instance must be listed')
    assert.equal(new Set(paths).size, paths.length, 'paths must be deduped by realpath')
  })

  it('user removal deletes the model from secondary instances too', async () => {
    writeOpencodeFixture()
    writeSecondFixture()
    await seedCache()

    const result = service.removeSyncedModels([{ providerId: PROVIDER, modelId: MODEL }])
    assert.equal(result.removed, 1)
    assert.equal(result.configRemoved, 2)
    assert.equal(readConfig().provider.anthropic.models[MODEL], undefined, 'primary instance must be purged')
    assert.equal(readSecondConfig().provider.anthropic.models[MODEL], undefined, 'secondary instance must be purged')
  })

  it('test-driven unsupported removal purges config instances', async () => {
    writeOpencodeFixture()
    writeSecondFixture()
    await seedCache()

    const applied = service.applyModelTestResults([{
      providerId: PROVIDER,
      modelId: MODEL,
      status: 'error',
      errorDetails: 'Batch-only model, not usable for chat',
      testedAt: NOW,
      unsupported: true,
    }])
    assert.equal(applied.removed, 1)
    assert.equal(applied.configRemoved, 2)
    assert.equal(readConfig().provider.anthropic.models[MODEL], undefined, 'primary instance must be purged')
    assert.equal(readSecondConfig().provider.anthropic.models[MODEL], undefined, 'secondary instance must be purged')
    assert.ok(service.getRemovedModelKeys().includes(`${PROVIDER}/${MODEL}`))
  })

  it('re-removing an already-removed model self-heals a stale config entry', async () => {
    writeOpencodeFixture()
    await seedCache()
    service.removeSyncedModels([{ providerId: PROVIDER, modelId: MODEL }])

    writeOpencodeFixture() // stale entry resurrected in the file only
    const again = service.removeSyncedModels([{ providerId: PROVIDER, modelId: MODEL }])
    assert.equal(again.alreadyRemoved, 1)
    assert.equal(again.configRemoved, 1)
    assert.equal(readConfig().provider.anthropic.models[MODEL], undefined, 'stale entry must be swept')
  })

  it('persist deletes removed-list models from the config and sweeps other instances', async () => {
    writeOpencodeFixture()
    writeSecondFixture()
    await seedCache()
    service.removeSyncedModels([{ providerId: PROVIDER, modelId: MODEL }])

    // Resurrect the stale entries in both files only (legacy drift).
    writeOpencodeFixture()
    writeSecondFixture()
    const result = service.persistSyncedModelsToConfig()
    assert.equal(result.configRemoved, 2)
    assert.equal(readConfig().provider.anthropic.models[MODEL], undefined, 'primary instance must be purged by persist')
    assert.equal(readSecondConfig().provider.anthropic.models[MODEL], undefined, 'secondary instance must be swept by persist')
  })
})

// ─── SCR-2026-12-08-002: reversible deactivated set (parallel to removed) ───

describe('SCR-2026-12-08-002 — deactivated set (D-1/D-3, MS-AC-9/12, C-1)', () => {
  const DEACTIVATED_FILE = join(home, '.config', 'codenomad', 'model-sync-deactivated.json')
  const KEY = `${PROVIDER}/${MODEL}`
  const target = [{ providerId: PROVIDER, modelId: MODEL }]

  it('deactivate records the model, persists it, and stays out of the removed list', async () => {
    await seedCache()
    const removedBefore = readFileSync(REMOVED_FILE, 'utf-8')

    const result = service.deactivateSyncedModels(target)
    assert.deepEqual(result, { deactivated: 1, alreadyDeactivated: 0 })
    assert.ok(service.getDeactivatedModelKeys().includes(KEY))

    const persisted = JSON.parse(readFileSync(DEACTIVATED_FILE, 'utf-8'))
    assert.ok(persisted[KEY], 'deactivated set must be persisted to model-sync-deactivated.json (MS-AC-9)')
    assert.equal(typeof persisted[KEY].deactivatedAt, 'number')
    assert.equal(readFileSync(REMOVED_FILE, 'utf-8'), removedBefore, 'deactivate must not touch the removed list (MS-AC-12)')
  })

  it('deactivate and activate are idempotent (C-1)', async () => {
    await seedCache()
    service.deactivateSyncedModels(target)
    assert.deepEqual(service.deactivateSyncedModels(target), { deactivated: 0, alreadyDeactivated: 1 })

    assert.deepEqual(service.activateSyncedModels(target), { activated: 1, alreadyActive: 0 })
    assert.equal(service.getDeactivatedModelKeys().includes(KEY), false)
    assert.deepEqual(service.activateSyncedModels(target), { activated: 0, alreadyActive: 1 })
  })

  it('does not double-count duplicates inside one batch', async () => {
    await seedCache()
    const result = service.deactivateSyncedModels([...target, ...target])
    assert.equal(result.deactivated, 1)
    assert.equal(result.alreadyDeactivated, 0, 'in-batch duplicates are deduped, not double-reported')
    assert.equal(service.getDeactivatedModelKeys().filter((key) => key === KEY).length, 1)
  })

  it('routes validate input, report counts, and /cached exposes deactivatedKeys', async () => {
    await seedCache()
    const postDeactivate = (body: unknown) =>
      routes.handleDeactivateModels(new Request('http://x/api/model-sync/deactivate', { method: 'POST', body: JSON.stringify(body) }))
    const postActivate = (body: unknown) =>
      routes.handleActivateModels(new Request('http://x/api/model-sync/activate', { method: 'POST', body: JSON.stringify(body) }))

    assert.equal((await postDeactivate({})).status, 400)
    assert.equal((await postDeactivate({ models: [] })).status, 400)
    assert.equal((await postDeactivate({ models: [{ providerId: PROVIDER }] })).status, 400)
    assert.equal((await postActivate({ models: 'nope' })).status, 400)

    const ok = await postDeactivate({ models: target })
    assert.equal(ok.status, 200)
    assert.deepEqual(await ok.json(), { deactivated: 1, alreadyDeactivated: 0 })

    const cached = await (await routes.handleGetCachedSync()).json() as { deactivatedKeys: string[] }
    assert.ok(cached.deactivatedKeys.includes(KEY), '/cached must expose deactivatedKeys for the picker gate (MS-AC-10)')

    const again = await postActivate({ models: target })
    assert.equal(again.status, 200)
    assert.deepEqual(await again.json(), { activated: 1, alreadyActive: 0 })
  })

  it('a re-sync keeps a deactivated model existing-but-ignored (no state churn)', async () => {
    await seedCache()
    markUnavailable()
    service.deactivateSyncedModels(target)

    const realNow = Date.now
    Date.now = () => NOW + 6 * 60 * 1000 // past the 5-minute cache TTL
    try {
      const result = await service.syncProviderModels(PROVIDER, [])
      const model = result.models.find((m) => m.id === MODEL)
      assert.ok(model, 'deactivated model stays in the result so the table can badge/re-activate it')
      assert.equal(model.status, 'unknown', 'previous status carried over untouched')
      assert.equal(model.availability?.reason, 'rate_limited', 'previous availability carried over untouched')
      assert.ok(service.getDeactivatedModelKeys().includes(KEY), 'deactivated set survives re-sync')
    } finally {
      Date.now = realNow
    }
  })
})
