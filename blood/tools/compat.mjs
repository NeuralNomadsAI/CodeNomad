// A Rust server fills a data folder, the Blood server opens it, answers the same reads and changes one thing of each
// kind, then the Rust server opens it again. Then both at once, and the Blood server killed while it writes.
// Started by compat.ps1, in the throwaway profile of client/live/run.ps1.
import { spawn } from 'node:child_process'
import { createHash, randomBytes, randomUUID, createECDH } from 'node:crypto'
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import https from 'node:https'
import net from 'node:net'
import { join, relative } from 'node:path'

const root = process.env.CN_COMPAT_ROOT
const repository = process.env.CN_LIVE_REPOSITORY
// Elsewhere to try another file system: a folder that does not exist yet, deleted at the end.
const data = process.env.CN_COMPAT_DATA || join(root, 'shared')
if (existsSync(data)) throw new Error(`${data} already exists`)
const EXE = { Rust: process.env.CN_RUST_SERVER, Blood: process.env.CN_OTHER_SERVER }
const LONG = 'Été à Nîmes, œuvre « naïve » — ' + 'ligne très longue 🦀 日本語\n'.repeat(400)
const cut = (length) => [...LONG].slice(0, length).join('')
const sleep = (ms) => new Promise((done) => setTimeout(done, ms))

let passed = 0
let failed = 0
function verdict(ok, name, detail = '') {
  ok ? passed++ : failed++
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${name}${ok ? '' : `\n       ${String(detail).slice(0, 1500)}`}`)
}

// ---- Values

/** Paths at which two values differ. */
function differences(a, b, at = '', out = []) {
  if (Object.is(a, b) || out.length > 20) return out
  const kind = (v) => (Array.isArray(v) ? 'array' : v === null ? 'null' : typeof v)
  if (kind(a) !== kind(b) || !['array', 'object'].includes(kind(a))) {
    const show = (v) => (v === undefined ? 'absent' : JSON.stringify(v).slice(0, 90))
    out.push(`${at || '.'}: ${show(a)} -> ${show(b)}`)
    return out
  }
  for (const key of new Set([...Object.keys(a), ...Object.keys(b)])) differences(a[key], b[key], `${at}.${key}`, out)
  return out
}
const same = (name, a, b) => {
  const found = differences(a, b)
  verdict(found.length === 0, name, found.join('\n       '))
}

// ---- Files

/** Every file of the data folder, parsed when it is JSON. Git's own files and the folder of temporary work aside. */
function files() {
  const out = {}
  const walk = (folder) => {
    for (const entry of readdirSync(folder, { withFileTypes: true })) {
      const path = join(folder, entry.name)
      if (entry.isDirectory()) { if (entry.name !== '.git' && entry.name !== 'logs') walk(path); continue }
      const name = relative(data, path).replaceAll('\\', '/')
      let text
      try { text = readFileSync(path, 'utf8') } catch { out[name] = '(held)'; continue }
      try { out[name] = JSON.parse(text) } catch { out[name] = text }
    }
  }
  if (existsSync(data)) walk(data)
  return out
}
const PASSING = /^(runtime\.json|server\.lock|restart-ports\.json|stop-request|remote-control-(cli|direct)\.json|remote-control\.owner)$|\.lock$/
function changedFiles(before, after) {
  const out = []
  for (const name of new Set([...Object.keys(before), ...Object.keys(after)])) {
    if (!PASSING.test(name) && differences(before[name], after[name]).length) out.push(name)
  }
  return out.sort()
}
const broken = () => Object.entries(files()).filter(([name, value]) => name.endsWith('.json') && typeof value === 'string' && value !== '(held)').map(([name]) => name)
const leftovers = () => Object.keys(files()).filter((name) => /\.tmp$/.test(name))

// ---- Servers

const freePort = () => new Promise((done) => { const s = net.createServer().listen(0, '127.0.0.1', () => { const { port } = s.address(); s.close(() => done(port)) }) })
const HTTP = await freePort()
const HTTPS = await freePort()

function launch(kind, { ports = [HTTP, HTTPS], daemon = true, args = [] } = {}) {
  const child = spawn(EXE[kind], ['serve', '--config', join(data, 'config.json'), ...(daemon ? ['--desktop-daemon'] : []), '--host', '127.0.0.1',
    '--unrestricted-root', '--https', 'true', '--http', 'true', '--http-port', `${ports[0]}`, '--https-port', `${ports[1]}`, ...args], {
    cwd: root, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'],
    // The profile forbids paired devices; no tunnel is on.
    env: { ...process.env, CODENOMAD_REMOTE_CONTROL: '', CODENOMAD_PROFILE_CONFIG_IDENTITY: join(data, 'config.yaml').toLowerCase(), CNRS_FIXTURE_NO_USER_PATH: '1', CODENOMAD_ALLOWED_ORIGINS: 'https://phone.example' },
  })
  const s = { kind, child, ports, said: '', base: `http://127.0.0.1:${ports[0]}`, ended: new Promise((done) => child.on('exit', done)) }
  child.on('exit', (code) => { if (!s.stopping) console.log(`${kind} ended by itself, exit ${code}: ${s.said.slice(-1500)}`) })
  for (const pipe of [child.stdout, child.stderr]) pipe.on('data', (bytes) => { s.said = (s.said + bytes).slice(-8000) })
  return s
}

