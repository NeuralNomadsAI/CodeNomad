// The proof that HTTPS pairing works on a server's and a client's TLS. Run it once with today's AWS-LC builds as
// --server/--app (the reference), then with the candidate's and the reference as --before/--before-app.
//
//   node blood/tools/pairing.mjs --server <blood server> [--before <blood server>] [--rust <codenomad-rs>]
//        [--app <blood app>] [--before-app <blood app>] [--rust-app <codenomad-rune>]
//        [--lan <address of this computer>] [--minutes 5] [--edge] [--android] [--safari <ssh host>]
//        [--remote <ssh host> --remote-server <server there> --remote-lan <its address>] [--only a,b] [--ui <public folder>]
//
// Browsers need the web interface: inside the server as shipped, a `public` folder beside it, or --ui.
//
// Parts: pairing, ten, stream, before, changed, sleep, browsers, remote, apps. Everything lives in a throwaway
// folder; no server of the user is read. The network address is a relay of this script (node.exe), which the
// firewall already knows and which can freeze connections as a sleeping computer does.
import { execFile, execFileSync, spawn } from 'node:child_process'
import { createHash, randomBytes } from 'node:crypto'
import fs from 'node:fs'
import https from 'node:https'
import net from 'node:net'
import os from 'node:os'
import path from 'node:path'
import tls from 'node:tls'
import { fileURLToPath } from 'node:url'
import { parseArgs } from 'node:util'

const HERE = path.dirname(fileURLToPath(import.meta.url))
const ALIAS = 'https://codenomad.test' // 127.0.0.1 behind a name: direct pairing refuses loopback itself.
const windows = process.platform === 'win32'
const { values: opt, positionals } = parseArgs({ allowPositionals: true, options: Object.fromEntries(
  ['server', 'before', 'rust', 'app', 'before-app', 'rust-app', 'lan', 'minutes', 'safari', 'remote', 'remote-server', 'remote-lan', 'only', 'ui']
    .map((k) => [k, { type: 'string' }]).concat([['edge', { type: 'boolean' }], ['android', { type: 'boolean' }]])) })
const wanted = (part) => !opt.only || opt.only.split(',').includes(part)
const lan = opt.lan ?? Object.values(os.networkInterfaces()).flat().find((a) => a.family === 'IPv4' && /^(192\.168|10)\./.test(a.address))?.address
const minutes = Number(opt.minutes ?? 5)
const root = fs.mkdtempSync(path.join(fs.existsSync('R:/cn-tmp') ? 'R:/cn-tmp' : os.tmpdir(), 'cn-pairing-'))
const sleep = (ms) => new Promise((done) => setTimeout(done, ms))
const sha = (bytes) => createHash('sha256').update(bytes).digest('hex')
const freePort = (host = '127.0.0.1') => new Promise((done) => { const s = net.createServer().listen(0, host, () => { const { port } = s.address(); s.close(() => done(port)) }) })

let failed = 0
const say = (ok, what, detail = '') => { if (!ok) failed++; console.log(`${ok ? 'ok  ' : 'FAIL'}  ${what}${!ok && detail ? `\n      ${String(detail).slice(0, 600)}` : ''}`); return ok }
const skip = (what, why) => console.log(`skip  ${what}: ${why}`)
async function check(what, run) {
  try { const note = await run(); say(true, note ? `${what} (${note})` : what) }
  catch (e) { say(false, what, e.message || e.code || e.errors?.map((x) => x.message).join('; ') || e.stack) }
}
const must = (ok, why) => { if (!ok) throw new Error(why) }
async function until(what, test, seconds = 60) {
  const end = Date.now() + seconds * 1000
  let last
  while (Date.now() < end) { try { const v = await test(); if (v) return v } catch (e) { last = e } await sleep(250) }
  throw new Error(`no ${what} after ${seconds} s${last ? `: ${last.message}` : ''}`)
}

// ---- The relay: the network between a client and a server of this computer

async function relay(host, target) {
  const port = await freePort(host)
  const r = { port, host, pairs: new Set(), asleep: false, accepted: 0, heard: 0 }
  const listener = net.createServer((near) => {
    r.accepted++
    const far = net.connect(target, '127.0.0.1'), pair = { near, far }
    r.pairs.add(pair)
    const end = () => { near.destroy(); far.destroy(); r.pairs.delete(pair) }
    for (const s of [near, far]) s.on('error', end).on('close', end)
    near.on('data', (b) => far.write(b)); far.on('data', (b) => { r.heard = Date.now(); near.write(b) })
    if (r.asleep) { near.pause(); far.pause() }
  })
  await new Promise((done) => listener.listen(port, host, done))
  /** Nothing passes and nothing closes for `ms`, then the old connections are gone, as after a computer slept. */
  r.sleep = async (ms) => {
    r.asleep = true
    for (const { near, far } of r.pairs) { near.pause(); far.pause() }
    await sleep(ms)
    for (const { near, far } of r.pairs) { near.destroy(); far.destroy() }
    r.asleep = false
  }
  r.close = () => { for (const { near, far } of r.pairs) { near.destroy(); far.destroy() } listener.close() }
  return r
}

