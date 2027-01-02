// Asks the Rust server and the Blood one the same requests in the same order, each on its own copy of the same invented
// data with its own OpenCode, and says where status, headers that matter, JSON or events differ. Reads, errors, writes,
// then the same reads after a restart, after each server took over the other's folder, and with OpenCode stopped.
// Started by replay.ps1. CN_REPLAY = the parts to run, comma separated (default: all), CN_REPLAY_ONLY = a regex of steps.
import { spawn, execFileSync } from 'node:child_process'
import { existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:http'
import net from 'node:net'
import { join } from 'node:path'
import { setup, parts } from './replay-steps.mjs'

const root = process.env.CN_REPLAY_ROOT
const wanted = process.env.CN_REPLAY?.split(',')
const only = process.env.CN_REPLAY_ONLY ? new RegExp(process.env.CN_REPLAY_ONLY) : null
const sleep = (ms) => new Promise((done) => setTimeout(done, ms))
const freePort = () => new Promise((done) => { const s = net.createServer().listen(0, '127.0.0.1', () => { const { port } = s.address(); s.close(() => done(port)) }) })
const STARTED = Date.now()

// ---- What is normal to differ: written once, applied to every answer and event.

function normalizer(side) {
  const names = new Map()
  const counts = {}
  const name = (kind, value) => names.get(value) ?? names.set(value, `<${kind}${(counts[kind] = (counts[kind] ?? 0) + 1)}>`).get(value)
  const forward = side.dir.replaceAll('\\', '/')
  const folders = [side.dir, forward, encodeURIComponent(side.dir), encodeURIComponent(forward), side.dir.replaceAll('\\', '\\\\')]
    .map((f) => new RegExp(f.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'gi'))
  const recent = (ms) => ms > STARTED - 86_400_000 && ms < Date.now() + 400 * 86_400_000
  const text = (s) => {
    // The workspace and the conversations are named by what they are, not by when they are first seen.
    for (const [key, value] of Object.entries(side.vars)) if (typeof value === 'string' && /^(ses_|dth_|msn_|aut_|[0-9a-f]{8}-)/.test(value)) s = s.replaceAll(value, `<${key}>`)
    for (const folder of folders) s = s.replace(folder, '<root>')
    // Named after the folder or the moment.
    s = s.replace(/worktree-[0-9a-f]{18,}/g, 'worktree-<hash>').replace(/\b\d{8}-\d{6}-[0-9a-f]{8}\b/g, '<temporary>')
    for (const port of side.ports) s = s.replaceAll(`:${port}`, ':<port>')
    return s
      .replace(/\b(ses|msg|prt|evt|per|que|frm|msn|run|pas|stp|dth|dmsg|aut|job|wks|cal|pty|cmd)_[0-9A-Za-z]{12,}/g, (m, kind) => name(kind, m))
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, (m) => name('uuid', m))
      // A date of this run keeps its shape only.
      .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:?\d\d)?/g, (m) => recent(Date.parse(m)) ? m.replace(/\d/g, '0') : m)
  }
  // What each server derives from its own folder, ids or secrets: equal values keep one name. The takeover compares
  // the two servers on one folder, where they must be the very same.
  const OWN = /^(revision|owner|identity|directoryIdentity|scopeKey|expectation|vapidPublicKey)$/
  // Made anew at each start: only that it is there.
  const PER_START = /^(startId|connection|source)$/
  // A cursor is base64 JSON that names the folder and an id.
  const cursor = (s) => {
    if (!s.startsWith('eyJ')) return
    try { return { cursor: walk(JSON.parse(Buffer.from(s, 'base64url').toString())) } } catch {}
  }
  const walk = (v, key = '') => {
    // Each build names itself, and each server has its port.
    if (key === 'serverVersion' || key === 'localPort') return `<${key}>`
    if (typeof v === 'string') return PER_START.test(key) && /^[0-9a-f-]{36}$/.test(v) ? '<per start>' : OWN.test(key) ? name(key, v) : cursor(v) ?? text(v)
    if (typeof v === 'number') return recent(v) ? '<ms>' : recent(v * 1000) && Number.isInteger(v) ? '<s>' : v
    // The order of the capabilities says nothing.
    if (Array.isArray(v)) return (key === 'capabilities' ? [...v].sort() : v).map((x) => walk(x))
    if (v && typeof v === 'object') return Object.fromEntries(Object.entries(v).map(([k, x]) => [text(k), walk(x, k)]))
    return v
  }
  return (v) => walk(v)
}

