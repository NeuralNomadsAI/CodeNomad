const TRANSCRIPT_SETTING_KEYS = [
  'toolGroupVisibility',
  'systemMessagesVisibility',
  'showThinkingBlocks',
  'diagnosticsExpansion',
  'toolInputsVisibility',
  'showUsageMetrics',
  'usageMetricsExpansion',
  'thinkingBlocksExpansion',
  'toolOutputExpansion',
  'transcriptCustomPreset',
]

const EXPANSION_TOOLS = [
  'bash','read','write','edit','patch','webfetch','websearch','glob','grep','task','execute','skill','question','invalid','other',
]

const NOTIFICATION_CATEGORIES = [
  'needsInput','sessionDone','updates','files','projects','sessions','opencode','copy','settings',
]

function buildUiConfigPayload(ctx) {
  return {settings:{locale:ctx.locale,highContrast:ctx.contrast,newConversationPermissions:ctx.permissions,
    ...(ctx.showMessageTimeline !== undefined && {showMessageTimeline:ctx.showMessageTimeline}),
    ...(ctx.scrollControlsInTimelineCorner !== undefined && {scrollControlsInTimelineCorner:ctx.scrollControlsInTimelineCorner}),
    ...(ctx.diffViewMode !== undefined && {diffViewMode:ctx.diffViewMode}),
    ...(ctx.autoExpandActiveSubsessions !== undefined && {autoExpandActiveSubsessions:ctx.autoExpandActiveSubsessions}),
    ...(ctx.followUpBehavior !== undefined && {followUpBehavior:ctx.followUpBehavior}),
    ...ctx.transcriptSettings,
    notificationRouting:ctx.notificationRouting,osNotificationsAllowWhenVisible:ctx.notifyFocused,hotkeyOverrides:ctx.hotkeyOverrides,
    hideDiffWhitespaceChanges:ctx.hideWhitespace,holdLongAssistantReplies:true}}
}

export async function handleUiConfigRoute(req, res, ctx, json, readJson) {
  if (req.method === 'GET' && ctx.failConfigReadOnce) {
    ctx.failConfigReadOnce = false
    return res.writeHead(503).end()
  }
  if (req.method === 'PATCH') {
    const patch = await readJson(req)
    ctx.writes.push(patch)
    ctx.hideWhitespace = patch.settings.hideDiffWhitespaceChanges ?? ctx.hideWhitespace
    if (ctx.shortcuts && Array.isArray(patch.settings.hotkeyOverrides?.['close-instance'])) {
      return res.writeHead(503).end()
    }
    ctx.contrast = patch.settings.highContrast ?? ctx.contrast
    ctx.locale = patch.settings.locale ?? ctx.locale
    ctx.permissions = patch.settings.newConversationPermissions ?? ctx.permissions
    ctx.showMessageTimeline = patch.settings.showMessageTimeline ?? ctx.showMessageTimeline
    ctx.scrollControlsInTimelineCorner = patch.settings.scrollControlsInTimelineCorner ?? ctx.scrollControlsInTimelineCorner
    ctx.diffViewMode = patch.settings.diffViewMode ?? ctx.diffViewMode
    if (ctx.failEverythingOnce && patch.settings.toolCallExpansionDefaults?.preset === 'everything') {
      ctx.failEverythingOnce = false
      return res.writeHead(503).end()
    }
    ctx.autoExpandActiveSubsessions = patch.settings.autoExpandActiveSubsessions ?? ctx.autoExpandActiveSubsessions
    ctx.followUpBehavior = patch.settings.followUpBehavior ?? ctx.followUpBehavior
    for (const key of TRANSCRIPT_SETTING_KEYS) {
      if (key in patch.settings) ctx.transcriptSettings[key] = patch.settings[key]
    }
    if (patch.settings.toolCallExpansionDefaults && typeof patch.settings.toolCallExpansionDefaults === 'object') {
      const prev = ctx.transcriptSettings.toolCallExpansionDefaults ?? {}
      const next = patch.settings.toolCallExpansionDefaults
      const prevTools = prev.tools ?? {}
      const p = prev.preset ?? 'balanced'
      const transitioning = next.preset === 'custom' && prev.preset !== 'custom'
      const baseTools = transitioning
        ? Object.fromEntries(EXPANSION_TOOLS.map((tool) => {
            const def = p === 'nothing' ? 'hidden'
              : p === 'everything' ? 'expanded'
              : p === 'minimal' ? 'collapsed'
              : p === 'detailed' ? (['read','skill','invalid'].includes(tool) ? 'collapsed' : 'expanded')
              : (['bash','write','edit','patch','task','execute','question'].includes(tool) ? 'expanded' : 'collapsed')
            return [tool, prevTools[tool] ?? def]
          }))
        : prevTools
      if (transitioning && !('usageMetricsExpansion' in patch.settings) && ctx.transcriptSettings.usageMetricsExpansion === undefined) {
        ctx.transcriptSettings.usageMetricsExpansion = (p === 'everything' || p === 'detailed') ? 'expanded' : 'collapsed'
      }
      ctx.transcriptSettings.toolCallExpansionDefaults = {
        ...prev,
        ...(transitioning && !('thinking' in next) && prev.thinking === undefined
          ? {thinking: (p === 'everything' || p === 'detailed') ? 'expanded' : 'collapsed'}
          : {}),
        ...next,
        ...(next.tools || Object.keys(baseTools).length ? {tools:{...baseTools, ...(next.tools ?? {})}} : {}),
      }
    }
    if (patch.settings.notificationRouting) {
      if (!ctx.notificationRouting) {
        const sysCats = new Set(['needsInput','sessionDone','updates'])
        const histCats = new Set(['updates','files','projects','opencode'])
        ctx.notificationRouting = Object.fromEntries(
          NOTIFICATION_CATEGORIES.map((cat) => [
            cat,
            {screen:cat!=='needsInput'&&cat!=='sessionDone',history:histCats.has(cat),system:sysCats.has(cat)},
          ]),
        )
      }
      for (const [category, row] of Object.entries(patch.settings.notificationRouting)) {
        if (row === null) delete ctx.notificationRouting[category]
        else ctx.notificationRouting[category] = {...ctx.notificationRouting[category],...row}
      }
    }
    ctx.notifyFocused = patch.settings.osNotificationsAllowWhenVisible ?? ctx.notifyFocused
    if (patch.settings.hotkeyOverrides === null) ctx.hotkeyOverrides = {}
    else for (const [id, binding] of Object.entries(patch.settings.hotkeyOverrides ?? {})) {
      if (binding === null) delete ctx.hotkeyOverrides[id]
      else ctx.hotkeyOverrides[id] = binding
    }
    const payload = buildUiConfigPayload(ctx)
    // Mirror real server-rs: broadcast storage.configChanged after a successful PATCH.
    for (const stream of ctx.streams.values()) {
      stream.write(`data: ${JSON.stringify({type:'storage.configChanged',owner:'ui',value:payload})}\n\n`)
    }
    return json(payload)
  }
  return json(buildUiConfigPayload(ctx))
}
