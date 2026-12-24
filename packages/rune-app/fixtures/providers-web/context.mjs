import {createHash} from 'node:crypto'
import path from 'node:path'

export const day = 86_400_000
export const releasePage = 'https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v9.1.0-dev'
export const directory = '/fixture/project'
export const project = {id:'catalogue',path:directory,location:{directory}}
export const serverId = 'fixture-settings'
export const base = '/workspaces/catalogue/instance/api/'
export const usageRoute = `/api/workspaces/${project.id}/service-usage`
export const proof = {owner:'fixture-owner',identity:'fixture-root',connection:'fixture-live'}
export const searchConnect = `${base}integration/tavily/connect/key`
export const fixtureSearchKey = 'tavily-fixture-only'
export const fixtureEnvSecret = 'cn-env-secret-sentinel-only'
export const configPath = '/api/config-files'
export const configFile = `${configPath}/opencode-global-config-jsonc/content`
export const configOther = `${configPath}/opencode-global-config/content`
export const directOrigin = 'https://fixture.example:444'
export const deviceId = '004633fb-53c4-477c-8b01-4cc5c177724b'
export const date = '2026-01-01T00:00:00.000Z'

export function snapshot(to, days, id) {
  const tokens = {input:12345,output:102,reasoning:44,cache:{read:12,write:3}}
  return {scope:'service',...proof,stats:{range:{from:to-days*day,to},sessions:12,subagents:3,prompts:38,
    steps:52,tokens,cost:0.0025,tools:{mode:'none'},activeDays:2,streak:1,
    models:id ? [{model:{providerID:'fixture',id,variant:'fast'},steps:52,tokens,cost:0.0025}]:[],
    activity:id ? [{date:'2026-11-20',steps:52}]:[]}}
}

export function parseFixtureFlags(argv) {
  const bundle = path.resolve(argv[2] ?? 'target/rune-web-settings-providers')
  const loseHeaders = argv.includes('--lost-headers')
  const mismatchedReceipt = argv.includes('--mismatched-receipt')
  const opencodeMode = argv.find(arg => arg === '--local-opencode' || arg === '--remote-opencode')
  const remoteAccess = argv.includes('--remote-access')
  const remoteReceipts = argv.includes('--remote-receipts')
  const notifications = argv.includes('--notifications')
  const shortcuts = argv.includes('--shortcuts')
  const about = argv.includes('--info')
  const configFiles = argv.includes('--config-files')
  const websearchKey = argv.find(arg => arg === '--websearch-key' || arg === '--websearch-key-denied')
  const secretEntryAllowed = websearchKey === '--websearch-key'
  const stats = argv.includes('--stats')
  const noDeviceRegistry = argv.includes('--no-device-registry')
  const visibility = argv.includes('--visibility')
  const local = opencodeMode === '--local-opencode' || remoteAccess
  return {
    bundle,
    loseHeaders,
    mismatchedReceipt,
    opencodeMode,
    remoteAccess,
    remoteReceipts,
    notifications,
    shortcuts,
    about,
    configFiles,
    websearchKey,
    secretEntryAllowed,
    stats,
    noDeviceRegistry,
    visibility,
    local,
  }
}

export function createFixtureContext(flags, files) {
  const recentProject = flags.local ? `project · ${directory}` : `project · Remote computer · ${directory}`
  const key = createHash('sha256').update(JSON.stringify(['',serverId,directory,false])).digest('hex')
  const recent = {key,profile:'',server:serverId,path:directory,sidecar:false,time:Date.now()}
  const entry = {id:'project-entry',title:'Project memory',type:'fact',text:'Project-only entry text',revision:'a'.repeat(64),createdAt:date,updatedAt:date,flagged:true}
  const personal = {...entry,id:'global-entry',title:'Personal memory',text:'Personal entry text',flagged:false}
  let startHeld, closeHeld, releaseInstall, releaseState
  const held = new Promise(resolve => {startHeld = resolve})
  const heldClosed = new Promise(resolve => {closeHeld = resolve})
  const installReady = new Promise(resolve => { releaseInstall = resolve })
  const stateReady = new Promise(resolve => { releaseState = resolve })
  return {
    ...flags,
    files,
    recentProject,
    recentFolders: [{path:directory,lastAccessed:recent.time}],
    deviceTabs: {mobile:{os:'web',deviceName:'Firefox',rows:{[key]:recent}}},
    streams: new Map(),
    unexpected: [],
    reads: [],
    aggregates: [],
    statsRead: undefined,
    selectedPeriod: 7,
    startHeld,
    closeHeld,
    held,
    heldClosed,
    account: 'First fixture account',
    detached: false,
    searchConnected: false,
    searchOffered: true,
    configContent: '{\r\n  // comment\r\n}\r\n',
    configWrites: 0,
    configReads: 0,
    hideWhitespace: true,
    configVersion: 'a'.repeat(64),
    environmentVariables: {},
    secureEnvVars: [],
    contrast: 'on',
    permissions: 'autonomous',
    locale: 'en',
    showMessageTimeline: undefined,
    scrollControlsInTimelineCorner: undefined,
    diffViewMode: undefined,
    autoExpandActiveSubsessions: undefined,
    followUpBehavior: undefined,
    transcriptSettings: {},
    failEverythingOnce: false,
    failConfigReadOnce: false,
    appearancePreferences: {mode:'light',light:{scheme:{id:'light'}}},
    stateWrites: [],
    notificationRouting: undefined,
    notifyFocused: undefined,
    hotkeyOverrides: { 'new-instance': [{key:'n',mod:true}], 'file-save': [{key:'n',mod:true}] },
    updateFeed: 'stable',
    infoReads: 0,
    invalidOffer: false,
    failFeed: false,
    feedWrites: [],
    writes: [],
    memoryRequests: [],
    opencodeRequests: [],
    serviceWrites: [],
    logLevelWrites: [],
    loginStartWrites: [],
    loginStartState: 'off',
    opencodeLogsReads: 0,
    remoteRequests: [],
    deviceExists: true,
    losePair: flags.remoteReceipts,
    failDeviceRead: false,
    logLevel: 'DEBUG',
    releaseInstall,
    installed: false,
    installReady,
    reviews: [],
    entry,
    personal,
    projectEntries: [entry],
    cleanupCreates: 0,
    cleanupPrompts: 0,
    cleanupSession: undefined,
    promptIds: new Set(),
    projectClaims: new Set(),
    memoryEnabled: false,
    releaseState,
    stateReady,
  }
}
