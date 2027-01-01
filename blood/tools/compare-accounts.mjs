// One scenario about provider accounts, played on the Rust server then on the Blood one, with kills.
// A relay stands between them and the private OpenCode of client\live\run.ps1: it answers for the accounts, the
// failed turns and what is sent, and injects the failures into the event stream. The tokens are about to expire,
// so neither server calls a provider. The expiry is part of an account's identity: it does not move.
//   $env:CN_NODE = (Get-Command node).Source; $env:CN_OTHER_SERVER = '<codenomad blood server exe>'
//   pwsh -NoProfile -File blood\client\live\run.ps1 -Program blood\tools\compare-accounts.ps1
import { spawn } from 'node:child_process'
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'
import http from 'node:http'
import { createServer } from 'node:net'
import path from 'node:path'

const repository = process.env.CN_LIVE_REPOSITORY
const root = path.dirname(repository)
const state = process.env.XDG_STATE_HOME
const service = JSON.parse(readFileSync(path.join(state, 'opencode', 'service.json'), 'utf8'))
const upstream = new URL(service.url)
const authorization = `Basic ${Buffer.from(`opencode:${service.password}`).toString('base64')}`
const sleep = (ms) => new Promise((done) => setTimeout(done, ms))

// ---- The relay

let world
const streams = new Set()
const reset = () => (world = { active: 'cred_a', sessions: new Map(), activations: [], synthetics: [], prompts: [], slow: 0, expires: Date.now() + 60_000 })
reset()

const send = (res, status, body) => {
  res.writeHead(status, { 'content-type': 'application/json' })
  res.end(body === undefined ? undefined : JSON.stringify(body))
}
const location = () => ({ directory: repository })
const credential = (id) => ({
  id, integrationID: 'anthropic', label: 'default', active: world.active === id,
  value: { type: 'oauth', methodID: 'fixture', access: `secret-${id}`, refresh: `secret-refresh-${id}`, expires: world.expires },
})

function answer(req, res, url, body) {
  const [, , kind, id, sub] = url.pathname.split('/')
  if (req.method === 'GET' && url.pathname === '/api/credential') return send(res, 200, { data: [credential('cred_a'), credential('cred_b')] }), true
  if (req.method === 'POST' && kind === 'credential' && sub === 'activate') {
    world.activations.push(id)
    setTimeout(() => { world.active = id; res.writeHead(204).end() }, world.slow)
    return true
  }
  if (req.method === 'GET' && kind === 'integration' && id === 'anthropic') {
    const order = world.active === 'cred_a' ? ['cred_a', 'cred_b'] : ['cred_b', 'cred_a']
    return send(res, 200, { location: location(), data: { id, connections: order.map((c) => ({ type: 'credential', id: c, label: 'default', method: 'oauth' })) } }), true
  }
  if (req.method === 'GET' && kind === 'provider' && (id === 'anthropic' || id === 'fakeco')) {
    return send(res, 200, { location: location(), data: id === 'anthropic' ? { id, integrationID: id } : { id } }), true
  }
  const session = kind === 'session' && world.sessions.get(id)
  if (!session) return false
  if (req.method === 'GET' && sub === 'inbox') return send(res, 200, { data: [] }), true
  if (req.method === 'GET' && sub === 'message') {
    const rows = [{ id: `msg_${session.name}`, type: 'assistant', error: session.error }]
    if (session.sent) rows.unshift(session.sent)
    return send(res, 200, { data: rows }), true
  }
  if (req.method === 'POST' && sub === 'synthetic') {
    const sent = JSON.parse(body)
    world.synthetics.push({ session: session.name, id: sent.id, waited: sent.metadata?.waited })
    session.sent = { ...sent, type: 'synthetic' }
    return send(res, 200, { data: {} }), true
  }
  if (req.method === 'POST' && (sub === 'prompt' || sub === 'command')) {
    world.prompts.push(session.name)
    return send(res, 200, { data: { id: 'msg_prompt' } }), true
  }
  return false
}

const relay = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://relay')
  const chunks = []
  req.on('data', (chunk) => chunks.push(chunk))
  req.on('end', () => {
    const body = Buffer.concat(chunks)
    if (answer(req, res, url, body.toString())) return
    const session = req.method === 'GET' && /^\/api\/session\/([^/]+)$/.exec(url.pathname)
    const patched = session && world.sessions.get(session[1])
    const out = http.request({ host: upstream.hostname, port: upstream.port, method: req.method, path: req.url, headers: { ...req.headers, host: upstream.host, 'accept-encoding': 'identity' } }, (from) => {
      if (url.pathname === '/api/event') {
        res.writeHead(from.statusCode, from.headers)
        streams.add(res)
        res.on('close', () => { streams.delete(res); from.destroy() })
        // Whole events only, so that an injected one never lands inside another.
        let held = ''
        from.setEncoding('utf8')
        from.on('data', (text) => {
          held += text
          const end = held.lastIndexOf('\n\n')
          if (end >= 0) { res.write(held.slice(0, end + 2)); held = held.slice(end + 2) }
        })
        from.on('end', () => res.end())
        return
      }
      if (patched) {
        const parts = []
        from.on('data', (chunk) => parts.push(chunk))
        from.on('end', () => {
          const record = JSON.parse(Buffer.concat(parts))
          record.data.model = { providerID: patched.provider, id: 'm' }
          send(res, from.statusCode, record)
        })
        return
      }
      res.writeHead(from.statusCode, from.headers)
      from.pipe(res)
    })
    out.on('error', () => res.destroy())
    out.end(body)
  })
})