async function start(kind, options) {
  const s = launch(kind, options)
  const record = join(data, 'runtime.json')
  for (let i = 0; ; i++) {
    if (s.child.exitCode !== null || i > 600) throw new Error(`${kind} did not start (exit ${s.child.exitCode}): ${s.said}`)
    if (existsSync(record)) {
      try { const r = JSON.parse(readFileSync(record, 'utf8')); if (r.pid === s.child.pid) { s.record = r; break } } catch {}
    }
    await sleep(50)
  }
  await signIn(s)
  const opened = await call(s, 'POST', 'api/workspaces', { path: repository })
  if (opened.status >= 300) throw new Error(`${kind} did not open the repository: ${opened.status} ${opened.text}`)
  s.workspace = opened.body.id
  return s
}

/** With the secret of `runtime.json`, as the desktop application does. */
async function signIn(s) {
  const signed = await fetch(`${s.base}/api/auth/token`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ token: s.record.attachToken }) })
  if (!signed.ok) throw new Error(`${s.kind} refused its own token: ${signed.status}`)
  s.cookie = signed.headers.getSetCookie().map((c) => c.split(';')[0]).join('; ')
}

async function call(s, method, path, body, headers = {}) {
  const r = await fetch(`${s.base}/${path}`, { method, headers: { cookie: s.cookie ?? '', ...(body === undefined ? {} : { 'content-type': 'application/json' }), ...headers },
    body: body === undefined ? undefined : JSON.stringify(body), signal: AbortSignal.timeout(30_000) })
  const text = await r.text()
  let parsed
  try { parsed = JSON.parse(text) } catch { parsed = text }
  return { status: r.status, body: parsed, text, headers: r.headers }
}
async function must(s, method, path, body, headers) {
  const r = await call(s, method, path, body, headers)
  if (r.status >= 300) throw new Error(`${s.kind} ${method} ${path}: ${r.status} ${r.text.slice(0, 300)}`)
  return r.body
}

async function stop(s) {
  s.stopping = true
  await call(s, 'POST', 'api/host/shutdown').catch(() => {})
  const timer = setTimeout(() => s.child.kill(), 20_000)
  await s.ended
  clearTimeout(timer)
}

// ---- What is kept

const sha = (text) => createHash('sha256').update(text).digest('hex')

/** A stored (uncompressed) ZIP. */
function zip(entries) {
  const table = Array.from({ length: 256 }, (_, n) => { for (let k = 0; k < 8; k++) n = n & 1 ? 0xedb88320 ^ (n >>> 1) : n >>> 1; return n >>> 0 })
  const crc = (bytes) => { let c = 0xffffffff; for (const b of bytes) c = table[(c ^ b) & 255] ^ (c >>> 8); return (c ^ 0xffffffff) >>> 0 }
  const locals = []; const central = []; let offset = 0
  for (const [name, text] of entries) {
    const n = Buffer.from(name); const body = Buffer.from(text)
    const head = Buffer.alloc(30); head.writeUInt32LE(0x04034b50, 0); head.writeUInt16LE(20, 4); head.writeUInt16LE(0x21, 12)
    head.writeUInt32LE(crc(body), 14); head.writeUInt32LE(body.length, 18); head.writeUInt32LE(body.length, 22); head.writeUInt16LE(n.length, 26)
    const row = Buffer.alloc(46); row.writeUInt32LE(0x02014b50, 0); row.writeUInt16LE(20, 4); row.writeUInt16LE(20, 6); head.copy(row, 10, 8, 30); row.writeUInt32LE(offset, 42)
    locals.push(head, n, body); central.push(row, n); offset += 30 + n.length + body.length
  }
  const middle = Buffer.concat(central); const end = Buffer.alloc(22)
  end.writeUInt32LE(0x06054b50, 0); end.writeUInt16LE(entries.length, 8); end.writeUInt16LE(entries.length, 10); end.writeUInt32LE(middle.length, 12); end.writeUInt32LE(offset, 16)
  return Buffer.concat([...locals, middle, end])
}
const manifest = (id, name, permissions) => JSON.stringify({ id, name, version: '1.2.0', apiVersion: 1, author: 'Élodie', license: 'MIT', repository: 'https://github.com/NeuralNomadsAI/CodeNomad', permissions })
const SCRIPT = zip([['manifest.json', manifest('essais.notes', 'Notes été', ['session.context', 'panel.preferences', 'panel.notes'])], ['init.js', 'module.exports = {};']])
const HTML = zip([['manifest.json', manifest('essais.page', 'Page été', ['session.context'])], ['panel.html', '<p>Été</p>']])

