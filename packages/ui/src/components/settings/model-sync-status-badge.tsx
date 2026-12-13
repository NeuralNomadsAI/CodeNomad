import type { JSX } from "solid-js"
import { AlertCircle, AlertTriangle, CheckCircle, Clock, Cpu, Gift, Info, KeyRound, Monitor } from "lucide-solid"

import { useI18n } from "../../lib/i18n"
import { errorTypeOf } from "../../lib/model-sync/error-type"
import { inconclusiveKind } from "../../lib/model-sync/filter-models"

const BADGE = "flex items-center gap-1 px-2 py-0.5 rounded text-xs font-medium"

/**
 * Status badge for a row: an icon and label per status, with the error details
 * as the tooltip. Inconclusive results (no key, timeout), free-tier catalog /
 * free-allowance hits, and definite actionable failures (period limit,
 * desktop-app-only) get their own badges instead of mixing with Unknown /
 * Insufficient funds / Error.
 */
export function ModelStatusBadge(props: {
  status?: string
  errorDetails?: string
  /** Zero-price cloud / free-allowance model from sync. */
  freeTier?: boolean
}): JSX.Element {
  const { t } = useI18n()
  const { status, errorDetails, freeTier } = props
  if (!status) return null

  // Tested, but the result says nothing about the model (no key, timeout,
  // unreachable). Still selectable, so grey; the icon says what to fix.
  const kind = status === "unknown" ? inconclusiveKind(errorDetails) : null
  if (kind) {
    const Icon = kind === "key" ? KeyRound : kind === "timeout" ? Clock : Info
    return (
      <span class={`${BADGE} text-gray-400 bg-gray-400/10`} title={errorDetails}>
        <Icon class="w-3 h-3" />
        {kind === "key" ? t("settings.section.modelSync.status.needsKey") : t("settings.section.modelSync.status.notVerified")}
      </span>
    )
  }

  // Free-tier catalog (untested) or OpenCode free-allowance exhaustion —
  // not billing / not plain Unknown.
  const special = errorTypeOf({ status, errorDetails, freeTier })
  if (special === "free_tier") {
    return (
      <span
        class={`${BADGE} text-cyan-400 bg-cyan-400/10`}
        title={errorDetails || t("settings.section.modelSync.status.freeTier")}
      >
        <Gift class="w-3 h-3" />
        {t("settings.section.modelSync.status.freeTier")}
      </span>
    )
  }

  // Definite, actionable failures that deserve their own badge: period
  // allowance used up, or a model the provider only serves via its desktop app.
  if (special === "usage_limit" || special === "desktop_only") {
    const Icon = special === "usage_limit" ? Clock : Monitor
    const label =
      special === "usage_limit"
        ? t("settings.section.modelSync.status.limitReached")
        : t("settings.section.modelSync.status.desktopOnly")
    return (
      <span class={`${BADGE} text-orange-400 bg-orange-400/10`} title={errorDetails}>
        <Icon class="w-3 h-3" />
        {label}
      </span>
    )
  }

  const configs = {
    available: {
      icon: CheckCircle,
      color: "text-green-400 bg-green-400/10",
      title: errorDetails || t("settings.section.modelSync.status.available"),
      label: t("settings.section.modelSync.status.available"),
    },
    insufficient_funds: {
      icon: AlertTriangle,
      color: "text-yellow-400 bg-yellow-400/10",
      title: errorDetails || t("settings.section.modelSync.status.insufficientFunds"),
      label: t("settings.section.modelSync.status.insufficientFunds"),
    },
    error: {
      icon: AlertCircle,
      color: "text-red-400 bg-red-400/10",
      title: errorDetails || t("settings.section.modelSync.status.error"),
      label: t("settings.section.modelSync.status.error"),
    },
    testing: {
      icon: Cpu,
      color: "text-blue-400 bg-blue-400/10 animate-pulse",
      title: t("settings.section.modelSync.status.testing"),
      label: t("settings.section.modelSync.status.testing"),
    },
    unknown: {
      icon: Info,
      color: "text-gray-400 bg-gray-400/10",
      title: errorDetails || t("settings.section.modelSync.status.unknown"),
      label: t("settings.section.modelSync.status.unknown"),
    },
  }

  const config = configs[status as keyof typeof configs]
  if (!config) return null

  const Icon = config.icon
  return (
    <span class={`${BADGE} ${config.color}`} title={config.title}>
      <Icon class="w-3 h-3" />
      {config.label}
    </span>
  )
}

/** Provider initial + source/category icon. */
export function ModelTypeBadge(props: { providerName?: string; type?: string }): JSX.Element {
  const { t } = useI18n()
  const label = props.providerName || t("settings.section.modelSync.provider")
  const title = props.type || t("settings.section.modelSync.modelIcon.unknown")
  return (
    <span class="flex items-center gap-1 px-2 py-0.5 rounded text-xs font-medium text-gray-400">
      <span title={label} class="text-xs opacity-70">
        {label.split("")[0]}
      </span>
      <span title={title}>
        <Info class="w-3 h-3" />
      </span>
    </span>
  )
}
