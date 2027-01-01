// End-to-end iOS Simulator verification for CodeNomad Rune:
//   1. Unpaired launcher (light & dark screenshots).
//   2. Real HTTPS + TLS-pin auto-reconnect against an owned `codenomad-rs` server, verifying
//      iOS credential migration (`paired-device.json` -> `pairing/paired-device.json`),
//      `NSURLIsExcludedFromBackupKey`, server-side device `lastSeenAt` advancement, and native
//      state storage (`state/state.lock`), plus connected launcher screenshots.
//   3. Restored workspace tab & `ses_short` transcript over TLS-pinned HTTPS, verified against
//      synthetic OpenCode request logs plus connected chat screenshots (light & dark).
//   4. Agent editing and capturing the preview behind another tab.
//   5. Restored HTML reader, source and rendered document.
import assert from 'node:assert/strict'
import {execFileSync, spawn} from 'node:child_process'
import {createHash, randomUUID} from 'node:crypto'
import {realpathSync} from 'node:fs'
import {access, copyFile, mkdir, readFile, rm, stat, writeFile} from 'node:fs/promises'
import {request as httpRequest} from 'node:http'
import {request as httpsRequest} from 'node:https'
import os from 'node:os'
import path from 'node:path'
import tls from 'node:tls'
import {setTimeout as delay} from 'node:timers/promises'
import {authorizeFixtureEndpoint} from '../native-fixture-proof.mjs'
import {createFixtureRoot} from '../native-fixture-root.mjs'
import {privateEnvironment} from '../../packages/rune-app/fixtures/private-profile.mjs'
import {syntheticOpenCode} from '../../packages/rune-app/fixtures/synthetic-opencode.mjs'
import {accessibility, exerciseHtmlReader, request as inspect} from './mobile-html.mjs'
import {exerciseHiddenPreview} from './mobile-preview.mjs'
import {exercisePopup} from './mobile-popup.mjs'

const UDID = process.env.UDID
const BUNDLE_ID = process.env.BUNDLE_ID || 'ai.neuralnomads.codenomad'
const APP_PATH = path.resolve(process.env.APP_PATH || 'sim/CodeNomad.app')
const IOS_FRAME_BIN = path.resolve(process.env.IOS_FRAME_BIN || '')
const SHOTS_DIR = path.resolve(process.env.SHOTS_DIR || 'shots')
const SERVER_BIN = path.resolve(process.env.RUNE_SERVER_EXE || '')

assert(UDID, 'Set UDID to a booted iOS Simulator UDID')
assert(IOS_FRAME_BIN && (await stat(IOS_FRAME_BIN)).isFile(), 'Set IOS_FRAME_BIN to the compiled ios-frame binary')
assert(SERVER_BIN && (await stat(SERVER_BIN)).isFile(), 'Set RUNE_SERVER_EXE to the built codenomad-rs binary')

await mkdir(SHOTS_DIR, {recursive: true})

function run(cmd, args, opts = {}) {
  return execFileSync(cmd, args, {encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], ...opts})
}

function simctl(args, opts = {}) {
  return run('xcrun', ['simctl', ...args], opts)
}

async function terminateApp(pid) {
  try {
    simctl(['terminate', UDID, BUNDLE_ID])
  } catch {}
  if (!pid) return
  const deadline = Date.now() + 5000
  while (Date.now() < deadline && isAlive(pid)) {
    await delay(100)
  }
  if (isAlive(pid)) {
    try {
      process.kill(pid, 'SIGKILL')
    } catch {}
    const killDeadline = Date.now() + 2000
    while (Date.now() < killDeadline && isAlive(pid)) {
      await delay(100)
    }
    assert(!isAlive(pid), `iOS simulator app (pid ${pid}) did not exit after SIGKILL`)
  }
}

function isAlive(pid) {
  try {
    process.kill(pid, 0)
    return true
  } catch {
    return false
  }
}