const sessions = []
const service = () => JSON.parse(readFileSync(`${process.env.XDG_STATE_HOME}/opencode/service.json`, 'utf8'))
async function openCode(path, body) {
  const { url, password } = service()
  const r = await fetch(`${url.replace(/\/$/, '')}${path}`, { method: body ? 'POST' : 'GET', body: body && JSON.stringify(body),
    headers: { authorization: `Basic ${Buffer.from(`opencode:${password}`).toString('base64')}`, 'content-type': 'application/json' } })
  const said = await r.json()
  return said.data ?? said
}

const secret = (n) => `secret-${n}-`.padEnd(43, 'x')
const DEVICES = [1, 2, 3].map((n) => ({ id: randomUUID(), name: `Téléphone ${n}`, tokenHash: sha(secret(n)), createdAt: '2026-11-01T10:00:00.000Z', lastSeenAt: new Date(Date.now() - n * 3600_000).toISOString(),
  ...(n === 1 ? { origin: 'https://phone.example' } : {}), ...(n === 3 ? { server: true, approvedBy: 'Téléphone 1' } : {}) }))

function message(thread, n, more = {}) {
  return { id: `dmsg_${thread}_${n}`, threadId: thread, sender: 'agent', kind: 'info', text: `Message ${n} — été`, createdAt: 1_790_000_000_000 + n, ...more }
}
function thread(n, messages, more = {}) {
  const id = `dth_${n}`
  return { id, target: { sessionId: sessions[n % sessions.length], directory: repository }, title: `Fil nº ${n} — été`, unreadCount: 0, needsReply: false, createdAt: 1_790_000_000_000, updatedAt: 1_790_000_000_000 + n, messages: messages(id), ...more }
}

/** Files of kinds that only an agent, a messenger or a real device can create, in the form the Rust server writes. */
function craft() {
  mkdirSync(data, { recursive: true })
  writeFileSync(join(data, 'remote-control-devices.json'), `${JSON.stringify({ version: 1, route: 'codenomad-0123456789ab', devices: DEVICES, enabled: false, previews: true }, null, 2)}\n`)
  writeFileSync(join(data, 'direct-threads.json'), JSON.stringify({ version: 1, threads: [
    thread(0, (id) => [message(id, 1, { kind: 'question', choices: [{ id: 'oui', label: 'Oui, à Nîmes' }, { id: 'non', label: 'Non' }], sourceRef: { kind: 'file', id: 'src/été.rs', version: '3' } }),
      message(id, 2, { sender: 'user', kind: 'reply', text: LONG, inReplyTo: `dmsg_${id}_1`, choiceId: 'oui', clientMessageId: 'client-1', deviceId: DEVICES[0].id, files: [{ name: 'été.png', mime: 'image/png', size: 12, sha256: sha('x') }],
        delivery: { status: 'delivered', opencodeMessageId: 'msg_0123', deliveredAt: 1_790_000_000_500, attempts: 1 } })], { label: 'Étiquette', lastReadMessageId: 'dmsg_dth_0_1' }),
    thread(1, (id) => [message(id, 1), message(id, 2, { kind: 'update' })], { unreadCount: 2 }),
    thread(2, (id) => [message(id, 1, { sender: 'user', kind: 'reply', delivery: { status: 'failed', opencodeMessageId: 'msg_0456', error: 'Hors ligne', attempts: 3 } })]),
  ] }))
  writeFileSync(join(data, 'direct-form-drafts.json'), JSON.stringify({ 'slack:frm_1': { values: { ville: 'Nîmes', nombre: 3 }, step: 1, typing: true } }))
  // A package of another version: hidden by both, kept by both.
  writeFileSync(join(data, 'panel-scripts.json'), JSON.stringify({ version: 1, records: [{ manifest: { id: 'essais.futur', name: 'Futur', version: '9.0.0', apiVersion: 9 }, files: { 'init.luau': 'return {}' }, digest: sha('futur'), enabled: true, future: { deep: ['é'] } }] }))
  // Bridges switched off: nothing reaches their services.
  const sealed = JSON.parse(process.env.CN_COMPAT_SEALED)
  const token = (ciphertext) => ({ scheme: 'windows-dpapi', ciphertext })
  const at = 1_790_000_000_000
  const common = { version: 1, enabled: false, autoMirrorNewThreads: true, mirroredDirectIds: [['dth_0', 'dmsg_dth_0_1']] }
  const press = { token: 'press-1', threadId: 'dth_0', directMessageId: 'dmsg_dth_0_1', choiceId: 'oui', choiceLabel: 'Oui, à Nîmes', sourceRef: { kind: 'file', id: 'src/été.rs', version: '3' } }
  const mirrored = { threadId: 'dth_0', directMessageId: 'dmsg_dth_0_1', isAgent: true }
  writeFileSync(join(data, 'telegram-bridge.json'), JSON.stringify({ ...common, botTokenProtected: token(sealed.telegram), botId: 123456789, botUsername: 'essai_bot', botTopicsEnabled: true, defaultChatId: -1001234567890,
    pairedChats: [{ chatId: -1001234567890, chatType: 'supergroup', title: 'Équipe été', username: 'equipe', pairedByUserId: 42, pairedAt: at }], bindings: [{ threadId: 'dth_0', chatId: -1001234567890, messageThreadId: 7, topicName: 'Fil été', createdAt: at }],
    mirroredMessages: [{ ...mirrored, chatId: -1001234567890, telegramMessageId: 12, messageThreadId: 7 }], callbackTokens: [{ ...press, chatId: -1001234567890, messageThreadId: 7 }], lastUpdateId: 987654321 }))
  writeFileSync(join(data, 'slack-bridge.json'), JSON.stringify({ ...common, botTokenProtected: token(sealed.slack), appTokenProtected: token(sealed.slackApp), teamId: 'T012345678', teamName: 'Équipe', botUserId: 'U012345678', botId: 'B012345678', defaultChannelId: 'C012345678',
    pairedChannels: [{ channelId: 'C012345678', teamId: 'T012345678', teamName: 'Équipe', pairedByUserId: 'U087654321', label: 'été', pairedAt: at }], bindings: [{ threadId: 'dth_0', channelId: 'C012345678', threadTs: '1790000000.000100', threadLabel: 'Fil été', createdAt: at }],
    mirroredMessages: [{ ...mirrored, channelId: 'C012345678', messageTs: '1790000000.000200', threadTs: '1790000000.000100' }], callbackTokens: [{ ...press, channelId: 'C012345678', threadTs: '1790000000.000100' }] }))
  writeFileSync(join(data, 'discord-bridge.json'), JSON.stringify({ ...common, botTokenProtected: token(sealed.discord), botId: '123456789012345678', botUsername: 'essai', defaultChannelId: '223456789012345678',
    pairedChannels: [{ channelId: '223456789012345678', channelType: 'guild_text', guildId: '323456789012345678', name: 'été', pairedByUserId: '423456789012345678', pairedByUsername: 'élodie', pairedAt: at }], bindings: [{ threadId: 'dth_0', channelId: '223456789012345678', createdAt: at }],
    mirroredMessages: [{ ...mirrored, channelId: '223456789012345678', discordMessageId: '523456789012345678' }], callbackTokens: [{ ...press, channelId: '223456789012345678' }] }))
  writeFileSync(join(data, 'config.yaml'), 'ui:\n  settings:\n    locale: fr\nzzUnknownOwner:\n  kept: "été"\n  list: [1, 2.5, true, null]\n')
}

