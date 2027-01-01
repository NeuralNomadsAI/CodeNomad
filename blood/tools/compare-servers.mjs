// Asks two servers the same reads and says how the answers differ, or times them.
// compare-servers.mjs <diff|time> <reference url> <other url> [reads file]
// CN_LIVE_PASSWORD, CN_LIVE_REPOSITORY; see compare-servers.ps1, which starts both.
import { readFileSync, writeFileSync } from 'node:fs'

const [mode, referenceUrl, otherUrl, readsFile] = process.argv.slice(2)
const password = process.env.CN_LIVE_PASSWORD
const repository = process.env.CN_LIVE_REPOSITORY
const directory = encodeURIComponent(repository)

async function server(base) {
  const login = await fetch(`${base}/api/auth/login`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ username: 'trial', password }) })
  if (!login.ok) throw new Error(`${base} refused the sign-in: ${login.status}`)
  const cookie = login.headers.getSetCookie().map((c) => c.split(';')[0]).join('; ')
  const ask = async (path, init = {}) => {
    const answer = await fetch(`${base}/${path}`, { ...init, headers: { cookie, ...init.headers }, signal: AbortSignal.timeout(15_000) })
    return { status: answer.status, type: (answer.headers.get('content-type') ?? '').split(';')[0], text: await answer.text() }
  }
  const opened = await ask('api/workspaces', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ path: repository }) })
  if (opened.status >= 300) throw new Error(`${base} did not open the repository: ${opened.status} ${opened.text.slice(0, 200)}`)
  return { base, cookie, ask, workspace: JSON.parse(opened.text).id }
}

async function sessions() {
  const service = JSON.parse(readFileSync(`${process.env.XDG_STATE_HOME}/opencode/service.json`, 'utf8'))
  const headers = { authorization: `Basic ${Buffer.from(`opencode:${service.password}`).toString('base64')}`, 'content-type': 'application/json' }
  const at = service.url.replace(/\/$/, '')
  const listed = await (await fetch(`${at}/api/session?limit=50`, { headers })).json()
  if (listed.data.length >= 12) return listed.data[0].id
  let last
  for (let i = 1; i <= 12; i++) {
    last = (await (await fetch(`${at}/api/session`, { method: 'POST', headers, body: JSON.stringify({ location: { directory: repository }, title: `Session ${i}` }) })).json()).data.id
    await fetch(`${at}/api/session/${last}/prompt`, { method: 'POST', headers, body: JSON.stringify({ text: `Question ${i}` }) })
  }
  return last
}

// `{w}` the workspace, `{s}` a session, `{d}` the repository.
const READS = `
api/auth/status
api/meta
api/workspaces
api/workspaces/{w}
api/workspaces/temporary
api/workspaces/{w}/worktrees
api/workspaces/{w}/session-favorites
api/workspaces/{w}/pending-requests?directory={d}
api/workspaces/{w}/permission/saved?directory={d}
api/workspaces/{w}/sessions/{s}/permission-mode?directory={d}
api/workspaces/{w}/sessions/{s}/permission-receipts?directory={d}
api/workspaces/{w}/sessions/{s}/goal?directory={d}
api/workspaces/{w}/sessions/{s}/context/usage?directory={d}
api/workspaces/{w}/sessions/{s}/jobs?directory={d}
api/workspaces/{w}/sessions/{s}/automations
api/workspaces/{w}/sessions/{s}/export?directory={d}
api/workspaces/{w}/files?path=.&directory={d}
api/workspaces/{w}/files/preview?path=README.md&directory={d}
api/workspaces/{w}/files/content?path=README.md&directory={d}
api/workspaces/{w}/files/search?q=READ&directory={d}
api/workspaces/{w}/files/content-search?q=Trial&directory={d}&case_sensitive=false&limit=20
api/workspaces/{w}/files/media?path=pixel.png&directory={d}
api/filesystem?includeFiles=
api/filesystem?includeFiles=&path={d}
api/filesystem/files/content?path={d}%2FREADME.md&encoding=base64
api/workspaces/{w}/git-branches
api/workspaces/{w}/repository-source
api/workspaces/{w}/worktrees/root/git-status
api/workspaces/{w}/worktrees/root/git-diff?path=README.md&scope=unstaged
api/workspaces/{w}/worktrees/root/git-history?offset=0
api/workspaces/{w}/integrations?directory={d}
api/workspaces/{w}/subagent-depth?directory={d}
api/workspaces/{w}/websearch-settings?directory={d}
api/workspaces/{w}/image-settings?directory={d}
api/workspaces/{w}/plugin-controls?directory={d}
api/workspaces/{w}/service-usage/owner
api/workspaces/{w}/service-usage/cache?timezone=UTC
api/workspaces/{w}/service-usage?from=1798000000000&to=1798604800000&timezone=UTC
api/workspaces/{w}/service-usage?from=1798000000000&to=1798604800000&timezone=UTC&scope=project
api/workspaces/{w}/service-usage?from=1
api/usage/none
api/workspaces/{w}/missions/calendars
api/workspaces/{w}/missions/v3
api/workspaces/{w}/missions/v3/summaries
api/missions/playbooks?taskMode=native
api/missions/v3/playbooks
api/storage/config/ui
api/storage/config/server
api/storage/state/ui
api/config-files
api/server/update
api/opencode/login-start
api/speech/capabilities
api/speech/conversation/engine
api/direct/threads
api/telegram/status
api/slack/status
api/discord/status
api/sidecars
api/panel-scripts
api/panel-scripts/integrations?instanceId={w}
api/panel-extensions
api/push/key
api/memory/settings
api/remote-control
api/remote-servers/ssh-hosts
api/usage/none?instanceId={w}&sessionId={s}&modelId=none
workspaces/{w}/instance/api/session?directory={d}&limit=50
workspaces/{w}/instance/api/session/{s}
workspaces/{w}/instance/api/session/{s}/message?limit=50
workspaces/{w}/instance/api/session/active
workspaces/{w}/instance/api/agent?location%5Bdirectory%5D={d}
workspaces/{w}/instance/api/model?location%5Bdirectory%5D={d}
workspaces/{w}/instance/api/provider?location%5Bdirectory%5D={d}
workspaces/{w}/instance/api/command?location%5Bdirectory%5D={d}
workspaces/{w}/instance/api/location?location%5Bdirectory%5D={d}
workspaces/{w}/instance/api/plugin?location%5Bdirectory%5D={d}
`.trim().split('\n')