function differences(a, b, at = '', out = []) {
  if (Object.is(a, b) || out.length >= 12) return out
  const kind = (v) => (Array.isArray(v) ? 'array' : v === null ? 'null' : typeof v)
  if (kind(a) !== kind(b) || !['array', 'object'].includes(kind(a))) {
    const show = (v) => (v === undefined ? 'absent' : JSON.stringify(v).slice(0, 160))
    out.push(`${at || '.'}: ${show(a)} | ${show(b)}`)
    return out
  }
  for (const key of new Set([...Object.keys(a), ...Object.keys(b)])) differences(a[key], b[key], `${at}.${key}`, out)
  return out
}

const HEADERS = /^(content-type|cache-control|content-disposition|content-security-policy|x-content-type-options|referrer-policy|x-frame-options|cross-origin-\S+|location|allow|retry-after|etag|accept-ranges|content-range|x-codenomad-\S+)$/
function headers(h) {
  const out = {}
  for (const [k, v] of h) if (HEADERS.test(k)) out[k] = k === 'content-type' ? v.toLowerCase().replaceAll(' ', '') : k === 'etag' ? '(set)' : v
  const cookies = h.getSetCookie?.() ?? []
  if (cookies.length) out['set-cookie'] = cookies.map((c) => c.replace(/=[^;]*/, '=<value>').replace(/(Expires=)[^;]*/i, '$1<date>'))
  return out
}

// ---- A side: its folder, its environment, its OpenCode, its server.

async function makeSide(kind, exe, folder) {
  const dir = join(root, folder)
  const home = join(dir, 'home')
  const env = {
    ...process.env,
    HOME: home, USERPROFILE: home, APPDATA: join(home, 'AppData', 'Roaming'), LOCALAPPDATA: join(home, 'AppData', 'Local'),
    ProgramData: join(dir, 'program-data'), TEMP: join(dir, 'tmp'), TMP: join(dir, 'tmp'),
    XDG_CONFIG_HOME: join(home, '.config'), XDG_DATA_HOME: join(home, '.local', 'share'), XDG_STATE_HOME: join(home, '.local', 'state'),
    XDG_CACHE_HOME: join(home, '.cache'), OPENCODE_CONFIG_DIR: join(dir, 'opencode-config'), OPENCODE_DB: join(dir, 'opencode.db'),
    HOMEDRIVE: home.slice(0, 2), HOMEPATH: home.slice(2),
  }
  for (const key of ['HOME', 'APPDATA', 'LOCALAPPDATA', 'ProgramData', 'TEMP', 'XDG_CONFIG_HOME', 'XDG_DATA_HOME', 'XDG_STATE_HOME', 'XDG_CACHE_HOME', 'OPENCODE_CONFIG_DIR']) mkdirSync(env[key], { recursive: true })
  const side = { kind, exe, dir, env, data: join(dir, 'server'), repo: join(dir, 'trial-repository'), ports: [await freePort()], vars: {}, events: [], kinds: new Set(), told: 0, log: '' }
  mkdirSync(side.data, { recursive: true })
  return side
}

function spawnQuiet(side, exe, args, env = side.env) {
  const child = spawn(exe, args, { cwd: side.dir, env, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] })
  child.said = ''
  for (const pipe of [child.stdout, child.stderr]) pipe.on('data', (b) => { child.said = (child.said + b).slice(-6000) })
  child.on('error', (e) => { child.said += e.message })
  child.ended = new Promise((done) => child.on('exit', done))
  return child
}

export async function startOpenCode(side) {
  const record = join(side.env.XDG_STATE_HOME, 'opencode', 'service.json')
  rmSync(record, { force: true })
  side.opencode = spawnQuiet(side, 'opencode.exe', ['serve', '--service', '--hostname', '127.0.0.1', '--port', '0', '--print-logs'])
  for (let i = 0; !existsSync(record); i++) {
    if (side.opencode.exitCode !== null || i > 600) throw new Error(`${side.kind}: OpenCode did not start: ${side.opencode.said}`)
    await sleep(100)
  }
  side.service = JSON.parse(readFileSync(record, 'utf8'))
}