const project = (s) => ({ workspaceId: s.workspace, directory: repository })
const scripts = async (s, id) => (await must(s, 'GET', 'api/panel-scripts')).find((row) => row.manifest.id === id)
const note = async (s, method, input, session = sessions[0]) => must(s, 'POST', 'api/panel-scripts/essais.notes/call', { instanceId: s.workspace, digest: (await scripts(s, 'essais.notes')).digest, method, sessionID: session, input })
const recall = (s, scope) => must(s, 'POST', 'api/memory', { operation: { action: 'list', scope }, context: project(s) })
/** Only an agent creates an entry; a person edits it. */
async function remember(s, scope, id, text) {
  const entry = (await recall(s, scope)).entries.find((e) => e.id === id)
  await must(s, 'POST', 'api/memory', { operation: { action: 'save', scope, id, revision: entry.revision, content: { title: entry.title, type: entry.type, text } }, context: project(s) })
}
function memoryFile(folder, id, type, text) {
  mkdirSync(join(data, 'memory', folder), { recursive: true })
  writeFileSync(join(data, 'memory', folder, `${id}.md`), `---\ntitle: Mémoire ${id} — été\ntype: ${type}\nid: ${id}\ncreatedAt: 2026-11-01T10:00:00.000Z\nupdatedAt: 2026-11-01T10:00:00.000Z\nsessionId: ${sessions[0]}\n---\n${text}`)
}