// ---- The servers

const freePort = () => new Promise((done) => {
  const probe = createServer().listen(0, '127.0.0.1', () => { const { port } = probe.address(); probe.close(() => done(port)) })
})

async function real(method, pathname, body) {
  const answered = await fetch(new URL(pathname, upstream), { method, headers: { authorization, 'content-type': 'application/json' }, body: body && JSON.stringify(body) })
  return answered.json()
}

async function session(name, provider, retryAfterMs) {
  const { data } = await real('POST', '/api/session', { location: location(), title: name })
  world.sessions.set(data.id, { name, provider, error: { type: 'provider.quota', ...(retryAfterMs && { retryAfterMs }) } })
  return data.id
}

let events = 0
function emit(type, data) {
  const event = { id: `evt_fixture_${Date.now()}_${events++}`, type, created: Date.now(), location: location(), data }
  for (const stream of streams) stream.write(`data: ${JSON.stringify(event)}\n\n`)
}
const fail = (id) => emit('session.execution.failed', { sessionID: id, error: world.sessions.get(id).error })

async function until(check, ms = 20_000) {
  for (const end = Date.now() + ms; Date.now() < end; await sleep(100)) if (await check()) return true
  return false
}

const sorted = (text) => Object.fromEntries(Object.entries(JSON.parse(text)).sort())
const find = (dir, name) => readdirSync(dir, { recursive: true }).map(String).find((entry) => path.basename(entry) === name)