// ---- A server, in a throwaway profile

const profile = (dir) => {
  const env = Object.fromEntries(Object.entries(process.env).filter(([k]) => !/^(OPENCODE_|CNRS_|CODENOMAD_|CLI_|XDG_|RUNE_)|(_API_KEY|_TOKEN|_PASSWORD)$/i.test(k)))
  for (const [k, v] of Object.entries({ HOME: 'home', USERPROFILE: 'home', APPDATA: 'home/roaming', LOCALAPPDATA: 'home/local', XDG_CONFIG_HOME: 'home/config', XDG_DATA_HOME: 'home/data', XDG_STATE_HOME: 'home/state', XDG_CACHE_HOME: 'home/cache' })) {
    env[k] = path.join(dir, v); fs.mkdirSync(env[k], { recursive: true })
  }
  return env
}

/** A data folder with the ports and names that stay while its server is replaced. */
async function place(name, address = lan) {
  const dir = path.join(root, name)
  fs.mkdirSync(path.join(dir, 'files'), { recursive: true })
  const p = { dir, http: await freePort(), https: await freePort(), sans: [address].filter(Boolean), server: undefined }
  p.relay = address ? await relay(address, p.https) : undefined
  p.origins = { loopback: ALIAS, ...(p.relay ? { lan: `https://${address}:${p.relay.port}` } : {}) }
  return p
}

async function start(p, exe, sans = p.sans) {
  const child = spawn(exe, ['serve', '--config', path.join(p.dir, 'config.json'), '--workspace-root', path.join(p.dir, 'files'), '--dangerously-skip-auth',
    '--host', '127.0.0.1', '--http', 'true', '--http-port', `${p.http}`, '--https', 'true', '--https-port', `${p.https}`, ...(sans.length ? ['--tlsSANs', sans.join(',')] : []), ...(opt.ui ? ['--ui-dir', path.resolve(opt.ui)] : [])],
  { env: { ...profile(p.dir), CODENOMAD_ALLOWED_ORIGINS: Object.values(p.origins).join(',') }, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] })
  const s = { child, said: '', ended: new Promise((done) => child.once('exit', done)) }
  for (const pipe of [child.stdout, child.stderr]) pipe.on('data', (b) => { s.said = (s.said + b).slice(-6000) })
  p.server = s
  await until(`server (${s.said.slice(-500)})`, async () => { must(child.exitCode === null, `the server ended: ${s.said.slice(-900)}`); return (await local(p, 'GET', '/api/meta')).ok })
  return p
}
async function stop(p) {
  if (!p.server) return
  await local(p, 'POST', '/api/host/shutdown').catch(() => {})
  const timer = setTimeout(() => p.server.child.kill(), 15_000)
  await p.server.ended
  clearTimeout(timer)
  p.server = undefined
}
const local = (p, method, route, body) => fetch(`http://127.0.0.1:${p.http}${route}`, { method, headers: body ? { 'content-type': 'application/json' } : {}, body: body && JSON.stringify(body), signal: AbortSignal.timeout(20_000) })
const devices = async (p) => (await (await local(p, 'GET', '/api/remote-control/devices')).json()).devices

/** Freezes a process without ending it. */
function suspend(pid, on) {
  if (!windows) return process.kill(pid, on ? 'SIGSTOP' : 'SIGCONT')
  execFileSync('pwsh', ['-NoProfile', '-Command', `Add-Type -Name N -Namespace W -MemberDefinition '[DllImport("ntdll.dll")] public static extern int NtSuspendProcess(IntPtr h); [DllImport("ntdll.dll")] public static extern int NtResumeProcess(IntPtr h);'; [W.N]::Nt${on ? 'Suspend' : 'Resume'}Process((Get-Process -Id ${pid}).Handle)`], { windowsHide: true })
}

// ---- A client

/** The certificate shown to a paired application (no ALPN), or to a browser. */
const shown = (host, port, { alpn, ca, name = 'localhost' } = {}) => new Promise((ok, no) => {
  const s = tls.connect({ host, port, servername: net.isIP(name) ? undefined : name, ca, rejectUnauthorized: false, ALPNProtocols: alpn }, () => {
    const cert = s.getPeerCertificate()
    ok({ pin: sha(cert.raw), authorized: s.authorized, why: s.authorizationError, protocol: s.getProtocol() }); s.destroy()
  })
  s.on('error', no); s.setTimeout(15_000, () => s.destroy(new Error('handshake timed out')))
})

/** A pairing link as the server gives it. Behind the relay the server adds no pin: it is added as for a direct address. */
async function link(p, origin) {
  const answer = await local(p, 'POST', '/api/remote-control/pairings', { origin })
  const text = await answer.text()
  must(answer.ok, `no pairing link: ${answer.status} ${text}`)
  const [code, pin] = new URL(JSON.parse(text).url).hash.slice(1).split('&tlsPin=')
  return { origin, code, pin: pin ?? (await shown('127.0.0.1', p.https)).pin }
}