const fill = (read, side, session) => read.replaceAll('{w}', side.workspace).replaceAll('{s}', session).replaceAll('{d}', directory)
const kind = (v) => (Array.isArray(v) ? 'list' : v === null ? 'null' : typeof v)
const identity = (v) => (v && typeof v === 'object' ? v.id ?? v.name ?? v.path ?? v.slug : v)

function differences(a, b, at, out) {
  if (kind(a) !== kind(b)) return out.push(`${at}: ${kind(a)} vs ${kind(b)}`)
  if (kind(a) === 'list') {
    if (a.length !== b.length) out.push(`${at}: ${a.length} vs ${b.length} items`)
    const [x, y] = [a.map(identity), b.map(identity)].map((l) => l.map(String))
    if (a.length === b.length && x.join() !== y.join() && [...x].sort().join() === [...y].sort().join()) out.push(`${at}: order differs`)
    for (let i = 0; i < Math.min(a.length, b.length, 3); i++) differences(a[i], b.find((v) => identity(v) === identity(a[i])) ?? b[i], `${at}[]`, out)
  } else if (kind(a) === 'object') {
    for (const key of Object.keys(a)) if (!(key in b)) out.push(`${at}.${key}: missing`)
    for (const key of Object.keys(b)) if (!(key in a)) out.push(`${at}.${key}: extra`)
    for (const key of Object.keys(a)) if (key in b) differences(a[key], b[key], `${at}.${key}`, out)
  }
}

const parsed = (text) => { try { return JSON.parse(text) } catch { return undefined } }

async function diff(reference, other, session) {
  for (const read of READS) {
    const got = []
    for (const side of [reference, other]) {
      try {
        const answer = await side.ask(fill(read, side, session))
        answer.text = answer.text.replaceAll(side.workspace, '{w}')
        got.push(answer)
      } catch (e) { got.push({ status: e.name, type: '', text: '' }) }
    }
    const [a, b] = got
    const out = []
    if (a.status !== b.status) out.push(`status ${a.status} vs ${b.status} ${(parsed(b.text)?.error ?? b.text).toString().slice(0, 80)}`)
    else {
      if (a.type !== b.type) out.push(`type ${a.type} vs ${b.type}`)
      const [x, y] = [parsed(a.text), parsed(b.text)]
      if (x !== undefined && y !== undefined) differences(x, y, '$', out)
      else if (a.text !== b.text) out.push(`body ${a.text.length} vs ${b.text.length} bytes`)
    }
    if (out.length) console.log(`${read}\t${a.status}\t${b.status}\t${[...new Set(out)].slice(0, 8).join('; ')}`)
  }
}

async function time(reference, other, session) {
  const reads = readFileSync(readsFile, 'utf8').trim().split(/\r?\n/)
  const rounds = 50
  const rows = []
  for (const read of reads) {
    const row = { read }
    const took = [[], []]
    const status = [0, 0]
    // Turn about, so that neither has the machine's quiet moments to itself. The first pair warms up.
    for (let i = 0; i <= rounds; i++) for (const n of i % 2 ? [1, 0] : [0, 1]) {
      const side = [reference, other][n]
      const start = performance.now()
      const answer = await side.ask(fill(read, side, session))
      if (i) took[n].push(performance.now() - start)
      status[n] = answer.status
    }
    for (const [n, name] of ['reference', 'other'].entries()) {
      took[n].sort((a, b) => a - b)
      row[name] = { status: status[n], median: +took[n][rounds >> 1].toFixed(1), worst: +took[n].at(-1).toFixed(1) }
    }
    rows.push(row)
    console.log(`${read.padEnd(78)} ${row.reference.status} ${row.reference.median}/${row.reference.worst}   ${row.other.status} ${row.other.median}/${row.other.worst}`)
  }
  writeFileSync(`${readsFile}.times.json`, JSON.stringify(rows, null, 1))
}

const session = await sessions()
const reference = await server(referenceUrl)
const other = await server(otherUrl)
await (mode === 'time' ? time : diff)(reference, other, session)