async function play(name, exe, relayState) {
  reset()
  const dir = path.join(root, `accounts-${name}`)
  mkdirSync(dir, { recursive: true })
  const port = await freePort()
  const base = `http://127.0.0.1:${port}`
  const password = 'fixture-password'
  const waits = () => { const file = find(dir, 'quota-waits.json'); return file ? readFileSync(path.join(dir, file), 'utf8') : '' }
  // A window that listens: a server reads OpenCode's events for its windows.
  let server, cookie, workspace, window, heard = ''
  const listen = async () => {
    window = new AbortController()
    const answered = await fetch(`${base}/api/events?clientId=compare&connectionId=${Date.now()}`, { headers: { cookie }, signal: window.signal })
    void (async () => { try { for await (const chunk of answered.body) heard += Buffer.from(chunk) } catch {} })()
  }
  const ask = async (method, route, body) => {
    const answered = await fetch(`${base}/${route}`, { method, headers: { cookie, 'content-type': 'application/json' }, body: body && JSON.stringify(body), signal: AbortSignal.timeout(20_000) })
    return { status: answered.status, text: await answered.text() }
  }
  const start = async () => {
    server = spawn(exe, ['serve', '--config', path.join(dir, 'config.json'), '--https=false', '--http=true', '--http-port', String(port), '--workspace-root', root, '--username', 'trial'], {
      cwd: root, windowsHide: true, stdio: ['ignore', 'ignore', 'pipe'], env: { ...process.env, CODENOMAD_SERVER_PASSWORD: password, XDG_STATE_HOME: relayState },
    })
    server.errors = ''
    server.stderr.on('data', (chunk) => (server.errors += chunk))
    if (!(await until(() => fetch(`${base}/api/auth/status`).then(() => true, () => false)))) throw new Error(`${name} did not start: ${server.errors}`)
    const login = await fetch(`${base}/api/auth/login`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ username: 'trial', password }) })
    cookie = login.headers.getSetCookie().map((c) => c.split(';')[0]).join('; ')
    const opened = await ask('POST', 'api/workspaces', { path: repository })
    if (opened.status >= 300) throw new Error(`${name} did not open the repository: ${opened.status} ${opened.text.slice(0, 200)}`)
    workspace = JSON.parse(opened.text).id
    heard = ''
    await listen()
    if (!(await until(() => streams.size > 0))) throw new Error(`${name} did not follow OpenCode's events`)
    await sleep(1500)
  }
  const kill = async () => {
    const gone = new Promise((done) => server.once('exit', done))
    server.kill('SIGKILL')
    await gone
    window.abort()
    await until(() => streams.size === 0)
  }
  const sentBy = (who) => world.synthetics.filter((row) => row.session === who)
  // The quota notices heard, not the other events that name a conversation.
  const notices = () => heard.split('\n').filter((line) => line.includes('"quotaWaits"'))
  const announced = (id) => notices().some((line) => line.includes(`"${id}"`))
  const prompt = (id) => ask('POST', `workspaces/${workspace}/instance/api/session/${id}/prompt`, { text: 'hello' }).then((a) => a.status, () => 'cut')
  const policy = (enabled) => ask('PUT', `api/workspaces/${workspace}/provider-accounts/anthropic`, { directory: repository, enabled })
  const seen = {}
  const note = (key, value) => { seen[key] = value; console.log(`  ${name} ${key}: ${JSON.stringify(value)}`) }
  try {
    await start()
    const read = await ask('GET', `api/workspaces/${workspace}/provider-accounts/anthropic?directory=${encodeURIComponent(repository)}`)
    note('accounts', [read.status, sorted(read.text)])
    const written = await policy(true)
    note('turned on', [written.status, sorted(written.text)])

    const one = await session('switch', 'anthropic')
    fail(one)
    await until(() => sentBy('switch').length)
    await sleep(1000)
    note('refused turn', { activations: world.activations, sent: sentBy('switch') })
    note('prompt after the switch', { status: await prompt(one), forwarded: world.prompts.length, activations: world.activations.length })

    const two = await session('wait', 'fakeco', 20_000)
    fail(two)
    note('wait on disk', await until(() => waits().includes(two), 10_000))
    note('wait announced', await until(() => announced(two), 5000))
    await kill()
    await start()
    await until(() => sentBy('wait').length, 40_000)
    await sleep(3000)
    note('killed during a wait', { sent: sentBy('wait') })

    const three = await session('cancelled', 'fakeco', 10_000)
    fail(three)
    await until(() => waits().includes(three), 10_000)
    const dropped = await ask('DELETE', `api/quota-waits/${three}`)
    await sleep(16_000)
    note('cancelled wait', { status: dropped.status, sent: sentBy('cancelled') })

    // A stop made in OpenCode, and the server killed as soon as its clients are told the wait is gone.
    const stopped = await session('stopped', 'fakeco', 10_000)
    fail(stopped)
    const shown = await until(() => announced(stopped) && waits().includes(stopped), 10_000)
    heard = ''
    emit('session.execution.interrupted', { sessionID: stopped })
    const gone = await until(() => notices().length && !announced(stopped), 5000)
    await kill()
    note('stop: notice shown, then gone, row still on disk', { shown, gone, left: waits().includes(stopped) })
    await start()
    await sleep(16_000)
    note('stopped then killed', { sent: sentBy('stopped') })

    world.active = 'cred_a'
    world.activations = []
    world.slow = 4000
    const four = await session('switching', 'anthropic')
    fail(four)
    await until(() => world.activations.length)
    await kill()
    await sleep(4500)
    world.slow = 0
    await start()
    await until(() => sentBy('switching').length, 20_000)
    await sleep(3000)
    note('killed during a switch', { active: world.active, activations: world.activations, sent: sentBy('switching') })

    // A prompt that switches: the refused turn marks the account, which is then made active again.
    const marking = await session('marking', 'anthropic')
    world.active = 'cred_a'
    fail(marking)
    await until(() => sentBy('marking').length)
    await sleep(1000)
    world.active = 'cred_a'
    world.activations = []
    world.slow = 4000
    const five = await session('held', 'anthropic')
    const status = prompt(five)
    await until(() => world.activations.length)
    await kill()
    const cut = await status
    await sleep(4500)
    world.slow = 0
    await start()
    await sleep(8000)
    note('killed during a prompt switch', { status: cut, forwarded: world.prompts.filter((p) => p === 'held').length })

    await policy(false)
    world.active = 'cred_a'
    world.activations = []
    const six = await session('off', 'anthropic')
    fail(six)
    await sleep(8000)
    note('auto-select off', { activations: world.activations, sent: sentBy('off'), status: await prompt(six) })
    const leaked = [waits(), server.errors, heard].some((text) => text.includes('secret-'))
    note('a token in the waits, the errors or the events', leaked)
  } finally {
    window?.abort()
    writeFileSync(path.join(dir, 'errors.log'), server?.errors ?? '')
    server?.kill('SIGKILL')
  }
  return seen
}

await new Promise((done) => relay.listen(0, '127.0.0.1', done))
const relayState = path.join(root, 'relay-state')
mkdirSync(path.join(relayState, 'opencode'), { recursive: true })
writeFileSync(path.join(relayState, 'opencode', 'service.json'), JSON.stringify({ ...service, url: `http://127.0.0.1:${relay.address().port}` }))

const servers = [['rust', process.env.CN_RUST_SERVER ?? 'R:\\cn-cargo\\rune-bump\\debug\\codenomad-rs.exe'], ['blood', process.env.CN_OTHER_SERVER]]
const results = []
for (const [name, exe] of servers) {
  if (!exe || !existsSync(exe)) throw new Error(`Missing the ${name} server: ${exe}`)
  results.push(await play(name, exe, relayState))
}
const shown = (value) => JSON.stringify(value)
const differing = Object.keys(results[0]).filter((key) => shown(results[0][key]) !== shown(results[1][key]))
console.log(differing.length ? `\nDiffering: ${differing.join(', ')}` : '\nThe same on both servers.')
relay.closeAllConnections()
relay.close()
process.exit(0)
