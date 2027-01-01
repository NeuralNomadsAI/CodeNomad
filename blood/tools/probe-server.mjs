// The real server program, seen from outside by Node's own HTTP, TLS and WebSocket code.
// Its profile is a throwaway folder; the Rust server is accepted too. node blood/tools/probe-server.mjs <server> <lan|alias> <seconds a stream is watched>
import { spawn } from 'node:child_process'
import http from 'node:http'; import https from 'node:https'; import tls from 'node:tls'; import net from 'node:net'
import crypto from 'node:crypto'; import fs from 'node:fs'; import os from 'node:os'; import path from 'node:path'
const [, , exe, mode, secs = '150'] = process.argv
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'cn-probe-'))
const env = { ...process.env, HOME: dir, USERPROFILE: dir, APPDATA: path.join(dir, 'roaming'), LOCALAPPDATA: path.join(dir, 'local'), XDG_CONFIG_HOME: path.join(dir, '.config'), XDG_DATA_HOME: path.join(dir, 'data'), XDG_STATE_HOME: path.join(dir, 'state'), XDG_CACHE_HOME: path.join(dir, 'cache'), CODENOMAD_ALLOWED_ORIGINS: mode === 'alias' ? 'https://probe.example' : '' }
const child = spawn(exe, ['--config', path.join(dir, 'config.yaml'), '--workspace-root', dir, '--dangerously-skip-auth', '--http=true', '--http-port', '0', '--https-port', '0',
  ...(mode === 'lan' ? ['--host', '0.0.0.0'] : [])], { env, windowsHide: true, stdio: ['pipe', 'pipe', 'pipe'] })