const KINDS = [
  { name: 'settings (config.yaml, state.yaml)',
    seed: async (s) => {
      await must(s, 'PATCH', 'api/storage/config/ui', { settings: { locale: 'fr', showThinking: true, zzUnknown: { deep: { é: [1, 'deux', null] } } }, appearancePreferences: { zzLater: 'œ' } })
      await must(s, 'PATCH', 'api/storage/state/ui', { recentFolders: [{ path: repository, lastAccessed: 1_790_000_000_000, zzPinned: true }, { path: 'D:\\Été\\projet', lastAccessed: 1_780_000_000_000 }], models: { zzRecents: ['a/é'] },
        remoteServers: [{ id: 'srv-1', name: 'Serveur été', baseUrl: 'https://example.invalid', skipTlsVerify: false, createdAt: '2026-11-01T10:00:00.000Z', updatedAt: '2026-11-01T10:00:00.000Z', zzLater: 7 }] })
    },
    read: async (s) => [await must(s, 'GET', 'api/storage/config/ui'), await must(s, 'GET', 'api/storage/config/server'), await must(s, 'GET', 'api/storage/state/ui')],
    change: (s) => must(s, 'PATCH', 'api/storage/config/ui', { settings: { [`changedBy${s.kind}`]: 'œuvre' } }) },
  { name: 'password (auth.json)',
    // It ends every session.
    seed: async (s) => { await must(s, 'POST', 'api/auth/password', { password: 'mot de passe été' }); await signIn(s) },
    read: async (s) => {
      const r = await fetch(`${s.base}/api/auth/login`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ username: s.user ?? 'codenomad', password: s.password ?? 'mot de passe été' }) })
      return r.status
    } },
  { name: 'paired devices',
    read: async (s) => (await must(s, 'GET', 'api/remote-control/devices')).devices.map(({ lastSeenAt, ...d }) => d),
    change: (s) => must(s, 'PATCH', `api/remote-control/devices/${DEVICES[1].id}`, { name: `Renommé par ${s.kind} — été` }) },
  { name: 'Direct threads',
    read: async (s) => {
      const list = await must(s, 'GET', 'api/direct/threads')
      const ids = (list.threads ?? list).map((t) => t.id).sort()
      return Promise.all(ids.map((id) => must(s, 'GET', `api/direct/threads/${id}`)))
    },
    change: (s) => must(s, 'POST', 'api/direct/threads/dth_1/read', {}) },
  { name: 'message history and choices (instances)',
    seed: (s) => must(s, 'PUT', `api/storage/instances/${s.workspace}`, { messageHistory: ['Première — été', LONG], agentModelSelections: { build: { providerId: 'none', modelId: 'none' } } }),
    read: (s) => must(s, 'GET', `api/storage/instances/${encodeURIComponent(s.workspace)}`),
    change: async (s) => { const was = await must(s, 'GET', `api/storage/instances/${s.workspace}`); was.messageHistory.push(`Par ${s.kind}`); await must(s, 'PUT', `api/storage/instances/${s.workspace}`, was) } },
  { name: 'temporary workspaces',
    seed: async (s) => { await must(s, 'POST', 'api/workspaces/temporary'); await must(s, 'POST', 'api/workspaces/temporary') },
    read: (s) => must(s, 'GET', 'api/workspaces/temporary'),
    change: (s) => must(s, 'POST', 'api/workspaces/temporary') },
  { name: 'memory',
    seed: async (s) => {
      await must(s, 'PUT', 'api/memory/settings', { enabled: true })
      memoryFile('global', 'long', 'preference', 'Été à Nîmes, œuvre « naïve » — '.repeat(50).trim())
      memoryFile('global', 'of-rust', 'fact', 'Nîmes')
      memoryFile('global', 'of-blood', 'reference', 'Avignon')
      memoryFile(`projects/${(await recall(s, 'project')).scopeKey}`, 'here', 'fact', 'Projet')
      await remember(s, 'project', 'here', 'Projet relu — été')
    },
    read: async (s) => (await Promise.all(['global', 'project'].map((scope) => recall(s, scope)))).map(({ observedAt, ...rest }) => rest),
    change: (s) => remember(s, 'global', `of-${s.kind.toLowerCase()}`, `œuvre par ${s.kind} ${Date.now()}`) },
  { name: 'panel extensions and their preferences',
    seed: async (s) => {
      await must(s, 'POST', 'api/panel-scripts?enableByDefault=true', { archiveBase64: SCRIPT.toString('base64'), digest: (await must(s, 'POST', 'api/panel-scripts/inspect', { archiveBase64: SCRIPT.toString('base64') })).digest, installed: null, acknowledged: true })
      await note(s, 'preferences.set', { ville: 'Nîmes', profond: { a: [1, 2] } })
    },
    read: async (s) => [await must(s, 'GET', 'api/panel-scripts'), await note(s, 'preferences.get', null)],
    change: (s) => note(s, 'preferences.set', { ville: `Par ${s.kind}`, profond: { a: [1, 2] } }) },
  { name: 'panel notes',
    seed: async (s) => { await note(s, 'notes.set', { text: cut(9000), revision: 0 }); await note(s, 'notes.set', { text: 'Deuxième', revision: 0 }, sessions[1]) },
    read: async (s) => [await note(s, 'notes.list', null), await note(s, 'notes.get', null)],
    change: async (s) => { const held = await note(s, 'notes.get', null, sessions[1]); const r = await note(s, 'notes.set', { text: `Par ${s.kind} — été`, revision: held.note.revision }, sessions[1]); if (r.status !== 'saved') throw new Error(JSON.stringify(r)) } },
  { name: 'HTML panels',
    seed: async (s) => { await must(s, 'POST', 'api/panel-extensions', { archiveBase64: HTML.toString('base64'), digest: createHash('sha256').update(HTML).digest('hex'), acknowledged: true }) },
    read: (s) => must(s, 'GET', 'api/panel-extensions'),
    change: async (s) => { const list = await must(s, 'GET', 'api/panel-extensions'); const row = (list.extensions ?? list)[0]; await must(s, 'PATCH', 'api/panel-extensions/essais.page', { digest: row.digest, enabled: !(row.global ?? row.enabled) }) } },
  { name: 'browser alerts (web-push.json)',
    seed: async (s) => {
      const keys = createECDH('prime256v1'); keys.generateKeys()
      await must(s, 'PUT', 'api/push/subscription', { subscription: { endpoint: 'https://fcm.googleapis.com/fcm/send/essai', expirationTime: null, keys: { p256dh: keys.getPublicKey('base64url'), auth: randomBytes(16).toString('base64url') } }, preferences: { directMessages: false, needsInput: true, sessionDone: true } }, { origin: s.base })
    },
    read: (s) => must(s, 'GET', 'api/push/status', undefined, { origin: s.base }) },
  { name: 'voice engine and notices',
    seed: async (s) => { await must(s, 'PATCH', 'api/speech/conversation/engine', { engine: 'gemini-live' }); await must(s, 'PUT', 'api/speech/conversation/consent', { engine: 'gemini-live', version: 2 }) },
    read: async (s) => [await must(s, 'GET', 'api/speech/conversation/engine'), (await must(s, 'GET', 'api/speech/capabilities'))],
    change: (s) => must(s, 'PATCH', 'api/speech/conversation/engine', { engine: s.kind === 'Blood' ? 'openai-realtime' : 'classic' }) },
  { name: 'SideCars',
    seed: (s) => must(s, 'POST', 'api/sidecars', { name: 'Aperçu été', port: 4321, insecure: true, prefixMode: 'strip' }),
    read: async (s) => (await must(s, 'GET', 'api/sidecars')).sidecars.map(({ status, ...row }) => row) },
  { name: 'favorite conversations',
    seed: (s) => must(s, 'PUT', `api/workspaces/${s.workspace}/session-favorites/${sessions[1]}`, { favorite: true }),
    change: async (s) => { for (const favorite of [true, false, true]) await must(s, 'PUT', `api/workspaces/${s.workspace}/session-favorites/${sessions[s.kind === 'Rust' ? 0 : 2]}`, { favorite }) },
    // The revision counts the changes of one server.
    read: async (s) => (await must(s, 'GET', `api/workspaces/${s.workspace}/session-favorites`)).records },
  { name: 'permission receipts',
    // Only an answered agent makes one: in the form and at the place the Rust server writes.
    seed: async () => {
      const place = (await openCode('/api/config')).find((x) => x.type === 'directory').path.replaceAll('/', '\\').toLowerCase()
      const scope = sha(JSON.stringify(['host:win32', place, sha(JSON.stringify(['basic', 'opencode', service().password]))]))
      const folder = join(data, 'permission-receipts', scope, sha(sessions[0]))
      mkdirSync(folder, { recursive: true })
      for (const [id, answer] of [['per_1', { decision: 'once', origin: 'codenomad', resolvedAt: 1_790_000_000_000 }], ['per_2', { decision: 'reject', origin: 'native', resolvedAt: 1_790_000_000_001, reason: 'Pas à Nîmes' }]]) {
        const request = { requestId: id, sessionId: sessions[0], resources: ['D:\\été\\*', cut(3000)], action: 'edit', requestMessage: 'Écrire « été »' }
        writeFileSync(join(folder, `${sha(id)}.json`), JSON.stringify({ request, receipt: { ...request, ...answer } }))
      }
    },
    read: async (s) => { const r = await must(s, 'GET', `api/workspaces/${s.workspace}/sessions/${sessions[0]}/permission-receipts?unanchored=true`); if (r.receipts?.length !== 2) throw new Error(JSON.stringify(r).slice(0, 300)); return r } },
  ...['telegram', 'slack', 'discord'].map((name) => ({ name: `${name} bridge`,
    // An error here is a token that this server cannot open.
    read: async (s) => { const r = await must(s, 'GET', `api/${name}/status`); if (!r.configured || r.lastError) throw new Error(JSON.stringify(r)); return r },
    change: async (s) => must(s, 'PUT', `api/${name}/config`, { autoMirrorNewThreads: !(await must(s, 'GET', `api/${name}/status`)).autoMirrorNewThreads }) })),
]