/** A paired application: no ALPN, and only the certificate of its link. `at` is where its origin really is. */
function device({ origin, pin, cookie }, at) {
  const url = new URL(origin)
  const d = { origin, pin, cookie, at: at ?? { host: url.hostname, port: Number(url.port || 443) }, handshakes: 0 }
  d.agent = new https.Agent({ keepAlive: true, maxSockets: 4 })
  d.agent.createConnection = (_, done) => {
    const s = tls.connect({ ...d.at, rejectUnauthorized: false }, () => {
      d.handshakes++
      const seen = sha(s.getPeerCertificate().raw)
      if (seen !== d.pin) { s.destroy(); return done(new Error('pin mismatch')) }
      s.removeListener('error', done)
      done(null, s)
    })
    s.once('error', done)
  }
  d.request = (method, route, body, retry = true) => new Promise((ok, no) => {
    const text = body && JSON.stringify(body)
    const r = https.request({ agent: d.agent, ...d.at, path: route, method, headers: { host: url.host, origin, ...(d.cookie ? { cookie: d.cookie } : {}), ...(text ? { 'content-type': 'application/json', 'content-length': Buffer.byteLength(text) } : {}) } }, (res) => {
      const chunks = []
      res.on('data', (b) => chunks.push(b)); res.on('error', no)
      res.on('end', () => { const text = Buffer.concat(chunks).toString(); let json; try { json = JSON.parse(text) } catch {} ok({ status: res.statusCode, headers: res.headers, text, json }) })
    })
    r.setTimeout(30_000, () => r.destroy(new Error(`${method} ${route} timed out`)))
    r.on('error', (e) => r.reusedSocket && e.code === 'ECONNRESET' && retry ? d.request(method, route, body, false).then(ok, no) : no(e)); r.end(text)
  })
  d.in = async () => (await d.request('GET', '/api/auth/status')).json?.authenticated === true
  /** The event stream, kept alive by answering its pings. */
  d.events = (id) => new Promise((ok, no) => {
    const s = { pings: 0, ended: false, last: Date.now() }
    const r = https.get({ createConnection: d.agent.createConnection, path: `/api/events?clientId=${id}&connectionId=1`, headers: { host: url.host, origin, cookie: d.cookie } }, (res) => {
      s.status = res.statusCode; ok(s)
      res.on('data', (b) => { s.last = Date.now(); if (String(b).includes('codenomad.client.ping')) { s.pings++; d.request('POST', '/api/client-connections/pong', { clientId: id, connectionId: '1' }).catch(() => {}) } })
      res.on('close', () => { s.ended = true }); res.on('error', () => {})
    })
    s.close = () => r.destroy()
    r.on('error', (e) => { s.ended = true; if (!s.status) no(e) })
  })
  d.close = () => d.agent.destroy()
  return d
}

/** Pairs from a link. */
async function pair(of, name, at) {
  const d = device(of, at)
  const answer = await d.request('POST', '/api/remote-control/pair', { code: of.code, deviceName: name })
  must(answer.status === 200, `pairing answered ${answer.status} ${answer.text}`)
  d.cookie = answer.headers['set-cookie']?.[0].split(';')[0]
  must(d.cookie, 'no device cookie')
  d.id = answer.json.device.id
  return d
}
/** Where the alias and the network address lead. */
const where = (p, kind) => kind === 'loopback' ? { host: '127.0.0.1', port: p.https } : { host: p.relay.host, port: p.relay.port }
const paired = async (p, kind, name) => pair(await link(p, p.origins[kind]), name, where(p, kind))
const again = (p, kind, d) => device(d, where(p, kind))

// ---- Both directions over the network, as a large body and many small ones

/** Downloads a file and sends a large setting, many times on kept connections: every record has to arrive whole. */
async function transfer(d, file, want, rounds) {
  let bytes = 0
  for (let i = 0; i < rounds; i++) {
    const got = await d.request('GET', `/api/filesystem/files/content?path=${encodeURIComponent(file)}`)
    must(got.status === 200 && sha(got.json?.contents ?? '') === want, `download ${i}: ${got.status}, ${got.text.length} bytes that differ`)
    const sent = randomBytes(600_000).toString('base64')
    const put = await d.request('PATCH', '/api/storage/config/ui', { pairingProof: sent })
    must(put.status < 300, `upload ${i}: ${put.status} ${put.text.slice(0, 200)}`)
    must((await d.request('GET', '/api/storage/config/ui')).json?.pairingProof === sent, `upload ${i} was not kept whole`)
    bytes += got.text.length + sent.length * 2
  }
  return bytes
}
function bigFile(p) {
  const text = randomBytes(2_400_000).toString('base64')
  fs.writeFileSync(path.join(p.dir, 'files', 'big.txt'), text)
  return { file: 'big.txt', want: sha(text) }
}