export async function openCode(side, path, body, method = body ? 'POST' : 'GET', left = 100) {
  const r = await fetch(`${side.service.url.replace(/\/$/, '')}${path}`, { method, body: body && JSON.stringify(body),
    headers: { authorization: `Basic ${Buffer.from(`opencode:${side.service.password}`).toString('base64')}`, 'content-type': 'application/json' } })
  const said = await r.text()
  // A service that has just started asks to be asked again.
  if (r.status === 503 && left) { await sleep(200); return openCode(side, path, body, method, left - 1) }
  if (!r.ok) throw new Error(`${side.kind} OpenCode ${path}: ${r.status} ${said.slice(0, 200)}`)
  return said ? (JSON.parse(said).data ?? JSON.parse(said)) : null
}

const PASSWORD = 'replay-password-0123456789'

async function startServer(side) {
  side.server = spawnQuiet(side, side.exe, ['serve', '--config', join(side.data, 'config.json'), '--https=false', '--http=true',
    '--http-port', `${side.ports.at(-1)}`, '--workspace-root', side.dir, '--username', 'trial'], { ...side.env, CODENOMAD_SERVER_PASSWORD: PASSWORD })
  side.base = `http://127.0.0.1:${side.ports.at(-1)}`
  for (let i = 0; ; i++) {
    if (side.server.exitCode !== null || i > 600) throw new Error(`${side.kind} did not start: ${side.server.said}`)
    try { await fetch(`${side.base}/api/auth/status`); break } catch { await sleep(100) }
  }
  const login = await fetch(`${side.base}/api/auth/login`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ username: 'trial', password: PASSWORD }) })
  if (!login.ok) throw new Error(`${side.kind} refused the sign-in: ${login.status}`)
  side.cookie = login.headers.getSetCookie().map((c) => c.split(';')[0]).join('; ')
  listen(side)
  const opened = await ask(side, 'POST', 'api/workspaces', { path: side.repo })
  if (opened.status >= 300) throw new Error(`${side.kind} did not open the repository: ${opened.status} ${opened.raw}`)
  side.vars.w = opened.body.id
}

async function stopServer(side) {
  side.stream?.abort()
  await ask(side, 'POST', 'api/host/shutdown').catch(() => {})
  const timer = setTimeout(() => side.server.kill(), 15_000)
  await side.server.ended
  clearTimeout(timer)
}

function listen(side) {
  side.stream = new AbortController()
  const url = `${side.base}/api/events?clientId=replay&connectionId=replay-${side.ports.at(-1)}`
  fetch(url, { headers: { cookie: side.cookie }, signal: side.stream.signal }).then(async (r) => {
    let pending = ''
    for await (const chunk of r.body.pipeThrough(new TextDecoderStream())) {
      const blocks = (pending += chunk).split(/\r?\n\r?\n/)
      pending = blocks.pop()
      for (const block of blocks) {
        const data = block.split(/\r?\n/).filter((l) => l.startsWith('data:')).map((l) => l.slice(5).trimStart()).join('\n')
        if (!data) continue
        try { side.events.push(JSON.parse(data)); side.heard = Date.now() } catch { side.events.push({ type: '(not JSON)', data }) }
      }
    }
  }).catch(() => {})
}

// ---- Asking

const fill = (side, v) => {
  if (typeof v === 'string') return v.replace(/\{(\w+)\}/g, (m, k) => k === 'd' ? encodeURIComponent(side.repo) : k === 'D' ? side.repo : k === 'root' ? side.dir : k === 'base' ? side.base : side.vars[k] ?? m)
  if (Array.isArray(v)) return v.map((x) => fill(side, x))
  if (v && typeof v === 'object') return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, fill(side, x)]))
  return v
}