async function readAll(s) {
  const out = {}
  for (const kind of KINDS) { try { out[kind.name] = await kind.read(s) } catch (e) { out[kind.name] = `(${e.message})` } }
  // Each start has its own workspace ID.
  return JSON.parse(JSON.stringify(out).replaceAll(s.workspace, '{workspace}'))
}

/** What the folder holds after `s` opened it must say what `before` said. */
function compareReads(title, before, after) {
  for (const kind of KINDS) {
    const unreadable = typeof after[kind.name] === 'string' ? after[kind.name] : ''
    if (unreadable) verdict(false, `${title}: ${kind.name}`, unreadable); else same(`${title}: ${kind.name}`, before[kind.name], after[kind.name])
  }
}
async function changeAll(s) {
  for (const kind of KINDS) {
    if (!kind.change) continue
    try { await kind.change(s) } catch (e) { verdict(false, `${s.kind} changes ${kind.name}`, e.message) }
  }
}

/** What a phone holding secret `n` is told at the address it was paired on. */
function phone(n) {
  return new Promise((done) => {
    let pin = ''
    const r = https.request({ agent: false, host: '127.0.0.1', port: HTTPS, path: '/api/auth/status', rejectUnauthorized: false, headers: { host: 'phone.example', cookie: `__Host-codenomad_device=${secret(n)}` } }, (answer) => {
      let text = ''
      pin = sha(answer.socket.getPeerCertificate().raw)
      answer.on('data', (b) => { text += b }); answer.on('end', () => done({ pin, status: answer.statusCode, said: JSON.parse(text) }))
    })
    r.on('error', (e) => done({ status: e.message })); r.end()
  })
}