// ---- Parts

async function pairing(p) {
  const ca = fs.readFileSync(path.join(p.dir, 'tls', 'ca-cert.pem'))
  for (const [kind, origin] of Object.entries(p.origins)) {
    const at = where(p, kind), name = kind === 'loopback' ? 'localhost' : p.relay.host
    await check(`${kind}: TLS 1.3, and a browser trusts the certificate by the authority`, async () => {
      const seen = await shown(at.host, at.port, { alpn: ['http/1.1'], ca, name })
      must(seen.authorized && seen.protocol === 'TLSv1.3', `${seen.protocol}, ${seen.why}`)
    })
    await check(`${kind}: a device pairs, a stranger and a used code do not`, async () => {
      const l = await link(p, origin), d = await pair(l, 'node', at)
      must(await d.in(), 'the paired device is not admitted')
      const stranger = device({ origin, pin: l.pin }, at)
      must((await stranger.request('GET', '/api/meta')).status === 401, 'a stranger is served')
      must((await stranger.request('POST', '/api/remote-control/pair', { code: l.code })).status === 401, 'the code served twice')
      must((await devices(p)).some((x) => x.id === d.id), 'the server does not list it')
      d.close(); stranger.close()
    })
  }
}

async function ten(p) {
  await check('ten devices at once, then one is revoked', async () => {
    const kind = p.origins.lan ? 'lan' : 'loopback', all = []
    for (let i = 0; i < 10; i++) all.push(await paired(p, kind, `ten ${i}`))
    const { file, want } = bigFile(p)
    const stage = (name) => (e) => { throw new Error(`${name}: ${e.message}`) }
    const streams = await Promise.all(all.map((d, i) => d.events(`ten${i}`))).catch(stage('streams'))
    must(streams.every((s) => s.status === 200), 'a stream was refused')
    // Each device asks in turn: Node opens one connection per request queued behind `createConnection`, and one address
    // (this relay's) has room for 64 anonymous ones.
    await Promise.all(all.map(async (d) => { for (let i = 0; i < 20; i++) must(await d.in(), 'a request was not admitted') })).catch(stage('requests'))
    await Promise.all(all.map((d) => d.request('GET', `/api/filesystem/files/content?path=${file}`).then((r) => must(sha(r.json?.contents ?? '') === want, 'a download differs')))).catch(stage('downloads'))
    await local(p, 'DELETE', `/api/remote-control/devices/${all[0].id}`)
    await until('end of the revoked stream', () => streams[0].ended, 20)
    must(!(await all[0].in()), 'the revoked device is admitted')
    must(streams.slice(1).every((s) => !s.ended) && (await all[9].in()), 'another device was cut')
    for (const s of streams) s.close()
    for (const d of all) { d.close(); await local(p, 'DELETE', `/api/remote-control/devices/${d.id}`) }
  })
}

async function stream(p) {
  await check(`a stream held ${minutes} min while large bodies go both ways`, async () => {
    const d = await paired(p, p.origins.lan ? 'lan' : 'loopback', 'stream')
    const { file, want } = bigFile(p)
    const s = await d.events('long'), until_ = Date.now() + minutes * 60_000
    let bytes = 0
    while (Date.now() < until_) {
      bytes += await transfer(d, file, want, 3)
      must(!s.ended && Date.now() - s.last < 45_000, `the stream ${s.ended ? 'ended' : 'went silent'} after ${s.pings} pings`)
      await sleep(5000)
    }
    must(s.pings >= Math.floor(minutes * 60 / 15) - 2, `only ${s.pings} pings`)
    s.close(); d.close()
    return `${s.pings} pings, ${(bytes / 1e6).toFixed(0)} MB, ${d.handshakes} handshakes`
  })
}

async function before(kind, older, newer) {
  const p = await place(`before-${kind}`)
  try {
    await start(p, older)
    const where_ = p.origins.lan ? 'lan' : 'loopback'
    const old = await paired(p, where_, 'before the switch')
    must(await old.in(), 'the old server does not admit its own device')
    old.close(); await stop(p)
    await check(`${kind}: a device paired with the older server is admitted by the newer, same certificate`, async () => {
      await start(p, newer)
      const d = again(p, where_, old)
      must(await d.in(), 'not admitted')
      d.close(); await stop(p)
    })
    await check(`${kind}: and still by the older one afterwards`, async () => {
      await start(p, older)
      const d = again(p, where_, old)
      must(await d.in(), 'not admitted')
      d.close()
    })
  } finally { await stop(p); p.relay?.close() }
}