let said = '', erred = ''; child.stdout.on('data', d => said += d); child.stderr.on('data', d => erred += d)
process.on('exit', () => child.kill()); process.on('uncaughtException', e => { console.log('FAIL', e); process.exit(1) })
const exited = new Promise(r => child.on('exit', code => r({ code, at: Date.now() })))
const sleep = ms => new Promise(r => setTimeout(r, ms))
let bad = 0; const say = (ok, what) => { if (!ok) bad++; console.log(ok ? 'ok  ' : 'FAIL', what) }
for (let i = 0; i < 200 && !/Remote Connection URL : (\S+)/.test(said); i++) await sleep(50)
const http0 = Number(/Local Connection URL : http:\/\/127.0.0.1:(\d+)/.exec(said)?.[1]), far = /Remote Connection URL : (\S+)/.exec(said)?.[1]
console.log('urls', http0, far); if (!far) { console.log(said, erred); process.exit(1) }
const http1 = Number(new URL(far).port)
const ca = fs.readFileSync(path.join(dir, 'tls', 'ca-cert.pem'))
const ask = (secure, p, { method = 'GET', headers = {}, body, agent, origin } = {}) => new Promise((ok, no) => {
  const o = { host: '127.0.0.1', port: secure ? http1 : http0, path: p, method, agent, headers: { ...headers } }
  if (secure) { o.ca = ca; o.servername = 'localhost'; o.headers.host = new URL(origin).host; if (method !== 'GET') o.headers.origin = origin }
  if (body) { o.headers['content-type'] = 'application/json'; o.headers['content-length'] = Buffer.byteLength(body) }
  const r = (secure ? https : http).request(o, res => { let t = ''; res.on('data', d => t += d); res.on('end', () => ok({ status: res.statusCode, headers: res.headers, text: t })); res.on('error', no) })
  r.on('error', no); r.end(body)
})
const meta = JSON.parse((await ask(false, '/api/meta')).text)
console.log('meta', meta.listeningMode, meta.remoteUrl, meta.addresses.length, 'addresses')
const origin = mode === 'alias' ? 'https://probe.example' : far
say((await ask(true, '/api/meta', { origin })).status === 401, 'HTTPS refuses a stranger')
const cert = await new Promise(r => { const s = tls.connect({ port: http1, host: '127.0.0.1', ca, servername: 'localhost', ALPNProtocols: ['http/1.1'] }, () => { r({ sha: crypto.createHash('sha256').update(s.getPeerCertificate().raw).digest('hex'), ok: s.authorized, v: s.getProtocol() }); s.destroy() }) })
say(cert.ok && cert.sha === meta.tlsFingerprint, `certificate trusted by its CA and as /api/meta says, ${cert.v}`)
const link = await ask(false, '/api/remote-control/pairings', { method: 'POST', body: JSON.stringify({ origin }) })
const code = JSON.parse(link.text).url?.split('#')[1].split('&')[0]
const paired = await ask(true, '/api/remote-control/pair', { method: 'POST', origin, body: JSON.stringify({ code, deviceName: 'probe' }) })
say(paired.status === 200, `a device pairs (${paired.status} ${paired.status === 200 ? '' : paired.text})`)
const cookie = (paired.headers['set-cookie']?.[0] ?? '').split(';')[0], device = JSON.parse(paired.text).device?.id
// Streams, open from here to the end.
const stream = secure => new Promise((ok, no) => {
  const id = secure ? 'far' : 'near', s = { events: 0, pings: 0, end: null, aborted: false, at: 0 }
  const o = { host: '127.0.0.1', port: secure ? http1 : http0, path: `/api/events?clientId=${id}&connectionId=1`, agent: false, headers: {} }
  if (secure) Object.assign(o, { ca, servername: 'localhost', headers: { host: new URL(origin).host, cookie } })
  const r = (secure ? https : http).get(o, res => {
    s.status = res.statusCode; ok(s)
    res.on('data', d => { const t = String(d); s.events++; if (t.includes('codenomad.client.ping')) { s.pings++; ask(secure, '/api/client-connections/pong', { method: 'POST', origin, headers: secure ? { cookie } : {}, body: JSON.stringify({ clientId: id, connectionId: '1' }) }).then(a => { if (a.status !== 204) console.log('pong', a.status, a.text) }) } })
    res.on('end', () => { s.end = Date.now() }); res.on('aborted', () => { s.aborted = true; s.at = Date.now() }); res.on('error', () => {})
  }); r.on('error', e => { if (!s.status) no(e) })
})
const near = await stream(false), away = await stream(true), from = Date.now()
say(near.status === 200 && away.status === 200, 'event streams open on both')
// Silent connections, then many at once.
const mute = []; for (let i = 0; i < 300; i++) { const s = net.connect(http0, '127.0.0.1'); s.on('error', () => {}); mute.push(s) }
for (const secure of [false, true]) {
  const agent = new (secure ? https : http).Agent({ keepAlive: true, maxSockets: 200 }), t = Date.now()
  // Newcomers past 64 from one address cut the oldest: as in Rust, a burst over HTTPS only adds 64. Known devices are all served.
  const sizes = secure ? [200, 50, 100, 150, 200, 200, 200] : [200, 200, 200]
  for (let round = 0; round < sizes.length; round++) {
    const all = await Promise.allSettled(Array.from({ length: sizes[round] }, () => ask(secure, '/api/meta', { origin, agent, headers: secure ? { cookie } : {} })))
    const good = all.filter(x => x.status === 'fulfilled' && x.value.status === 200).length
    if (secure && round < 1) { say(good >= 64, 'HTTPS burst ' + (round + 1) + ': ' + good + ' answered'); continue }
    const due = secure && mode === 'alias' ? Math.min(sizes[round], 128) : sizes[round] // Behind a proxy, a connection is anonymous again after each answer, as in Rust.
    say(good === due, `${secure ? 'HTTPS' : 'HTTP'} ${sizes[round]} clients at once, round ${round + 1}: ${good} answered${good < due ? ' ' + JSON.stringify(all.filter(x => x.status === 'rejected').slice(0, 2).map(x => String(x.reason))) : ''}`)
  }
  console.log('     took', Date.now() - t, 'ms'); agent.destroy()
}
for (const s of mute) s.destroy()
// The live voice WebSocket, whose provider is not configured: upgraded, asked, and told why it ends.
const voice = secure => new Promise(ok => {
  const o = { host: '127.0.0.1', port: secure ? http1 : http0, path: '/api/speech/conversation/live?engine=dictation', agent: false, headers: { connection: 'Upgrade', upgrade: 'websocket', 'sec-websocket-version': '13', 'sec-websocket-key': 'dGhlIHNhbXBsZSBub25jZQ==', origin: secure ? origin : `http://127.0.0.1:${http0}` } }
  if (secure) { Object.assign(o, { ca, servername: 'localhost' }); o.headers.host = new URL(origin).host; o.headers.cookie = cookie }
  const r = (secure ? https : http).request(o, res => ok(`answered ${res.statusCode}`)); r.on('error', e => ok(String(e)))
  r.on('upgrade', (res, s, head) => { let b = head; const done = () => ok(`${res.headers['sec-websocket-accept']} ${b[0]?.toString(16)} ${b.length > 3 ? b.readUInt16BE(2) + ' ' + b.subarray(4, 2 + b[1]) : ''}`); s.on('data', d => { b = Buffer.concat([b, d]); if (b.length > 3) { done(); s.destroy() } }); s.on('error', () => {}); setTimeout(done, 5000) }); r.end()
})
for (const secure of [false, true]) { const v = await voice(secure); say(v.startsWith('s3pPLMBiTxaQ9kYGzzhZRbK+xOo= 88 '), `${secure ? 'wss' : 'ws'}: ${v}`) }
// A head that stops midway is given up after 60 and 10 seconds.
const stuck = (secure, t = Date.now()) => new Promise(r => { const s = secure ? tls.connect({ port: http1, host: '127.0.0.1', ca, servername: 'localhost' }, () => s.write('GET / HT')) : net.connect(http0, '127.0.0.1', () => s.write('GET / HT')); s.on('error', () => {}); s.on('close', () => r(Math.round((Date.now() - t) / 1000))); s.resume() })
const [slow, slower] = await Promise.all([stuck(true), Number(secs) >= 65 ? stuck(false) : 60])
say(slow === 10 && slower === 60, `half a head: HTTPS closed after ${slow} s, HTTP after ${slower} s`)
while (Date.now() - from < Number(secs) * 1000) await sleep(200)
say(!near.end && !near.aborted && !away.end && !away.aborted && near.pings >= Math.floor(secs / 15) - 1 && away.pings >= Math.floor(secs / 15) - 1, `streams open after ${secs} s, ${near.pings} and ${away.pings} pings`)
const cut = Date.now(); const gone = await ask(false, `/api/remote-control/devices/${device}`, { method: 'DELETE' })
for (let i = 0; i < 100 && !away.end && !away.aborted; i++) await sleep(20)
say(gone.status === 204 && (away.end || away.aborted) && !near.end, `a revoked device's stream ends in ${(away.end || away.at) - cut} ms, the other stays`)
const stop = Date.now(); child.stdin.write('codenomad:shutdown\n')
const over = await Promise.race([exited, sleep(15000).then(() => null)])
say(over?.code === 0 && near.end && !near.aborted, `stopped in ${over ? over.at - stop : '>15000'} ms, code ${over?.code}, stream ended whole: ${!!near.end && !near.aborted}`)
if (!over) child.kill()
console.log(said.trim().split('\n').pop()); if (erred.trim()) console.log('stderr:', erred.trim().slice(0, 800))
try { fs.rmSync(dir, { recursive: true, force: true }) } catch {}
console.log(bad ? `${bad} FAILED` : 'ALL OK'); process.exit(bad ? 1 : 0)