// ---- The run

for (let i = 0; i < 3; i++) sessions.push((await openCode('/api/session', { location: { directory: repository }, title: `Conversation ${i} — été` })).id)
craft()

const only = process.argv[2] ?? 'all'
if (only === 'all' || only === 'round') {
  let s = await start('Rust')
  for (const kind of KINDS) { if (kind.seed) { try { await kind.seed(s) } catch (e) { verdict(false, `Rust fills ${kind.name}`, e.message) } } }
  await changeAll(s)
  const byRust = await readAll(s)
  for (const [name, value] of Object.entries(byRust)) if (typeof value === 'string') verdict(false, `Rust reads ${name}`, value)
  const pinRust = await phone(1)
  verdict(pinRust.status === 200 && pinRust.said.authenticated && !(await phone(9)).said.authenticated, 'A paired phone is admitted, another is not', JSON.stringify(pinRust))
  await stop(s)
  // Its second start writes what only a filled folder needs.
  s = await start('Rust'); await stop(s)
  const filledByRust = files()
  console.log(`The Rust server left ${Object.keys(filledByRust).length} files.`)

  s = await start('Blood')
  const opened = await readAll(s)
  compareReads('Blood reads what Rust wrote', byRust, opened)
  const touched = changedFiles(filledByRust, files())
  verdict(touched.length === 0, 'Blood changes no file by opening the folder', touched.map((name) => `${name}\n         ${differences(filledByRust[name], files()[name]).slice(0, 5).join('\n         ')}`).join('\n       '))
  const pinBlood = await phone(1)
  same('Blood serves the same certificate and admits the same phone', pinRust, pinBlood)
  await changeAll(s)
  const byBlood = await readAll(s)
  await stop(s)
  verdict(broken().length === 0, 'Every JSON file is whole', broken())
  verdict(leftovers().length === 0, 'No temporary file is left', leftovers())
  const config = readFileSync(join(data, 'config.yaml'), 'utf8')
  const state = readFileSync(join(data, 'state.yaml'), 'utf8')
  verdict(config.includes('zzUnknownOwner') && config.includes('2.5') && config.includes('zzUnknown:') && config.includes('zzLater') && state.includes('zzPinned') && state.includes('zzRecents') && state.includes('zzLater'), 'Settings neither version knows are kept', `${config}\n${state}`)
  const future = files()['panel-scripts.json'].records.find((r) => r.manifest.id === 'essais.futur')
  same('The package of another version is kept whole', filledByRust['panel-scripts.json'].records.find((r) => r.manifest.id === 'essais.futur'), future)
  const beforeReturn = files()
  for (const name of ['telegram', 'slack', 'discord']) { const bare = ({ autoMirrorNewThreads, ...rest }) => rest; same(`Blood keeps all of ${name}-bridge.json`, bare(filledByRust[`${name}-bridge.json`]), bare(beforeReturn[`${name}-bridge.json`])) }

  s = await start('Rust')
  compareReads('Rust reads what Blood wrote', byBlood, await readAll(s))
  same('Rust serves the same certificate and admits the same phone', pinRust, await phone(1))
  const again = changedFiles(beforeReturn, files())
  console.log(`Opened again by Rust, files it rewrites: ${again.join(', ') || 'none'}`)
  await changeAll(s)
  verdict(broken().length === 0, 'Rust goes on writing', broken())
  await stop(s)
}