async function changed(p, exe) {
  const kind = p.origins.lan ? 'lan' : 'loopback'
  const d = await paired(p, kind, 'changed'), at = where(p, kind)
  const browser = () => shown(at.host, at.port, { alpn: ['http/1.1'] })
  const first = (await browser()).pin
  await check('renewed certificate, same key: the device stays, browsers see the new one', async () => {
    await stop(p); await start(p, exe, [...p.sans, 'renewed.example'])
    const back = again(p, kind, d)
    must(await back.in(), 'not admitted')
    must((await browser()).pin !== first, 'browsers were shown the old certificate')
    back.close()
  })
  await check('new key: the device refuses the server and sends nothing', async () => {
    await stop(p)
    fs.rmSync(path.join(p.dir, 'tls'), { recursive: true })
    await start(p, exe)
    const back = again(p, kind, d)
    await back.in().then(() => { throw new Error('the request went through') }, (e) => must(e.message === 'pin mismatch', e.message))
    back.close()
  })
  d.close()
}

async function sleeping(p) {
  const kind = p.origins.lan ? 'lan' : 'loopback'
  const d = await paired(p, kind, 'sleeper')
  await check('the server is frozen 90 s: the same pairing goes on', async () => {
    const s = await d.events('frozen')
    suspend(p.server.child.pid, true)
    try { await sleep(90_000) } finally { suspend(p.server.child.pid, false) }
    await sleep(20_000)
    const held = s.ended ? 'the server closed the stream' : s.last > Date.now() - 20_000 ? 'the stream went on' : 'the stream is silent'
    must(await d.in(), 'not admitted after the freeze')
    s.close()
    must(held !== 'the stream is silent', held)
    return held
  })
  if (p.relay) await check('the network sleeps 90 s and drops its connections: a new handshake, same pairing', async () => {
    const s = await d.events('sleeper')
    await p.relay.sleep(90_000)
    await until('end of the old stream', () => s.ended, 20)
    const back = again(p, kind, d)
    must(await back.in(), 'not admitted')
    const next = await back.events('sleeper')
    await until('a ping on the new stream', () => next.pings, 30)
    next.close(); back.close()
  })
  d.close()
}

/** ssh's arguments for `host`, or `host=address` when the address of its ssh entry moved, as a Hyper-V guest's does. */
const reach = (dest) => { const [host, address] = dest.split('='); return address ? ['-o', `HostName=${address}`, host] : [host] }

// ---- Browsers

/** The DevTools protocol, over one socket. */
async function devtools(address) {
  const ws = new WebSocket(address), waiting = new Map(), heard = []
  await new Promise((ok, no) => { ws.onopen = ok; ws.onerror = () => no(new Error('no DevTools socket')) })
  let id = 0
  ws.onmessage = (m) => { const v = JSON.parse(m.data); if (!v.id) return heard.push(v); const w = waiting.get(v.id); waiting.delete(v.id); v.error ? w.no(new Error(v.error.message)) : w.ok(v.result) }
  const send = (method, params = {}, sessionId) => new Promise((ok, no) => { waiting.set(++id, { ok, no }); ws.send(JSON.stringify({ id, method, params, sessionId })); setTimeout(() => no(new Error(`${method} timed out`)), 30_000).unref() })
  return { send, heard, close: () => ws.close() }
}

/** Opens a link in a tab and waits until the page has paired and the browser is admitted. */
async function browse(cdp, url) {
  const { targetId } = await cdp.send('Target.createTarget', { url: 'about:blank' })
  const { sessionId } = await cdp.send('Target.attachToTarget', { targetId, flatten: true })
  const on = (method, params) => cdp.send(method, params, sessionId)
  await on('Network.enable')
  // A browser without the authority installed would stop at its warning.
  await on('Security.setIgnoreCertificateErrors', { ignore: true })
  await on('Network.clearBrowserCookies')
  await on('Page.navigate', { url })
  await until('paired page', async () => (await on('Runtime.evaluate', { expression: "fetch('/api/auth/status').then(r => r.json()).then(v => v.authenticated === true)", awaitPromise: true, returnByValue: true })).result.value === true, 60)
  const protocol = cdp.heard.find((e) => e.method === 'Network.responseReceived' && e.sessionId === sessionId && e.params.response.securityDetails)?.params.response.securityDetails.protocol
  must(protocol === 'TLS 1.3', `protocol ${protocol}`)
  await cdp.send('Target.closeTarget', { targetId })
}
const linkUrl = async (p, kind) => { const l = await link(p, p.origins[kind]); return `${l.origin}/remote-pair#${l.code}` }

async function edge(p) {
  const exe = ['C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe', 'C:/Program Files/Google/Chrome/Application/chrome.exe', '/usr/bin/google-chrome', '/usr/bin/chromium'].find((f) => fs.existsSync(f))
  must(exe, 'no Chromium browser')
  const dir = path.join(root, 'edge')
  const child = spawn(exe, ['--headless=new', '--disable-breakpad', '--remote-debugging-port=0', `--user-data-dir=${dir}`, '--no-first-run', `--host-resolver-rules=MAP codenomad.test:443 127.0.0.1:${p.https}`], { windowsHide: true, stdio: 'ignore' })
  let cdp
  try {
    const [port, route] = (await until('DevTools port', () => fs.readFileSync(path.join(dir, 'DevToolsActivePort'), 'utf8'), 30)).split('\n')
    cdp = await devtools(`ws://127.0.0.1:${port}${route}`)
    for (const kind of Object.keys(p.origins)) await check(`desktop browser pairs on ${kind}`, async () => browse(cdp, await linkUrl(p, kind)))
  } finally {
    const gone = new Promise((done) => child.once('exit', done))
    await cdp?.send('Browser.close').catch(() => {})
    cdp?.close()
    await Promise.race([gone, sleep(5000)])
    child.kill()
  }
}