function launchApp(tag, env = {}) {
  const stdoutPath = path.join(SHOTS_DIR, `${tag}-stdout.txt`)
  const stderrPath = path.join(SHOTS_DIR, `${tag}-stderr.txt`)
  const out = simctl(
    ['launch', `--stdout=${stdoutPath}`, `--stderr=${stderrPath}`, UDID, BUNDLE_ID],
    {env: {...process.env, SIMCTL_CHILD_RUST_BACKTRACE: '1', ...env}},
  ).trim()
  const match = out.match(/:\s*(\d+)\s*$/)
  assert(match, `Unexpected simctl launch output: ${out}`)
  const pid = Number(match[1])
  console.log(`[ios-e2e] launched ${tag} (pid ${pid})`)
  return {pid, stdoutPath, stderrPath}
}

// A persistent release notice covers native views until the user closes it.
async function dismissUpdate(port) {
  const nodes = await accessibility(port)
  const notice = nodes.find(node => /^notification-\d+$/.test(node.key)
    && node.description?.startsWith('A newer release is available:'))
  if (!notice) return
  const key = notice.key.replace('notification-', 'notification-dismiss-')
  await inspect(port, 'input', {type: 'tap', key, awaitFrame: true})
  console.log('[ios-e2e] dismissed update notice above the native view')
}

async function capture(pid, outPath, diffAgainst = [], port) {
  const baselines = Array.isArray(diffAgainst) ? diffAgainst : [diffAgainst]
  for (const seconds of [2, 4, 8, 12, 16]) {
    await delay(seconds * 1000)
    assert(isAlive(pid), `iOS app exited (pid ${pid}) before capturing ${path.basename(outPath)}`)
    if (port) await dismissUpdate(port)
    simctl(['io', UDID, 'screenshot', outPath])
    try {
      if (baselines.length === 0) {
        execFileSync(IOS_FRAME_BIN, [outPath], {stdio: 'ignore'})
      } else {
        for (const base of baselines) {
          execFileSync(IOS_FRAME_BIN, [outPath, base], {stdio: 'ignore'})
        }
      }
      return
    } catch {}
  }
  throw new Error(
    baselines.length > 0
      ? `Screenshot ${path.basename(outPath)} remained blank or unchanged vs ${baselines.map(b => path.basename(b)).join(', ')}`
      : `Screenshot ${path.basename(outPath)} remained blank`,
  )
}

async function exists(target) {
  return access(target).then(() => true, () => false)
}

