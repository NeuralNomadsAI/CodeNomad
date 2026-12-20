import type { ModelStatus } from "../../../ui/src/types/session"
import { fetchOpenRouterModels, transformOpenRouterModels } from "./providers/openrouter"
import { getAnthropicModels, transformAnthropicModels } from "./providers/anthropic"
import { getGoogleModels, transformGoogleModels } from "./providers/google"
import { fetchGoogleLiveModels } from "./providers/google-live"
import { resolveApiKey } from "./tester-provider-settings"
import { getOpenAIModels, transformOpenAIModels } from "./providers/openai"
import { getNvidiaModels, transformNvidiaModels } from "./providers/nvidia"
import { getNousModels, transformNousModels } from "./providers/nous"
import { fetchOpenCodeGoModels, getOpenCodeGoModels, transformOpenCodeGoModels } from "./providers/opencode-go"
import { getOpenRouterFallbackModels, transformOpenRouterFallbackModels } from "./providers/openrouter-fallback"
import { getOrnithModels, transformOrnithModels } from "./providers/ornith"
import { getMLXModels, transformMLXModels } from "./providers/mlx"
import { getMLXDeepSeekModels, transformMLXDeepSeekModels } from "./providers/mlx-deepseek"
import { fetchOllamaModels } from "./providers/ollama"
import {
  getCloudflareAIGatewayModels,
  transformCloudflareAIGatewayModels,
} from "./providers/cloudflare-ai-gateway"
import {
  getCloudflareWorkersAIModels,
  transformCloudflareWorkersAIModels,
} from "./providers/cloudflare-workers-ai"
import { getDeepInfraModels, probeDeepInfraModels, transformDeepInfraModels } from "./providers/deepinfra"
import { getGroqModels, probeGroqModels, transformGroqModels } from "./providers/groq"
import { getLongCatModels, transformLongCatModels } from "./providers/longcat"
import { getVercelModels, probeVercelModels, transformVercelModels } from "./providers/vercel"
import { getXaiModels, probeXaiModels, transformXaiModels } from "./providers/xai"
import {
  fetchOpencodeLiveModels,
  getOpencodeModels,
  transformOpencodeLiveModels,
  transformOpencodeModels,
} from "./providers/opencode"
import { modelCatalogPath } from "./providers/catalog"
import type { ProviderConfig, SyncedModel } from "./sync-types"

/**
 * Resolve a provider's models.
 *
 * `warnings` collects non-fatal problems (e.g. a live availability probe that
 * failed); the caller forwards them into `ModelSyncResult.errors[]` so a broken
 * key degrades the sync instead of aborting it.
 */