async function android(p) {
  const sdk = process.env.ANDROID_HOME ?? 'C:/Users/Admin/Android/sdk'
  const env = { ...process.env, ANDROID_HOME: sdk, ANDROID_AVD_HOME: process.env.ANDROID_AVD_HOME ?? path.join(sdk, '..', 'avd') }
  const adb = (...a) => execFileSync(path.join(sdk, 'platform-tools', windows ? 'adb.exe' : 'adb'), a, { env, encoding: 'utf8', windowsHide: true }).trim()
  const online = () => /\tdevice$/m.test(adb('devices'))
  let emulator, cdp
  try {
    if (!online()) {
      const name = execFileSync(path.join(sdk, 'emulator', 'emulator'), ['-list-avds'], { env, encoding: 'utf8', windowsHide: true }).trim().split(/\r?\n/)[0]
      emulator = spawn(path.join(sdk, 'emulator', 'emulator'), ['-avd', name, '-no-window', '-no-audio', '-no-snapshot-save'], { env, windowsHide: true, stdio: 'ignore' })
      await until('emulator', () => online() && adb('shell', 'getprop', 'sys.boot_completed') === '1', 300)
    }
    // Skips Chrome's welcome pages on an emulator or a debug device.
    adb('shell', 'echo "_ --disable-fre --no-first-run --no-default-browser-check" > /data/local/tmp/chrome-command-line')
    adb('shell', 'am', 'set-debug-app', '--persistent', 'com.android.chrome')
    adb('shell', 'am', 'force-stop', 'com.android.chrome')
    adb('shell', 'am', 'start', '-a', 'android.intent.action.VIEW', '-d', 'about:blank', 'com.android.chrome')
    const port = adb('forward', 'tcp:0', 'localabstract:chrome_devtools_remote')
    const version = await until('Chrome on the phone', async () => (await fetch(`http://127.0.0.1:${port}/json/version`)).json(), 90)
    cdp = await devtools(version.webSocketDebuggerUrl)
    await check(`Android ${version['Browser']} pairs on the network address`, async () => browse(cdp, await linkUrl(p, 'lan')))
    adb('forward', '--remove', `tcp:${port}`)
  } finally {
    cdp?.close()
    if (emulator) { try { adb('emu', 'kill') } catch {} emulator.kill() }
  }
}

async function safari(p, host) {
  const port = await freePort()
  // `sudo safaridriver --enable` once on the Mac.
  const driver = spawn('ssh', ['-L', `${port}:127.0.0.1:4723`, ...reach(host), 'safaridriver -p 4723'], { windowsHide: true, stdio: ['pipe', 'ignore', 'ignore'] })
  const w = async (method, route, body) => {
    const r = await fetch(`http://127.0.0.1:${port}${route}`, { method, headers: { 'content-type': 'application/json' }, body: body && JSON.stringify(body), signal: AbortSignal.timeout(90_000) })
    const v = (await r.json()).value
    must(r.ok, `safaridriver: ${v?.message}`)
    return v
  }
  let session
  try {
    await until('safaridriver', () => w('GET', '/status'), 30)
    session = (await w('POST', '/session', { capabilities: { alwaysMatch: { browserName: 'safari', acceptInsecureCerts: true } } })).sessionId
    await check('Safari pairs on the network address', async () => {
      await w('POST', `/session/${session}/url`, { url: await linkUrl(p, 'lan') })
      await until('paired page', () => w('POST', `/session/${session}/execute/async`, { script: "const done = arguments[0]; fetch('/api/auth/status').then(r => r.json()).then(v => done(v.authenticated === true), () => done(false))", args: [] }), 60)
    })
  } finally {
    if (session) await w('DELETE', `/session/${session}`).catch(() => {})
    driver.kill()
    execFile('ssh', [...reach(host), 'pkill -f "safaridriver -p 4723"'], { windowsHide: true }, () => {})
  }
}

// ---- Another computer
// `serve` prints a link and holds the server while its input is open; `client` pairs with it. Either runs there over ssh.