function isExcludedFromBackup(targetPath) {
  const out = execFileSync(
    'swift',
    [
      '-e',
      `import Foundation
let url = URL(fileURLWithPath: CommandLine.arguments[1])
let v = try url.resourceValues(forKeys: [.isExcludedFromBackupKey])
print(v.isExcludedFromBackup == true ? "true" : "false")`,
      targetPath,
    ],
    {encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe']},
  ).trim()
  return out === 'true'
}

function connectPinnedTls(hostname, port, tlsPin, callback) {
  let settled = false
  const socket = tls.connect({host: hostname, port, rejectUnauthorized: false})
  const onError = err => finish(err)
  const onClose = () => finish(new Error(`TLS socket closed before handshake for ${hostname}:${port}`))
  const onTimeout = () => {
    const err = new Error(`TLS handshake timed out for ${hostname}:${port}`)
    socket.destroy()
    finish(err)
  }
  const finish = (err, sock) => {
    if (settled) return
    settled = true
    if (err) socket.on('error', () => {})
    socket.off('error', onError)
    socket.off('close', onClose)
    socket.off('timeout', onTimeout)
    socket.setTimeout(0)
    callback(err, sock)
  }
  socket.once('secureConnect', () => {
    try {
      const cert = socket.getPeerCertificate(false)
      assert(cert?.raw, 'Missing peer TLS certificate')
      const digest = createHash('sha256').update(cert.raw).digest('hex')
      if (digest !== tlsPin) {
        const err = new Error(`TLS pin mismatch: got ${digest}, expected ${tlsPin}`)
        socket.destroy()
        finish(err)
        return
      }
      finish(null, socket)
    } catch (err) {
      socket.destroy()
      finish(err)
    }
  })
  socket.setTimeout(15000)
  socket.once('timeout', onTimeout)
  socket.once('error', onError)
  socket.once('close', onClose)
  return undefined
}

function httpJson(urlStr, {method = 'GET', headers = {}, body, tlsPin} = {}) {
  const url = new URL(urlStr)
  const payload = body === undefined ? undefined : JSON.stringify(body)
  const isHttps = url.protocol === 'https:'
  const port = Number(url.port) || (isHttps ? 443 : 80)
  return new Promise((resolve, reject) => {
    const req = (isHttps ? httpsRequest : httpRequest)(
      {
        hostname: url.hostname,
        port,
        path: `${url.pathname}${url.search}`,
        method,
        headers: {
          ...(payload === undefined
            ? {}
            : {'content-type': 'application/json', 'content-length': Buffer.byteLength(payload)}),
          connection: 'close',
          ...headers,
        },
        ...(isHttps && tlsPin
          ? {
              createConnection: (_opts, cb) => connectPinnedTls(url.hostname, port, tlsPin, cb),
            }
          : isHttps
            ? {rejectUnauthorized: true}
            : {}),
      },
      res => {
        const chunks = []
        res.on('data', chunk => chunks.push(chunk))
        res.once('error', reject)
        res.once('end', () => {
          const text = Buffer.concat(chunks).toString('utf8')
          let json = null
          try {
            json = text ? JSON.parse(text) : null
          } catch {}
          resolve({status: res.statusCode ?? 0, headers: res.headers, text, json})
        })
      },
    )
    req.once('error', reject)
    req.setTimeout(15000, () => req.destroy(new Error(`HTTP timeout for ${method} ${urlStr}`)))
    if (payload !== undefined) req.end(payload)
    else req.end()
  })
}

function readLeafTlsPin(port) {
  return new Promise((resolve, reject) => {
    let settled = false
    const done = (err, pin) => {
      if (settled) return
      settled = true
      if (err) reject(err)
      else resolve(pin)
    }
    const socket = tls.connect({host: '127.0.0.1', port, rejectUnauthorized: false}, () => {
      try {
        socket.setTimeout(0)
        const cert = socket.getPeerCertificate(false)
        assert(cert?.raw, 'Missing peer TLS certificate')
        const pin = createHash('sha256').update(cert.raw).digest('hex')
        socket.end()
        done(null, pin)
      } catch (err) {
        socket.destroy()
        done(err)
      }
    })
    socket.once('error', err => done(err))
    socket.once('close', () => done(new Error('TLS socket closed before reading leaf certificate')))
    socket.setTimeout(10000, () => {
      const err = new Error('TLS pin probe timed out')
      socket.destroy()
      done(err)
    })
  })
}

async function pollUntil(label, timeoutMs, fn) {
  const deadline = Date.now() + timeoutMs
  let lastError
  while (Date.now() < deadline) {
    try {
      const value = await fn()
      if (value) return value
    } catch (err) {
      if (err instanceof assert.AssertionError) throw err
      lastError = err
    }
    await delay(400)
  }
  throw new Error(`Timed out waiting for ${label}${lastError ? `: ${lastError.message}` : ''}`)
}

function inspector(app) {
  return pollUntil('iOS inspector', 35000, async () => {
    assert(isAlive(app.pid), 'App exited before starting inspection')
    const log = await readFile(app.stderrPath, 'utf8')
    return Number(log.match(/iOS inspect socket listening on tcp:\/\/127\.0\.0\.1:(\d+)/)?.[1])
  })
}

async function startFixtureServer(profileRoot) {
  const project = path.join(profileRoot, 'projects', 'synthetic')
  await mkdir(project, {recursive: true})
  const password = randomUUID()
  const nativePassword = randomUUID()
  const requestsLog = path.join(profileRoot, 'native-requests.log')
  const serverLog = path.join(profileRoot, 'server.log')
  const upstream = await syntheticOpenCode({project, password: nativePassword, requests: requestsLog, root: profileRoot, preview: true})
  let server
  let closed = Promise.resolve()
  const stop = async () => {
    if (server) {
      try {
        server.stdin.end('shutdown\n')
      } catch {}
      const exited = await Promise.race([closed.then(() => true), delay(4000, false, {ref: false})])
      if (!exited && server.exitCode === null) {
        try {
          server.kill('SIGKILL')
        } catch {}
      }
    }
    await copyFile(serverLog, path.join(SHOTS_DIR, 'server.log')).catch(() => {})
    await upstream.close()
  }

  let stdout = ''
  let stderr = ''
  try {
    const baseEnv = await privateEnvironment(profileRoot)
    const programData = path.join(profileRoot, 'ProgramData')
    const xdgRuntime = path.join(profileRoot, 'xdg', 'runtime')
    await mkdir(programData, {recursive: true})
    await mkdir(xdgRuntime, {recursive: true})
    const stubBin = path.join(profileRoot, 'tmp', 'fixture-forge')
    await mkdir(stubBin, {recursive: true})
    const stubScript = "#!/bin/sh\nprintf '%s\\n' 'Forge CLI access is unavailable in private fixtures' >&2\nexit 1\n"
    for (const name of ['gh', 'glab', 'tea']) {
      await writeFile(path.join(stubBin, name), stubScript, {mode: 0o700})
    }
    const toolDirs = [...new Set([stubBin, '/usr/bin', path.dirname(process.execPath)].map(d => realpathSync.native(d)))]
    const searchDirs = [...new Set([stubBin, '/usr/bin', '/bin', '/usr/sbin', '/sbin', ...toolDirs].map(d => realpathSync.native(d)))]
    const env = {
      ...baseEnv,
      ProgramData: programData,
      XDG_RUNTIME_DIR: xdgRuntime,
      PATH: searchDirs.join(path.delimiter),
      CNRS_FIXTURE_TOOL_DIRS: toolDirs.join(path.delimiter),
      CODENOMAD_REMOTE_CONTROL: '',
      CNRS_HTTPS_BIND: '127.0.0.1:0',
      CNRS_HTTPS_NAME: '127.0.0.1',
      CNRS_FIXTURE_INGRESS: '1',
      CNRS_SERVER_PASSWORD: password,
      CNRS_FIXTURE_URL: upstream.origin,
      OPENCODE_DB: upstream.database,
      CNRS_FIXTURE_PASSWORD: nativePassword,
      CNRS_FIXTURE_STDIN_STOP: '1',
      CLI_LOG_DESTINATION: serverLog,
    }
    authorizeFixtureEndpoint(env, profileRoot)
    const args = [path.dirname(project), path.join(profileRoot, 'identity.json'), '0', 'synthetic-only', profileRoot]
    server = spawn(SERVER_BIN, args, {
      cwd: profileRoot,
      env,
      stdio: ['pipe', 'pipe', 'pipe'],
    })
    server.stdout.on('data', d => {
      stdout = (stdout + String(d)).slice(-65536)
    })
    server.stderr.on('data', d => {
      stderr = (stderr + String(d)).slice(-65536)
    })
    closed = new Promise(resolve => server.once('close', resolve))
    let httpOrigin
    let httpsOrigin
    await pollUntil('codenomad-rs HTTP+HTTPS startup', 25000, () => {
      assert(server.exitCode === null, `codenomad-rs exited (${server.exitCode}):\n${stdout}\n${stderr}`)
      httpOrigin = stdout.match(/^http:\/\/127\.0\.0\.1:\d+$/m)?.[0]
      httpsOrigin = stdout.match(/^HTTPS (https:\/\/127\.0\.0\.1:\d+)$/m)?.[1]
      return Boolean(httpOrigin && httpsOrigin)
    })
    console.log(`[ios-e2e] server ready: ${httpOrigin} / ${httpsOrigin}`)

    const login = await httpJson(`${httpOrigin}/api/auth/login`, {
      method: 'POST',
      body: {username: 'codenomad', password},
    })
    assert.equal(login.status, 200, `Login failed: ${login.status} ${login.text}`)
    const setCookie = Array.isArray(login.headers['set-cookie'])
      ? login.headers['set-cookie'][0]
      : login.headers['set-cookie']
    assert(setCookie?.includes('='), 'Missing login session cookie')
    const cookie = setCookie.split(';')[0]

    const meta = await httpJson(`${httpOrigin}/api/meta`, {headers: {cookie}})
    assert.equal(meta.status, 200, `Meta failed: ${meta.status}`)
    const serverId = meta.json?.serverId
    assert(typeof serverId === 'string' && serverId.length > 0, 'Missing serverId in /api/meta')

    const opened = await httpJson(`${httpOrigin}/api/workspaces`, {
      method: 'POST',
      headers: {cookie},
      body: {path: project},
    })
    assert.equal(opened.status, 201, `Workspace open failed: ${opened.status} ${opened.text}`)
    const workspaceId = opened.json?.id
    assert(typeof workspaceId === 'string' && workspaceId.length > 0, 'Missing workspace id')

    const httpsPort = Number(new URL(httpsOrigin).port)
    const tlsPin = await readLeafTlsPin(httpsPort)
    const issued = await httpJson(`${httpOrigin}/api/remote-control/pairings`, {
      method: 'POST',
      headers: {cookie},
    })
    assert.equal(issued.status, 200, `Pairing link failed: ${issued.status} ${issued.text}`)
    const pairUrl = issued.json?.url
    assert(typeof pairUrl === 'string' && pairUrl.startsWith(`${httpsOrigin}/remote-pair#`), `Bad pair URL: ${pairUrl}`)
    const code = pairUrl.slice(`${httpsOrigin}/remote-pair#`.length)

    const exchanged = await httpJson(`${httpsOrigin}/api/remote-control/pair`, {
      method: 'POST',
      headers: {origin: httpsOrigin, 'user-agent': 'CodeNomad (iPhone)'},
      body: {code},
      tlsPin,
    })
    assert.equal(exchanged.status, 200, `Pair exchange failed: ${exchanged.status} ${exchanged.text}`)
    const pairCookies = [].concat(exchanged.headers['set-cookie'] || [])
    const deviceCookie = pairCookies.find(c => c.startsWith('__Host-codenomad_device='))
    assert(deviceCookie, 'Missing __Host-codenomad_device cookie')
    const credential = deviceCookie.split(';')[0].slice('__Host-codenomad_device='.length)
    const deviceId = exchanged.json?.device?.id
    const initialLastSeen = exchanged.json?.device?.lastSeenAt
    assert(deviceId && initialLastSeen, 'Missing paired device metadata')

    return {
      httpOrigin,
      httpsOrigin,
      cookie,
      serverId,
      workspaceId,
      project,
      browser: upstream.browser,
      requestsLog,
      tlsPin,
      credential,
      deviceId,
      initialLastSeen,
      stop,
      logs: () => ({stdout, stderr}),
    }
  } catch (err) {
    await stop()
    throw err
  }
}

const workRoot = createFixtureRoot(path.join(os.tmpdir(), `cn-ios-e2e-${randomUUID()}`))
let fixture
let activePid = null
try {
  simctl(['install', UDID, APP_PATH])
  const container = simctl(['get_app_container', UDID, BUNDLE_ID, 'data']).trim()
  const appDataDir = path.join(container, 'Library', 'Application Support', 'codenomad-rune')
  const pairingDir = path.join(appDataDir, 'pairing')
  const stateDir = path.join(appDataDir, 'state')

  // Stage 1: Unpaired launcher (light + dark).
  await terminateApp()
  await rm(appDataDir, {recursive: true, force: true})
  simctl(['ui', UDID, 'appearance', 'light'])
  const unpaired = launchApp('unpaired')
  activePid = unpaired.pid
  const lightPath = path.join(SHOTS_DIR, 'light.png')
  const darkPath = path.join(SHOTS_DIR, 'dark.png')
  await capture(unpaired.pid, lightPath)
  simctl(['ui', UDID, 'appearance', 'dark'])
  await capture(unpaired.pid, darkPath, lightPath)
  assert(isAlive(unpaired.pid), 'Unpaired app exited unexpectedly')
  await terminateApp(unpaired.pid)
  activePid = null

  // Stage 2: Seed legacy credential -> verify iOS migration, backup exclusion, TLS-pinned HTTPS
  // auto-reconnect, native state store creation, and connected launcher rendering.
  fixture = await startFixtureServer(workRoot)
  await mkdir(appDataDir, {recursive: true})
  const legacyFile = path.join(appDataDir, 'paired-device.json')
  const migratedFile = path.join(pairingDir, 'paired-device.json')
  await writeFile(
    legacyFile,
    JSON.stringify({
      version: 1,
      origin: fixture.httpsOrigin,
      credential: fixture.credential,
      tlsPin: fixture.tlsPin,
    }),
    {mode: 0o600},
  )
  // Wait >1s so RFC3339 lastSeenAt advances strictly when the iOS app authenticates.
  await delay(1200)
  simctl(['ui', UDID, 'appearance', 'light'])
  const connected = launchApp('connected-launcher')
  activePid = connected.pid

  await pollUntil('iOS credential migration + TLS-pinned HTTPS reconnect + state store', 35000, async () => {
    assert(isAlive(connected.pid), 'Connected launcher app exited unexpectedly')
    if (await exists(legacyFile)) return false
    if (!(await exists(migratedFile))) return false
    if (!(await exists(path.join(stateDir, 'state.lock')))) return false
    const devices = await httpJson(`${fixture.httpOrigin}/api/remote-control/devices`, {
      headers: {cookie: fixture.cookie},
    })
    const found = devices.json?.devices?.find(d => d.id === fixture.deviceId)
    return Boolean(found && found.lastSeenAt > fixture.initialLastSeen)
  })
  assert.equal(
    isExcludedFromBackup(pairingDir),
    true,
    'iOS pairing directory must have NSURLIsExcludedFromBackupKey = true',
  )
  console.log('[ios-e2e] verified: legacy migration, backup exclusion, TLS-pinned HTTPS reconnect, state.lock')

  const connLightPath = path.join(SHOTS_DIR, 'connected-launcher-light.png')
  const connDarkPath = path.join(SHOTS_DIR, 'connected-launcher-dark.png')
  await capture(connected.pid, connLightPath, lightPath)
  simctl(['ui', UDID, 'appearance', 'dark'])
  await capture(connected.pid, connDarkPath, [connLightPath, darkPath])
  assert(isAlive(connected.pid), 'Connected launcher app exited after dark capture')
  await terminateApp(connected.pid)
  activePid = null

  // Stage 3: Restore saved workspace tab + `ses_short` transcript over TLS-pinned HTTPS.
  await mkdir(stateDir, {recursive: true})
  const beforeRequests = (await readFile(fixture.requestsLog, 'utf8').catch(() => '')).length
  const saveWorkspace = viewState => writeFile(
    path.join(stateDir, 'state.json'),
    JSON.stringify({
      version: 1,
      revision: 1,
      savedAt: Date.now(),
      layout: {},
      session: {
        tabs: [
          {
            kind: 'workspace',
            backendId: 'external',
            serverId: fixture.serverId,
            folder: fixture.project,
            workspaceId: fixture.workspaceId,
            activeSessionId: 'ses_short',
            drafts: {},
            viewState,
          },
        ],
        activeTabIndex: 0,
      },
    }),
    {mode: 0o600},
  )
  await saveWorkspace()
  simctl(['ui', UDID, 'appearance', 'light'])
  const chat = launchApp('connected-chat', {SIMCTL_CHILD_RUNE_INSPECT_SOCKET: '127.0.0.1:0'})
  activePid = chat.pid
  await pollUntil('iOS restored workspace + ses_short transcript fetch', 35000, async () => {
    assert(isAlive(chat.pid), 'Connected chat app exited unexpectedly')
    const fresh = (await readFile(fixture.requestsLog, 'utf8').catch(() => '')).slice(beforeRequests)
    return /200 GET \/api\/session\/ses_short(?:\/message)?$/m.test(fresh)
  })
  console.log('[ios-e2e] verified: restored workspace tab & ses_short transcript over TLS-pinned HTTPS')

  const chatLightPath = path.join(SHOTS_DIR, 'connected-chat-light.png')
  const chatDarkPath = path.join(SHOTS_DIR, 'connected-chat-dark.png')
  await capture(chat.pid, chatLightPath, connLightPath)
  simctl(['ui', UDID, 'appearance', 'dark'])
  await capture(chat.pid, chatDarkPath, [chatLightPath, connDarkPath])
  assert(isAlive(chat.pid), 'Connected chat app exited after dark capture')
  await pollUntil('browser attached to ses_short', 35000, () => {
    assert(isAlive(chat.pid), 'App exited before attaching the preview')
    return fixture.browser.ready()
  })
  const chatPort = await inspector(chat)
  await dismissUpdate(chatPort)
  const hidden = path.join(SHOTS_DIR, 'preview-hidden.png')
  const stages = [hidden]
  const returned = path.join(SHOTS_DIR, 'preview-returned.png')
  // Measure only this app process. WebKit's content and GPU processes are separate.
  const sample = stage => console.log(`[ios-e2e] app ${stage} ${Date.now()} CPU time / RSS KiB: ` +
    run('ps', ['-p', String(chat.pid), '-o', 'time=,rss=']).trim())
  // Keep only roles and counters for the test client and WebKit services in this simulator.
  const processes = stage => {
    const rows = run('ps', ['-axww', '-o', 'pid=,ppid=,time=,rss=,comm=']).split('\n')
      .map(line => line.match(/^\s*(\d+)\s+(\d+)\s+([\d:.]+)\s+(\d+)\s+(.+)$/)).filter(Boolean)
    const parent = rows.find(row => Number(row[1]) === chat.pid)?.[2]
    for (const [, pid, ppid, time, rss, path] of rows) {
      const role = Number(pid) === chat.pid ? 'client' : path.match(/com\.apple\.WebKit\.(WebContent|GPU|Networking)/)?.[1]
      if (role && ppid === parent) console.log(`[ios-e2e] process ${stage} ${role} ${pid} ${time} ${rss}`)
    }
  }
  processes('baseline')
  sample('before')
  await exerciseHiddenPreview(chatPort, fixture.browser, async (png, stage) => {
    if (stage) {
      const file = path.join(SHOTS_DIR, `preview-${stage}.png`)
      stages.push(file)
      return writeFile(file, png)
    }
    sample('captured')
    await writeFile(hidden, png)
    await capture(chat.pid, path.join(SHOTS_DIR, 'preview-away.png'), chatDarkPath)
    sample('idle')
  }, processes)
  await capture(chat.pid, returned, chatDarkPath, chatPort)
  for (const file of stages) execFileSync(IOS_FRAME_BIN, [file, '--form'], {stdio: 'inherit'})
  execFileSync(IOS_FRAME_BIN, [returned, '--preview'])
  console.log('[ios-e2e] verified: one click and the same form after a hidden preview capture')
  await exercisePopup(chatPort, fixture.browser, async (name, png) => {
    const file = path.join(SHOTS_DIR, `${name}.png`)
    const away = path.join(SHOTS_DIR, 'popup-away.png')
    if (png) await writeFile(file, png)
    else await capture(chat.pid, file, name === 'popup-returned' ? away : chatDarkPath)
    if (name !== 'popup-away') execFileSync(IOS_FRAME_BIN, [file, '--preview'])
  })
  await terminateApp(chat.pid)
  activePid = null

  const file = 'offline.html'
  await writeFile(path.join(fixture.project, file),
    '<h1>Offline document</h1><p id="status">Waiting</p><script>document.getElementById("status").textContent="Script ran"</script>')
  await saveWorkspace({version: 1, openFile: {directory: fixture.project, path: file}})
  const reader = launchApp('offline-reader', {SIMCTL_CHILD_RUNE_INSPECT_SOCKET: '127.0.0.1:0'})
  activePid = reader.pid
  const readerPort = await inspector(reader)
  await exerciseHtmlReader(readerPort, name => capture(
    reader.pid, path.join(SHOTS_DIR, `${name}.png`),
    name === 'html-rendered' ? path.join(SHOTS_DIR, 'html-source.png') : chatDarkPath,
    readerPort,
  ))
  await terminateApp(reader.pid)
  activePid = null
  console.log('[ios-e2e] all stages passed')
} catch (err) {
  await terminateApp(activePid).catch(() => {})
  if (fixture) {
    const {stdout, stderr} = fixture.logs()
    console.error('--- codenomad-rs stdout ---\n' + stdout)
    console.error('--- codenomad-rs stderr ---\n' + stderr)
  }
  throw err
} finally {
  if (fixture) await fixture.stop()
  await rm(workRoot, {recursive: true, force: true}).catch(() => {})
}