export async function ask(side, method, path, body, extra = {}) {
  const raw = typeof extra.raw === 'string'
  const sent = { cookie: side.cookie ?? '', origin: side.base, ...(body === undefined && !raw ? {} : { 'content-type': 'application/json' }), ...extra.headers }
  try {
    const r = await fetch(`${side.base}/${path}`, { method, headers: fill(side, sent), redirect: 'manual',
      body: raw ? extra.raw : body === undefined ? undefined : JSON.stringify(body), signal: AbortSignal.timeout(extra.timeout ?? 30_000) })
    const bytes = Buffer.from(await r.arrayBuffer())
    const said = bytes.toString('utf8')
    let parsed
    try { parsed = JSON.parse(said) } catch { parsed = /html/.test(r.headers.get('content-type') ?? '') ? `(a page)` : said.length > 4000 ? `(${bytes.length} bytes)` : said }
    return { status: r.status, headers: headers(r.headers), body: parsed, raw: said.slice(0, 400) }
  } catch (e) {
    return { status: `no answer (${e.name})`, headers: {}, body: null, raw: e.message }
  }
}

const tally = { same: 0, differ: 0 }
const asked = []
const found = []

// Differences which are decided: which steps, which lines, why. `gaps/server-parity.md` tells them.
const KNOWN = [
  [/worktrees/, /^body\.defaultDirectory/, 'Rust mixes the slashes'],
  [/api\/meta/, /^body\.serverSelfUpdate\.reason/, 'neither test build updates itself'],
  [/api\/(server|desktop)\/update/, /./, 'not ported'],
  [/panel-scripts\/catalog|workspaces\/\{w\}\/integrations/, /./, 'Blood ignores the proxy which keeps these offline'],
  [/opencode\/service/, /^body\.checkError/, 'the same'],
  [/login-start/, /^body\.state/, 'a test build of Blood has no start entry'],
  [/^folder of .*files\?/, /directoryIdentity/, 'each server writes it its own way'],
  [/previews\//, /^(body\.(error|message)|Rust|Blood)/, 'no interface bundle here'],
  [/remote-servers\/probe/, /^headers\.cache-control/, 'Blood lets no cache keep the refusal'],
  [/binary that is none/, /^(body\.error|Rust|Blood)/, 'each system words the spawn error'],
  [/OpenCode stopped: (GET .*(worktrees|git-status|pending-requests|subagent-depth)|reply|favorite|open a workspace)/, /./, 'Blood answers, and says why'],
]

function judge(title, lines) {
  lines = lines.filter((line) => !KNOWN.some(([step, what]) => step.test(title) && what.test(line.trim().replace(/^\./, ''))))
  // Both answers, shown under the lines of a refusal.
  if (lines.every((line) => /^(Rust|Blood) /.test(line))) lines = []
  if (!lines.length) { tally.same++; return }
  tally.differ++
  found.push(title)
  console.log(`DIFF ${title}\n       ${lines.join('\n       ')}`)
}

async function settle(sides) {
  const from = Date.now()
  await sleep(350)
  while (sides.some((s) => Date.now() - (s.heard ?? 0) < 400) && Date.now() - from < 3000) await sleep(100)
}

// A body the framework of the Rust server refuses is told as plain text; Blood says {error}, with the same status.
const refusedByFramework = (a, b) => a.status === b.status && typeof a.body === 'string' && /^Failed to (parse|deserialize)/.test(a.body) && typeof b.body?.error === 'string'

const NOISE = /^server\.connected$/
function eventsOf(side) {
  const heard = side.events.splice(0)
    // A ping is a time alone.
    .filter((e) => !NOISE.test(e.type) && !(e.type === undefined && 'ts' in e))
    // OpenCode's own stream: which events come, not when.
    .map((e) => e.type === 'instance.event' ? { type: 'instance.event', event: e.event?.type } : e)
  return heard.map(side.normal)
}

function compareEvents(title, sides) {
  const [a, b] = sides.map(eventsOf)
  const own = (list) => {
    const others = list.filter((e) => e.type !== 'instance.event' && e.type !== 'workspace.filesChanged')
    const files = [...new Set(list.filter((e) => e.type === 'workspace.filesChanged').map((e) => JSON.stringify(e)))].sort().map((e) => JSON.parse(e))
    return [...others, ...files]
  }
  for (const [i, list] of [a, b].entries()) sides[i].told += list.filter((e) => e.type === 'workspace.filesChanged').length
  // When OpenCode says something depends on what it was doing: its kinds are compared once per part.
  for (const [i, list] of [a, b].entries()) for (const e of list) if (e.type === 'instance.event') sides[i].kinds.add(e.event)
  const lines = differences(own(a), own(b), 'events')
  if (lines.length) {
    const sorted = (list) => own(list).map((e) => JSON.stringify(e)).sort()
    const order = JSON.stringify(sorted(a)) === JSON.stringify(sorted(b)) ? ['(the same events in another order)'] : []
    judge(`${title} [events]`, order.length ? order : [`Rust: ${own(a).map((e) => e.type).join(' ')}`, `Blood: ${own(b).map((e) => e.type).join(' ')}`, ...lines])
  } else if (own(a).length) tally.same++
}

/** One request to both. `extra.save` keeps a value of the answer under a name, `extra.pick` compares only a part. */
async function step(sides, part, [title, method, path, body, extra = {}]) {
  const label = `${part}: ${title ?? `${method} ${path}`}`
  if (only && !only.test(label) && !extra.save && !extra.always) return
  const answers = []
  for (const side of sides) {
    await extra.before?.(side)
    const answer = await ask(side, method, fill(side, path), fill(side, body), extra)
    for (const [name, get] of Object.entries(extra.save ?? {})) {
      try { side.vars[name] = get(answer.body) } catch { side.vars[name] = `(no ${name})` }
    }
    answers.push(answer)
  }
  asked.push(`${method} ${path.split('?')[0]}`)
  const shown = answers.map((x, i) => ({ status: x.status, headers: sides[i].normal(x.headers), body: sides[i].normal(extra.pick ? (() => { try { return extra.pick(x.body) } catch { return x.body } })() : x.body) }))
  let lines = differences(shown[0].status, shown[1].status, 'status')
  differences(shown[0].headers, shown[1].headers, 'headers', lines)
  differences(shown[0].body, shown[1].body, 'body', lines)
  if (refusedByFramework(shown[0], shown[1])) lines = []
  if (lines.length && answers.some((x) => x.status >= 300)) lines.push(`Rust ${answers[0].status} ${answers[0].raw.slice(0, 200)}`, `Blood ${answers[1].status} ${answers[1].raw.slice(0, 200)}`)
  judge(label, lines)
  if (process.env.CN_REPLAY_VERBOSE) console.log(`     ${label} -> ${answers.map((x) => x.status).join('/')} ${answers[0].raw.slice(0, 160)}`)
  // A Stats read saves its cache, and tells it.
  if (method !== 'GET' || path.includes('service-usage')) await settle(sides)
  // Reconnecting to OpenCode pauses before its last events.
  if (path === 'api/opencode/service') await sleep(4000)
  compareEvents(label, sides)
  return shown
}

// ---- The run

const sides = [await makeSide('Rust', process.env.CN_RUST_SERVER, 'a'), await makeSide('Blood', process.env.CN_OTHER_SERVER, 'b')]
// A small local site, which previews, SideCars and saved servers may point at.
const site = createServer((req, res) => { res.setHeader('content-type', 'text/html'); res.end(`<!doctype html><title>Site</title><p>${req.method} ${req.url}</p>`) }).listen(0, '127.0.0.1')
await new Promise((done) => site.once('listening', done))
// The model of try.ps1 beside the dead one of run.ps1, for the conversations which ask for it: nothing leaves the PC.
const portFile = join(root, 'model.port')
const model = spawn(process.execPath, [join(import.meta.dirname, 'try-model.mjs'), portFile], { cwd: root, windowsHide: true, stdio: 'ignore' })
for (let i = 0; !existsSync(portFile) && i < 100; i++) await sleep(100)
const config = JSON.parse(process.env.OPENCODE_CONFIG_CONTENT)
config.enabled_providers.push('trial')
config.providers.trial = { package: config.providers.none.package, settings: { baseURL: `http://127.0.0.1:${readFileSync(portFile, 'utf8')}/v1`, apiKey: 'none' }, models: { trial: {} } }
for (const side of sides) {
  side.vars.site = `${site.address().port}`
  side.env.OPENCODE_CONFIG_CONTENT = JSON.stringify(config)
  await setup(side, { startOpenCode, openCode })
  await startServer(side)
  side.normal = normalizer(side)
}
await settle(sides)
sides.forEach((s) => s.events.splice(0))

const kept = new Map()
const runs = (name) => !wanted || wanted.includes(name)
async function run(name, steps) {
  console.log(`\n=== ${name}`)
  const before = { ...tally }
  sides.forEach((s) => s.kinds = new Set())
  for (const one of steps) {
    if (typeof one === 'function') { await one(sides, { ask, openCode, sleep, judge: (title, a, b) => judge(`${name}: ${title}`, differences(a, b)) }); continue }
    const shown = await step(sides, name, one)
    if (shown) kept.set(`${name} ${one[0] ?? one[2]}`, shown)
  }
  const [a, b] = sides.map((s) => [...s.kinds].sort())
  if (differences(a, b).length) judge(`${name}: kinds of OpenCode events`, [`Rust: ${a}`, `Blood: ${b}`])
  console.log(`--- ${name}: ${tally.same - before.same} same, ${tally.differ - before.differ} differ`)
}

for (const name of ['reads', 'errors', 'writes', 'agents']) if (runs(name)) await run(name, parts[name])

if (runs('restart')) {
  for (const side of sides) await stopServer(side)
  for (const side of sides) await startServer(side)
  await settle(sides)
  sides.forEach((s) => s.events.splice(0))
  await run('after restart', parts.reads)

  // Each server takes over the folder, the OpenCode and the repository the other wrote.
  for (const side of sides) await stopServer(side)
  const [a, b] = sides
  ;[a.exe, b.exe] = [b.exe, a.exe]
  for (const side of sides) await startServer(side)
  await settle(sides)
  sides.forEach((s) => s.events.splice(0))
  console.log('\n=== taken over (left: Blood on the folder Rust wrote, right: Rust on the one Blood wrote)')
  await run('taken over', parts.reads)
  console.log('\n=== taken over, each against what the writer itself answered on that folder')
  for (const [i, side] of sides.entries()) {
    const before = { ...tally }
    for (const [title, , path] of parts.reads) {
      const [was, now] = ['after restart', 'taken over'].map((part) => kept.get(`${part} ${title ?? path}`)?.[i])
      if (!was || !now) continue
      judge(`folder of ${i ? 'Blood, read by Rust' : 'Rust, read by Blood'}: ${title ?? path}`, differences(was, now))
    }
    console.log(`--- folder ${side.dir.slice(-1)}: ${tally.same - before.same} same, ${tally.differ - before.differ} differ`)
  }
  for (const side of sides) await stopServer(side)
  ;[a.exe, b.exe] = [b.exe, a.exe]
  for (const side of sides) await startServer(side)
  await settle(sides)
  sides.forEach((s) => s.events.splice(0))
}

if (runs('stopped')) {
  for (const side of sides) { side.opencode.kill(); await side.opencode.ended }
  await run('OpenCode stopped', parts.stopped)
}

for (const side of sides) { await stopServer(side); side.opencode.kill() }
site.close()
model.kill()

const declared = JSON.parse(execFileSync(process.execPath, [join(import.meta.dirname, 'inventory.mjs'), '--json', ...(process.env.CN_RUST_SOURCES ? ['--rust', process.env.CN_RUST_SOURCES] : [])], { encoding: 'utf8' }))
const shape = (line) => {
  const [method, path] = line.split(' ')
  const parts = `/${path}`.split('/')
  return (route) => {
    const [m, p] = route.split(' ')
    const wantedParts = p.split('/')
    return (m === method || m === 'ANY') && (p.endsWith('/*') ? parts.length >= wantedParts.length : parts.length === wantedParts.length)
      && wantedParts.every((w, i) => w === '*' || w === parts[i] || (w === ':x' && parts[i] !== undefined))
  }
}
const covered = new Set(asked.flatMap((line) => declared.filter(shape(line))))
console.log(`\nRoutes asked: ${covered.size} of ${declared.length}. Not asked:\n${declared.filter((r) => !covered.has(r)).join('\n')}`)
console.log(`workspace.filesChanged told: Rust ${sides[0].told}, Blood ${sides[1].told}`)
console.log(`\n${tally.same} same, ${tally.differ} differ`)
process.exit(0)