async function serveMode(exe, address) {
  const p = await place('remote', null)
  p.sans = [address]
  p.relay = await relay(address, p.https)
  p.origins = { lan: `https://${address}:${p.relay.port}` }
  await start(p, exe)
  const { file, want } = bigFile(p)
  console.log(`LINK ${JSON.stringify({ ...await link(p, p.origins.lan), file, want })}`)
  await new Promise((done) => process.stdin.on('end', done).resume())
  await stop(p); p.relay.close()
}
async function clientMode(of) {
  await check(`${os.hostname()} pairs with a server of another computer, streams and transfers`, async () => {
    const d = await pair(of, `client on ${os.platform()}`)
    must(await d.in(), 'not admitted')
    const s = await d.events('far')
    const bytes = await transfer(d, of.file, of.want, 10)
    await until('a ping', () => s.pings, 30)
    s.close(); d.close()
    return `${(bytes / 1e6).toFixed(0)} MB`
  })
}
async function remote(host) {
  const script = 'cn-pairing.mjs'
  const args = reach(host), name = args.pop()
  execFileSync('scp', ['-q', ...args, fileURLToPath(import.meta.url), `${name}:${script}`], { windowsHide: true })
  const served = (child) => new Promise((ok, no) => {
    let said = ''
    child.stdout.on('data', (b) => { said += b; const m = /^LINK (.*)$/m.exec(said); if (m) ok(m[1]) })
    child.on('exit', (code) => no(new Error(`the server side ended (${code}): ${said.slice(-600)}`)))
  })
  const run = (command, args) => new Promise((done) => execFile(command, args, { windowsHide: true, encoding: 'utf8' }, (e, out, err) => { process.stdout.write(out + err); if (e) failed++; done() }))
  const pack = (text) => Buffer.from(text).toString('base64url')
  // This computer serves, the other is the client.
  let side = spawn(process.execPath, [fileURLToPath(import.meta.url), 'serve', opt.server, opt.lan ?? lan], { windowsHide: true, stdio: ['pipe', 'pipe', 'inherit'] })
  try { await run('ssh', [...reach(host), `node ${script} client ${pack(await served(side))}`]) } finally { side.stdin.end() }
  // The other serves, this computer is the client.
  if (!opt['remote-server']) return skip('server on the other computer', 'no --remote-server')
  side = spawn('ssh', [...reach(host), `node ${script} serve '${opt['remote-server']}' ${opt['remote-lan']}`], { windowsHide: true, stdio: ['pipe', 'pipe', 'inherit'] })
  try { await run(process.execPath, [fileURLToPath(import.meta.url), 'client', pack(await served(side))]) } finally { side.stdin.end() }
}

// ---- The applications, in real windows on a hidden desktop

const desktop = `cn-pairing-${process.pid}`
const ps = (file, ...args) => execFileSync('pwsh', ['-NoProfile', '-File', file, ...args], { windowsHide: true, encoding: 'utf8', timeout: 120_000 })
const drive = (...commands) => ps(path.join(HERE, 'drive.ps1'), desktop, ...commands)
// The sign-in card's title: the connected home screen has a "Server address or link" field too.
const CARD = /Connect to Server|Se connecter .{1,3} un serveur/ // The accent arrives in the console's code page.

/** An application with its own profile, opened on a link or an address. The Rust one takes neither at launch: it is typed. */
async function open(exe, dir, to, typed = false) {
  const env = { ...profile(dir), RUNE_STATE_DIR: path.join(dir, 'state'), RUNE_NO_AUTOLAUNCH: '1', RUNE_LOCALE: 'en' }
  const out = execFileSync('pwsh', ['-NoProfile', '-File', 'D:\\opencode_bundles-work\\hidden-desktop\\launch-hidden.ps1', '-CommandLine', `"${exe}"${typed ? '' : ` "${to}"`}`, '-WorkingDirectory', dir, '-Desktop', desktop], { env, windowsHide: true, encoding: 'utf8' })
  const pid = Number(/\d+/.exec(out.trim().split(/\r?\n/).at(-1))?.[0])
  must(pid, `no process: ${out}`)
  const app = {
    pid,
    close: async () => { try { process.kill(pid) } catch {} await sleep(1000) },
    tree: () => drive('window:CodeNomad', 'tree'),
  }
  if (typed) {
    await until('window', () => app.tree(), 60)
    await sleep(3000)
    // The field comes filled in: #0 is its label.
    if (CARD.test(app.tree())) drive('window:CodeNomad', 'on:Server address or link#1', 'key:65+ctrl', `type:${to}`, 'on:Connect')
  }
  return app
}
/** The window has left its connection card and the server is heard through the relay. */
const connected = (app, p, seconds = 90) => until('connected window', () => p.relay.heard > Date.now() - 20_000 && !CARD.test(app.tree()), seconds)