export async function fetchProviderModels(
  config: ProviderConfig,
  warnings: string[] = [],
): Promise<SyncedModel[]> {
  const providerId = config.id
  
  try {
    let models: SyncedModel[] = []
    
    switch (providerId) {
      case "openrouter": {
        const rawModels = await fetchOpenRouterModels(config.apiKey)
        models = transformOpenRouterModels(rawModels).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "live" }))
        break
      }
      case "anthropic": {
        const rawModels = getAnthropicModels()
        models = transformAnthropicModels(rawModels).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "config" }))
        break
      }
      case "google": {
        // Live list first (authoritative for what the key can address); the
        // static catalog is the offline fallback and supplies prices/capabilities.
        const live = await fetchGoogleLiveModels(resolveApiKey("google", config.apiKey))
        if (live.error) warnings.push(live.error)
        const source = live.models ? "live" : "config"
        models = transformGoogleModels(live.models ?? getGoogleModels()).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source }))
        break
      }
      case "openai": {
        const rawModels = getOpenAIModels()
        models = transformOpenAIModels(rawModels).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "config" }))
        break
      }
      case "nvidia": {
        const rawModels = getNvidiaModels()
        models = transformNvidiaModels(rawModels).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "config" }))
        break
      }
      case "nous": {
        const rawModels = getNousModels()
        models = transformNousModels(rawModels).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "config" }))
        break
      }
      case "opencode-go": {
        // Live list first; on failure `getOpenCodeGoModels()` is the offline snapshot.
        const live = await fetchOpenCodeGoModels(config.apiKey)
        if (live.error) warnings.push(live.error)
        const source = live.models ? "live" : "config"
        models = transformOpenCodeGoModels(getOpenCodeGoModels()).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source }))
        break
      }
      case "openrouter-fallback": {
        const rawModels = getOpenRouterFallbackModels()
        models = transformOpenRouterFallbackModels(rawModels).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "config" }))
        break
      }
      case "ornith": {
        const rawModels = getOrnithModels()
        models = transformOrnithModels(rawModels).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "config" }))
        break
      }
      case "mlx": {
        const rawModels = getMLXModels()
        models = transformMLXModels(rawModels).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "config" }))
        break
      }
      case "mlx-deepseek": {
        const rawModels = getMLXDeepSeekModels()
        models = transformMLXDeepSeekModels(rawModels).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "config" }))
        break
      }
      case "ollama": {
        const rawModels = await fetchOllamaModels(config.baseUrl)
        models = rawModels.map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "live" }))
        break
      }
      case "ollama-cloud": {
        // Public Ollama catalog — no shared tunnel host and no API key.
        const rawModels = await fetchOllamaModels("https://api.ollama.com", "ollama-cloud")
        models = rawModels.map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "live" }))
        break
      }
      // The seven providers below take their model list from the models.dev
      // catalog (`providers/catalog.ts`). The four marked "probe" also call the
      // provider's /models endpoint, but only to detect reachability: the
      // endpoint returns ids without limits/cost/capabilities, so the catalog
      // stays authoritative. A failed probe is reported, never thrown.
      case "cloudflare-ai-gateway": {
        models = transformCloudflareAIGatewayModels(getCloudflareAIGatewayModels()).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "config" }))
        break
      }
      case "cloudflare-workers-ai": {
        models = transformCloudflareWorkersAIModels(getCloudflareWorkersAIModels()).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "config" }))
        break
      }
      case "deepinfra": {
        const probe = await probeDeepInfraModels()
        if (probe.error) warnings.push(probe.error)
        models = transformDeepInfraModels(getDeepInfraModels()).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "config" }))
        break
      }
      case "groq": {
        const probe = await probeGroqModels()
        if (probe.error) warnings.push(probe.error)
        models = transformGroqModels(getGroqModels()).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "config" }))
        break
      }
      case "longcat": {
        models = transformLongCatModels(getLongCatModels()).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "config" }))
        break
      }
      case "vercel": {
        const probe = await probeVercelModels()
        if (probe.error) warnings.push(probe.error)
        models = transformVercelModels(getVercelModels()).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "config" }))
        break
      }
      case "xai": {
        const probe = await probeXaiModels()
        if (probe.error) warnings.push(probe.error)
        models = transformXaiModels(getXaiModels()).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "config" }))
        break
      }
      case "opencode": {
        // The live list is authoritative (limits/cost/capabilities/API per model);
        // the models.dev catalog is only the fallback when the endpoint is down.
        const live = await fetchOpencodeLiveModels(config.apiKey)
        if (live.models) {
          models = transformOpencodeLiveModels(live.models).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "live" }))
        } else {
          if (live.error) warnings.push(live.error)
          models = transformOpencodeModels(getOpencodeModels()).map((m) => ({ ...m, status: "unknown" as ModelStatus, lastTested: 0, source: "config" }))
          if (models.length === 0) {
            warnings.push(`OpenCode: no models — the live list is unreachable and the local catalog (${modelCatalogPath()}) is missing or has no "opencode" provider`)
          }
        }
        break
      }
      default:
        throw new Error(`Unknown provider: ${providerId}`)
    }
    
    return models
  } catch (error) {
    throw new Error(`Failed to fetch models for ${providerId}: ${error instanceof Error ? error.message : String(error)}`)
  }
}