if (only === 'all' || only === 'both') {
  const other = [await freePort(), await freePort()]
  for (const [first, second] of [['Rust', 'Blood'], ['Blood', 'Rust']]) {
    const s = await start(first)
    const late = launch(second, { ports: other }); late.stopping = true
    const code = await Promise.race([late.ended, sleep(20_000).then(() => 'still running')])
    verdict(typeof code === 'number' && code !== 0 && /already running/.test(late.said), `${second} refuses a folder that ${first} holds`, `exit ${code}: ${late.said}`)
    late.stopping = true; late.child.kill()
    verdict(JSON.parse(readFileSync(join(data, 'runtime.json'), 'utf8')).pid === s.child.pid, `${first} keeps its runtime record`, '')
    await stop(s)
  }

  // Two servers started by hand are not refused: each change must still survive the other's.
  const s = await start('Rust')
  const hand = launch('Blood', { ports: other, daemon: false, args: ['--username', 'codenomad'] })
  for (let i = 0; ; i++) {
    if (hand.child.exitCode !== null || i > 300) throw new Error(`Blood beside Rust: ${hand.said}`)
    const r = await fetch(`${hand.base}/api/auth/login`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ username: 'codenomad', password: 'mot de passe été' }) }).catch(() => undefined)
    if (r?.ok) { hand.cookie = r.headers.getSetCookie().map((c) => c.split(';')[0]).join('; '); break }
    await sleep(100)
  }
  hand.workspace = (await must(hand, 'POST', 'api/workspaces', { path: repository })).id
  const refusals = []
  const attempt = async (f) => { for (let i = 0; i < 40; i++) { try { return await f() } catch (e) { refusals.push(e.message); await sleep(25) } } throw new Error(refusals.at(-1)) }
  await Promise.all([s, hand].map(async (one) => {
    for (let i = 0; i < 40; i++) {
      await attempt(() => must(one, 'PATCH', 'api/storage/config/ui', { together: { [`${one.kind}${i}`]: i } }))
      await attempt(() => must(one, 'PATCH', 'api/storage/state/ui', { together: { [`${one.kind}${i}`]: i } }))
      if (i % 4 === 0) await attempt(() => must(one, 'PATCH', `api/remote-control/devices/${DEVICES[one.kind === 'Rust' ? 0 : 1].id}`, { name: `${one.kind} ${i}` }))
      if (i % 10 === 0) await attempt(() => remember(one, 'global', `of-${one.kind.toLowerCase()}`, `Ensemble ${one.kind} ${i}`))
      if (i % 10 === 0) await attempt(() => note(one, 'preferences.set', { [one.kind]: i }))
    }
  }))
  const missing = []
  for (const path of ['config', 'state']) {
    const held = (await must(s, 'GET', `api/storage/${path}/ui`)).together ?? {}
    for (const kind of ['Rust', 'Blood']) for (let i = 0; i < 40; i++) if (held[`${kind}${i}`] !== i) missing.push(`${path} ${kind}${i}`)
  }
  verdict(missing.length === 0, 'Both at once: every setting of each is there', missing.join(', '))
  same('Both at once: each device name is there', ['Rust 36', 'Blood 36'], (await must(s, 'GET', 'api/remote-control/devices')).devices.slice(0, 2).map((d) => d.name))
  const texts = JSON.stringify(await recall(hand, 'global'))
  verdict(['Rust', 'Blood'].every((kind) => texts.includes(`Ensemble ${kind} 30`)), 'Both at once: the last memory of each is there', texts)
  const lines = readFileSync(join(data, 'logs/server.log'), 'utf8').split('\n').filter(Boolean)
  verdict(lines.every((line) => /^\d{4}-\d\d-\d\dT/.test(line) || /^\s/.test(line)), 'Both at once: the log has whole lines', lines.filter((line) => !/^\d{4}/.test(line)).slice(0, 5).join('\n'))
  console.log(`Refusals retried while both wrote: ${refusals.length}${refusals.length ? ` (${[...new Set(refusals)].slice(0, 3).join(' | ')})` : ''}`)
  await stop(hand); await stop(s)
}

if (only === 'all' || only === 'kill') {
  const torn = []
  for (let round = 0; round < 12; round++) {
    const s = await start('Blood')
    let writing = true
    const writers = KINDS.filter((kind) => kind.change).map(async (kind) => { while (writing) { try { await kind.change(s) } catch { await sleep(5) } } })
    await sleep(150 + round * 90)
    s.stopping = true; s.child.kill('SIGKILL'); await s.ended
    writing = false; await Promise.all(writers)
    torn.push(...broken().map((name) => `${round}: ${name}`))
  }
  verdict(torn.length === 0, 'Blood killed while writing leaves whole files', torn)
  const s = await start('Rust')
  const after = await readAll(s)
  const refused = Object.entries(after).filter(([, value]) => typeof value === 'string').map(([name, value]) => `${name}: ${value}`)
  verdict(refused.length === 0, 'Rust opens the folder after each kill', refused.join('\n       '))
  console.log(`Temporary files left by the kills: ${leftovers().length}`)
  await stop(s)
}

if (process.env.CN_COMPAT_DATA && !failed) rmSync(data, { recursive: true })
console.log(`${passed} ok, ${failed} failed`)
process.exit(failed ? 1 : 0)