async function apps(kind, appExe, serverExe, older, typed = false) {
  const p = await place(`app-${kind.replaceAll(/\W+/g, '-')}`)
  const dir = path.join(p.dir, 'client')
  fs.mkdirSync(dir, { recursive: true })
  let app
  const shot = () => { try { drive('window:CodeNomad', `shot:${path.join(root, `${kind.replaceAll(/\W+/g, '-')}.png`)}`) } catch {} }
  const step = (what, run) => check(`${kind}: ${what}`, async () => { try { return await run() } catch (e) { shot(); throw e } })
  try {
    await start(p, older?.server ?? serverExe)
    const l = await link(p, p.origins.lan)
    await step(older ? 'pairs with the older builds' : 'pairs from a link', async () => {
      app = await open(older?.app ?? appExe, dir, `${l.origin}/remote-pair#${l.code}&tlsPin=${l.pin}`, typed)
      await connected(app, p)
      must((await devices(p)).length === 1, 'the server lists no device')
    })
    await app?.close()
    if (older) { await stop(p); await start(p, serverExe) }
    await step(older ? 'the newer builds come back to that pairing' : 'comes back after a restart, without a link', async () => {
      app = await open(appExe, dir, l.origin, typed)
      await connected(app, p)
      must((await devices(p)).length === 1, 'it paired again')
    })
    if (older) return
    await step('reconnects after the network slept 90 s', async () => {
      await p.relay.sleep(90_000)
      const since = Date.now()
      await until('traffic', () => p.relay.heard > since, 90)
      await connected(app, p)
      return `${((Date.now() - since) / 1000).toFixed(0)} s after`
    })
    await step('reconnects after the server was frozen 90 s', async () => {
      suspend(p.server.child.pid, true)
      try { await sleep(90_000) } finally { suspend(p.server.child.pid, false) }
      await connected(app, p)
    })
    await step('stays signed in after a renewed certificate with the same key', async () => {
      await stop(p); await start(p, serverExe, [...p.sans, 'renewed.example'])
      await sleep(5000)
      await connected(app, p)
      must((await devices(p)).length === 1, 'it paired again')
    })
    await step('refuses a server with a new key', async () => {
      await app.close(); await stop(p)
      fs.rmSync(path.join(p.dir, 'tls'), { recursive: true })
      await start(p, serverExe)
      app = await open(appExe, dir, l.origin, typed)
      await until('refusal', () => /certificat du serveur a chang|Server certificate changed/i.test(app.tree()), 90)
      must((await devices(p)).length === 1 && CARD.test(app.tree()), 'it went on')
    })
  } finally { await app?.close(); await stop(p); p.relay?.close() }
}

// ---- The run

if (positionals[0] === 'serve') { await serveMode(positionals[1], positionals[2]); process.exit(0) }
if (positionals[0] === 'client') { await clientMode(JSON.parse(Buffer.from(positionals[1], 'base64url'))); process.exit(failed ? 1 : 0) }

must(opt.server, '--server <blood server> is required')
console.log(`server ${opt.server}\nnetwork ${lan ?? '(none)'}; folder ${root}`)
const main = await place('main')
try {
  await start(main, opt.server)
  if (wanted('pairing')) await pairing(main)
  if (wanted('ten')) await ten(main)
  if (wanted('browsers')) {
    if (opt.edge) await edge(main).catch((e) => say(false, 'desktop browser', e.message))
    else skip('desktop browser', '--edge')
    if (opt.android && main.relay) await android(main).catch((e) => say(false, 'Android Chrome', e.message))
    else skip('Android Chrome', '--android')
    if (opt.safari && main.relay) await safari(main, opt.safari).catch((e) => say(false, 'Safari', e.message))
    else skip('Safari', '--safari <ssh host>')
  }
  if (wanted('stream')) await stream(main)
  if (wanted('sleep')) await sleeping(main)
  if (wanted('changed')) await changed(main, opt.server)
} finally { await stop(main); main.relay?.close() }

if (wanted('before')) {
  if (opt.before) await before('older Blood server to this one', opt.before, opt.server)
  else skip('a pairing made before the switch', '--before <server>')
  if (opt.rust) await before('Rust server to this one', opt.rust, opt.server)
}
if (wanted('remote')) {
  if (opt.remote) await remote(opt.remote).catch((e) => say(false, 'another computer', e.message))
  else skip('computer to computer', '--remote <ssh host>')
}
if (wanted('apps')) {
  if (!opt.app && !opt['rust-app']) skip('applications', '--app, --rust-app')
  if (opt.app) {
    await apps('Blood app and Blood server', opt.app, opt.server)
    if (opt.rust) await apps('Blood app and Rust server', opt.app, opt.rust)
    if (opt.before && opt['before-app']) await apps('Blood app before the switch', opt.app, opt.server, { app: opt['before-app'], server: opt.before })
  }
  if (opt['rust-app']) await apps('Rust app and Blood server', opt['rust-app'], opt.server, undefined, true)
  if (opt['rust-app'] && opt.before) await apps('Rust app before the switch', opt['rust-app'], opt.server, { app: opt['rust-app'], server: opt.before }, true)
}

if (!failed) try { fs.rmSync(root, { recursive: true, force: true, maxRetries: 20, retryDelay: 200 }) } catch { console.log(`still held: ${root}`) }
console.log(failed ? `${failed} FAILED; logs and pictures in ${root}` : 'all passed')
process.exit(failed ? 1 : 0)
