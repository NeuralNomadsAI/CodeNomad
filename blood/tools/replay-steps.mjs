// The invented data and the requests of replay.mjs. A step is [title or null, method, path, body, extra].
// In a path or a body: {w} the workspace, {s} {s2} {s3} conversations, {d} the repository (encoded), {D} as it is,
// {root} the side's folder, {base} its address, {site} the port of a small local site. `save` keeps a value.
import { execFileSync } from 'node:child_process'
import { createECDH } from 'node:crypto'
import { mkdirSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

const AT = 1_790_000_000_000
const DATE = '2026-11-01T10:00:00.000Z'
const PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=='

export async function setup(side, { startOpenCode, openCode }) {
  // The same commits on both sides, and those a server makes too when it passes the dates on.
  Object.assign(side.env, { GIT_AUTHOR_DATE: DATE, GIT_COMMITTER_DATE: DATE })
  const repo = side.repo
  const git = (...args) => execFileSync('git', ['-C', repo, ...args], { env: side.env, encoding: 'utf8', windowsHide: true }).trim()
  const write = (path, text) => { mkdirSync(join(path, '..'), { recursive: true }); writeFileSync(path, text) }
  mkdirSync(repo, { recursive: true })
  write(join(repo, 'README.md'), '# Trial repository\n')
  write(join(repo, 'src', 'main.txt'), 'first line\nsecond line\n')
  write(join(repo, 'src', 'été à Nîmes.txt'), 'accentué\n')
  writeFileSync(join(repo, 'pixel.png'), Buffer.from(PNG, 'base64'))
  git('init', '-q', '-b', 'main')
  git('config', 'user.name', 'Trial')
  git('config', 'user.email', 'trial@example.invalid')
  git('config', 'core.autocrlf', 'false')
  git('add', '.')
  git('commit', '-q', '-m', 'first commit')
  write(join(repo, 'src', 'main.txt'), 'first line\nsecond line\nthird line\n')
  git('commit', '-q', '-a', '-m', 'second commit', '-m', 'With a body.')
  git('branch', 'other')
  side.vars.commit = git('rev-parse', 'HEAD')
  write(join(repo, 'README.md'), '# Trial repository\nchanged\n')
  write(join(repo, 'new.txt'), 'untracked\n')
  write(join(side.dir, 'plain-folder', 'note.txt'), 'outside any repository\n')
  write(join(side.dir, 'gone-repository', 'a.txt'), 'soon gone\n')

  write(join(side.data, 'config.yaml'), 'ui:\n  settings:\n    locale: fr\n    showThinking: true\nzzUnknownOwner:\n  kept: "été"\n  list: [1, 2.5, true, null]\n')
  write(join(side.data, 'state.yaml'), `ui:\n  recentFolders:\n    - path: 'D:\\été\\projet'\n      lastAccessed: ${AT}\n`)
  write(join(side.data, 'memory', 'global', 'long.md'), `---\ntitle: Mémoire invented - été\ntype: preference\nid: long\ncreatedAt: ${DATE}\nupdatedAt: ${DATE}\n---\nÀ Nîmes.`)

  await startOpenCode(side)
  for (const [key, title] of [['s', 'Conversation one - été'], ['s2', 'Conversation two'], ['s3', 'Conversation three']]) {
    side.vars[key] = (await openCode(side, '/api/session', { location: { directory: repo }, title })).id
    // The list is ordered by time.
    await new Promise((done) => setTimeout(done, 30))
  }
  try {
    side.vars.a = (await openCode(side, '/api/experimental/automation', { name: 'Weekly', sessionID: side.vars.s, location: { directory: repo },
      trigger: { type: 'cron', cron: '0 9 * * 1', tz: 'UTC' }, action: { type: 'prompt', prompt: 'Check' } })).id
  } catch (e) { console.log(e.message) }

  const message = (thread, n, more = {}) => ({ id: `dmsg_${thread}_${n}`, threadId: thread, sender: 'agent', kind: 'info', text: `Message ${n} - été`, createdAt: AT + n, ...more })
  const thread = (n, session, messages, more = {}) => ({ id: `dth_${n}`, target: { sessionId: session, directory: repo }, title: `Fil ${n} - été`, unreadCount: 0, needsReply: false, createdAt: AT, updatedAt: AT + n, messages, ...more })
  write(join(side.data, 'direct-threads.json'), JSON.stringify({ version: 1, threads: [
    thread(0, side.vars.s, [message('dth_0', 1, { kind: 'question', choices: [{ id: 'yes', label: 'Oui' }, { id: 'no', label: 'Non' }] })], { needsReply: true, unreadCount: 1 }),
    thread(1, side.vars.s2, [message('dth_1', 1), message('dth_1', 2, { kind: 'update' })], { unreadCount: 2 }),
  ] }))
}

// ---- Reads

const W = 'api/workspaces/{w}'
const T = `${W}/worktrees/root`
const S = `${W}/sessions/{s}`
const I = 'workspaces/{w}/instance'
const get = (path, extra, title = null) => [title, 'GET', path, undefined, extra]

const reads = [
  get('api/auth/status'), get('api/meta'), get('api/workspaces'), get(W), get('api/workspaces/temporary'),
  get(`${W}/worktrees`), get(`${W}/worktrees?fresh=true`),
  get(`${W}/files?path=.`), get(`${W}/files?path=src`), get(`${W}/files/preview?path=README.md`), get(`${W}/files/content?path=README.md`),
  get(`${W}/files/search?q=main`), get(`${W}/files/search?q=`), get(`${W}/files/content-search?q=line&case_sensitive=false&limit=20`), get(`${W}/files/media?path=pixel.png`),
  get('api/filesystem?includeFiles=true', { pick: (b) => b.entries.filter((e) => !e.name.startsWith('opencode.')).map((e) => [e.name, e.type, e.path]) }), get('api/filesystem?includeFiles=false&path={d}'), get('api/filesystem/files/content?path={d}%2FREADME.md&encoding=base64'), get('api/filesystem/files/media?path={d}%2Fpixel.png'),
  get(`${W}/git-branches?directory={d}`), get(`${W}/repository-source?directory={d}`), get(`${W}/git-branches`), get(`${T}/git-status`),
  get(`${T}/git-diff?path=README.md&scope=unstaged`), get(`${T}/git-diff?path=new.txt&scope=unstaged`), get(`${T}/git-history?offset=0`), get(`${T}/git-history/{commit}`),
  get(`${W}/session-favorites`), get(`${W}/pending-requests?directories={d}`), get(`${W}/permission/saved?directory={d}`), get(`${W}/background-shells?directory={d}`),
  get(`${S}/permission-mode?directory={d}`), get(`${S}/permission-receipts?unanchored=true`),
  get(`${S}/goal?directory={d}`), get(`${S}/context/usage`, { pick: ({ estimatedTotal, buckets, ...rest }) => ({ ...rest, buckets: buckets.map((b) => b.id) }) }), get(`${S}/jobs`), get(`${S}/automations`), get(`${S}/export`, { pick: ({ exportedAt, ...rest }) => rest }),
  get(`${I}/api/session?limit=20&directory={d}`), get(`${I}/api/session/{s}`), get(`${I}/api/session/{s}/message?limit=20`), get(`${I}/api/session/active`),
  get(`${I}/api/agent?location%5Bdirectory%5D={d}`, { pick: (b) => b.data?.map((a) => a.id).sort() }),
  get('api/config-files'), get('api/config-files/opencode-global/content'),
  get('api/storage/config/ui'), get('api/storage/config/server'), get('api/storage/state/ui'), get('api/storage/instances/{w}'),
  get('api/memory/settings'), ['memory list global', 'POST', 'api/memory', { operation: { action: 'list', scope: 'global' }, }, { pick: ({ observedAt, ...rest }) => rest }],
  ['memory list project', 'POST', 'api/memory', { operation: { action: 'list', scope: 'project' }, context: { workspaceId: '{w}', directory: '{D}' } }, { pick: ({ observedAt, ...rest }) => rest }],
  get('api/direct/threads'), get('api/direct/threads/dth_0'), get('api/direct/threads/dth_1'),
  get('api/telegram/status'), get('api/slack/status'), get('api/discord/status'),
  get('api/usage/anthropic?directory={d}'), get('api/usage/openai?directory={d}'), get('api/usage/none?directory={d}'), get('api/usage/none'),
  get(`${W}/provider-accounts/anthropic?directory={d}`), get(`${W}/provider-accounts/openai?directory={d}`), get(`${W}/provider-accounts/openai`),
  get(`${W}/service-usage/owner`), get(`${W}/service-usage/cache?timezone=UTC`),
  get(`${W}/service-usage?from=1798000000000&to=1798604800000&timezone=UTC`), get(`${W}/service-usage?from=1798000000000&to=1798604800000&timezone=UTC&scope=project`), get(`${W}/service-usage?from=1`),
  get(`${W}/integrations?directory={d}`), get(`${W}/subagent-depth?directory={d}`), get(`${W}/websearch-settings?directory={d}`), get(`${W}/image-settings?directory={d}`), get(`${W}/plugin-controls?directory={d}`),
  get('api/panel-extensions'), get('api/panel-scripts'), get('api/panel-scripts/catalog'), get('api/panel-scripts/integrations'),
  get('api/push/status'), get('api/push/routes/unknown'), get('api/sidecars'),
  get('api/speech/capabilities'), get('api/speech/conversation/engine'),
  get('api/opencode/update'), get('api/opencode/login-start'), get('api/opencode/logs', { pick: (b) => Object.keys(b) }),
  get('api/remote-control/status'), get('api/remote-control/devices'), get('api/remote-control/device-requests'),
  get('api/missions/playbooks'), get('api/missions/v3/playbooks'), get(`${W}/missions/v3`), get(`${W}/missions/v3/summaries`), get(`${W}/missions/calendars`),
  get('api/server/update'), get('api/desktop/update'), get('api/remote-servers/ssh-hosts'),
  get('login'), get('auth/token'), get('remote-pair'), get('sidecars/unknown/'), get('previews/00000000-0000-4000-8000-000000000000/'),
]

// ---- Errors

const NOBODY = '00000000-0000-4000-8000-000000000000'
const N = `api/workspaces/${NOBODY}`
const NS = 'ses_000000000000000000000000000'
const bad = (method, path, title) => [title ?? `bad body ${method} ${path}`, method, path, undefined, { raw: '{not json' }]
const empty = (method, path) => [`empty object ${method} ${path}`, method, path, {}]

const errors = [
  get('api/nothing-here'), ['wrong method', 'DELETE', 'api/meta'], ['signed out', 'GET', 'api/workspaces', undefined, { headers: { cookie: '' } }],
  ['foreign origin', 'PATCH', 'api/storage/config/ui', {}, { headers: { origin: 'https://example.invalid' } }],
  get(N), get(`${N}/files?path=.`), get(`${N}/files/content?path=README.md`), get(`${N}/git-branches`), get(`${N}/worktrees`), get(`${N}/worktrees/root/git-status`), get(`${N}/session-favorites`), get(`${N}/missions/v3`),
  get(`workspaces/${NOBODY}/instance/api/session`),
  get(`${W}/sessions/${NS}/goal?directory={d}`), get(`${W}/sessions/${NS}/export?directory={d}`), get(`${W}/sessions/${NS}/automations`), get(`${W}/sessions/${NS}/context/usage?directory={d}`), get(`${W}/sessions/${NS}/permission-mode?directory={d}`),
  get(`${W}/worktrees/nothing/git-status`), get(`${T}/git-history/0000000000000000000000000000000000000000`), get(`${T}/git-diff?path=absent&scope=unstaged`),
  get(`${W}/files?path=..`), get(`${W}/files/content?path=absent.txt`), get(`${W}/files/content?path=..%2Fplain-folder%2Fnote.txt`), get('api/filesystem?path={d}%2Fabsent'),
  get('api/direct/threads/dth_absent'), ['reply to an unknown thread', 'POST', 'api/direct/threads/dth_absent/replies', { text: 'x', clientMessageId: 'c-absent' }],
  get('api/storage/config/nobody'), get(`api/storage/instances/${NOBODY}`), get('api/config-files/nothing/content'), get('api/panel-extensions/nothing/panel'), get(`${W}/missions/v3/msn_absent`), get(`${W}/missions/msn_absent/content`),
  bad('POST', 'api/workspaces'), bad('PATCH', 'api/storage/config/ui'), bad('PUT', 'api/memory/settings'), bad('POST', 'api/memory'), bad('POST', 'api/sidecars'), bad('POST', 'api/previews'),
  bad('POST', `${T}/git-stage`), bad('POST', `${T}/git-commit`), bad('PUT', `${W}/session-favorites/{s}`), bad('PUT', 'api/push/subscription'), bad('POST', `${W}/missions/v3`), bad('POST', 'api/remote-servers/probe'), bad('POST', 'api/auth/login'), bad('PUT', `${W}/subagent-depth?directory={d}`),
  empty('POST', 'api/workspaces'), empty('POST', 'api/sidecars'), empty('POST', 'api/previews'), empty('POST', `${T}/git-stage`), empty('POST', `${T}/git-commit`), empty('POST', `${W}/worktrees`), empty('POST', 'api/workspaces/clone'), empty('POST', 'api/filesystem/folders'), empty('POST', `${W}/missions/v3`), empty('POST', 'api/remote-servers/probe'), empty('POST', 'api/opencode/service'), empty('POST', 'api/storage/binaries/validate'),
  ['open a folder that is not there', 'POST', 'api/workspaces', { path: '{root}\\absent' }],
  ['delete an unknown workspace', 'DELETE', N], ['delete an unknown sidecar', 'DELETE', 'api/sidecars/nothing'], ['delete an unknown preview', 'DELETE', `api/previews/${NOBODY}`], ['revoke an unknown device', 'DELETE', `api/remote-control/devices/${NOBODY}`],
  ['open the folder about to go', 'POST', 'api/workspaces', { path: '{root}\\gone-repository' }, { save: { gone: (b) => b.id }, always: true }],
  ['remove it', 'GET', 'api/workspaces/{gone}', undefined, { always: true, before: (side) => rmSync(join(side.dir, 'gone-repository'), { recursive: true, force: true }) }],
  get('api/workspaces/{gone}/files?path=.'), get('api/workspaces/{gone}/files/content?path=a.txt'), get('api/workspaces/{gone}/files/search?q=a'), get('api/workspaces/{gone}/git-branches'), get('api/workspaces/{gone}/worktrees'), get('api/workspaces/{gone}/worktrees/root/git-status'), get('api/workspaces/{gone}/subagent-depth'), get('workspaces/{gone}/instance/api/session?limit=5'),
  ['close the gone workspace', 'DELETE', 'api/workspaces/{gone}', undefined, { always: true }],
]

// ---- Writes, each followed by what it should have changed

const keys = createECDH('prime256v1'); keys.generateKeys()
const subscription = { endpoint: 'https://fcm.googleapis.com/fcm/send/replay', expirationTime: null, keys: { p256dh: keys.getPublicKey('base64url'), auth: Buffer.alloc(16, 7).toString('base64url') } }

const writes = [
  // Settings
  ['settings: patch config', 'PATCH', 'api/storage/config/ui', { settings: { locale: 'en', zzUnknown: { deep: [1, 'two', null] } } }],
  ['settings: remove a key', 'PATCH', 'api/storage/config/ui', { settings: { zzUnknown: null } }],
  ['settings: patch state', 'PATCH', 'api/storage/state/ui', { recentFolders: [{ path: '{D}', lastAccessed: AT }] }],
  ['settings: patch not an object', 'PATCH', 'api/storage/config/ui', []],
  get('api/storage/config/ui'), get('api/storage/state/ui'),
  ['instances: put', 'PUT', 'api/storage/instances/{w}', { messageHistory: ['première'], agentModelSelections: {} }], get('api/storage/instances/{w}'),
  ['config file: save', 'PUT', 'api/config-files/opencode-global/content', { contents: '{\n  // été\n}\n' }], get('api/config-files/opencode-global/content'),
  ['config file: save over another version', 'PUT', 'api/config-files/opencode-global/content', { contents: '{}', expectedVersion: 'nothing' }],
  // Files
  ['files: save', 'PUT', `${W}/files/content?path=new.txt`, { contents: 'saved\n' }], get(`${W}/files/content?path=new.txt`),
  ['files: create', 'PUT', `${W}/files/content?path=src%2Fcreated.txt`, { contents: 'created\n' }],
  ['files: new folder', 'POST', 'api/filesystem/folders', { parentPath: '{D}', name: 'made' }], ['files: new folder again', 'POST', 'api/filesystem/folders', { parentPath: '{D}', name: 'made' }],
  get(`${W}/files?path=.`),
  // Git
  ['git: stage', 'POST', `${T}/git-stage`, { paths: ['README.md', 'new.txt'] }], get(`${T}/git-status`), get(`${T}/git-diff?path=README.md&scope=staged`),
  ['git: unstage', 'POST', `${T}/git-unstage`, { paths: ['new.txt'] }], get(`${T}/git-status`),
  ['git: stage nothing', 'POST', `${T}/git-stage`, { paths: [] }], ['git: stage outside', 'POST', `${T}/git-stage`, { paths: ['../plain-folder/note.txt'] }],
  ['git: commit', 'POST', `${T}/git-commit`, { message: 'third commit — été' }], get(`${T}/git-history?offset=0`, { save: { head: (b) => b.commits[0].sha ?? b.commits[0].hash ?? b.commits[0].id } }),
  ['git: commit nothing', 'POST', `${T}/git-commit`, { message: 'empty' }],
  ['git: amend', 'POST', `${T}/git-commit-amend/{head}`, { message: 'third commit, amended', reference: 'refs/heads/main' }], get(`${T}/git-history?offset=0`),
  ['git: discard', 'POST', `${T}/git-discard`, { paths: ['src/created.txt'] }], get(`${T}/git-status`),
  ['git: init', 'POST', 'api/workspaces', { path: '{root}\\plain-folder' }, { save: { plain: (b) => b.id } }],
  get('api/workspaces/{plain}/repository-source'), ['git: init a plain folder', 'POST', 'api/workspaces/{plain}/git-init', { directory: '{root}\\plain-folder' }], get('api/workspaces/{plain}/repository-source'),
  ['workspace: close', 'DELETE', 'api/workspaces/{plain}'], get('api/workspaces'),
  ['workspace: open twice', 'POST', 'api/workspaces', { path: '{D}' }],
  ['workspace: clone', 'POST', 'api/workspaces/clone', { repositoryUrl: '{D}', destinationPath: '{root}\\cloned', cleanup: false }, { timeout: 60_000 }], get('api/workspaces'),
  // Worktrees
  ['worktrees: create', 'POST', `${W}/worktrees`, { slug: 'feature', fromSlug: 'root' }], get(`${W}/worktrees`), get(`${W}/worktrees/feature/git-status`),
  ['worktrees: create again', 'POST', `${W}/worktrees`, { slug: 'feature' }], ['worktrees: bad name', 'POST', `${W}/worktrees`, { slug: '../x' }],
  ['worktrees: move a conversation', 'POST', `${W}/sessions/{s3}/worktree`, { worktreeSlug: 'feature' }], get(`${I}/api/session/{s3}`),
  ['worktrees: move it back', 'POST', `${W}/sessions/{s3}/worktree`, { worktreeSlug: 'root' }],
  ['worktrees: remove', 'DELETE', `${W}/worktrees/feature`, undefined, { timeout: 60_000 }], get(`${W}/worktrees`), ['worktrees: remove root', 'DELETE', `${W}/worktrees/root`],
  // Conversations
  ['sessions: favorite', 'PUT', `${W}/session-favorites/{s}`, { favorite: true }], get(`${W}/session-favorites`), ['sessions: unfavorite', 'PUT', `${W}/session-favorites/{s}`, { favorite: false }],
  ['sessions: favorite unknown', 'PUT', `${W}/session-favorites/${NS}`, { favorite: true }],
  ['sessions: permission mode', 'PUT', `${S}/permission-mode?directory={d}`, { mode: 'yolo' }], get(`${S}/permission-mode?directory={d}`),
  ['sessions: create', 'POST', `${I}/api/session`, { location: { directory: '{D}' }, title: 'Made here' }, { save: { made: (b) => b.data.id } }],
  ['sessions: rename', 'PATCH', `${I}/api/session/{made}`, { title: 'Renamed' }], get(`${I}/api/session/{made}`),
  ['sessions: fork', 'POST', `${W}/session-history/fork`, { sessionID: '{s}', directory: '{D}' }],
  ['sessions: history query', 'POST', `${W}/session-history/query`, { query: 'Conversation' }], ['sessions: history ranked', 'POST', `${W}/session-history/ranked`, { query: 'Conversation' }],
  ['sessions: pruning preview', 'POST', `${W}/session-pruning/preview`, {}],
  ['sessions: export then import', 'GET', `${S}/export?directory={d}`, undefined, { save: { exported: (b) => b } }],
  ['sessions: import', 'POST', `${W}/sessions/import`, { directory: '{D}' }],
  ['sessions: cleanup', 'POST', `${W}/session-cleanup/{made}`, {}], get(`${I}/api/session/{made}`),
  ['sessions: jobs cancel', 'POST', `${S}/jobs/cancel`, { id: 'job_000000000000000' }],
  // Automations
  get(`${S}/automations`, { save: { base: (b) => b.automations[0].revision }, always: true }), ['automations: pause', 'POST', `${S}/automations/{a}/pause`], get(`${S}/automations`, { save: { base: (b) => b.automations[0].revision } }), ['automations: resume', 'POST', `${S}/automations/{a}/resume`],
  ['automations: edit', 'PATCH', `${S}/automations/{a}`, { base: '{base}', name: 'Renamed' }], ['automations: edit unknown', 'PATCH', `${S}/automations/aut_absent`, { base: '{base}', name: 'x' }],
  ['automations: remove done', 'DELETE', `${S}/automations/done`], ['automations: delete', 'DELETE', `${S}/automations/{a}`], get(`${S}/automations`),
  // Direct
  ['direct: read', 'POST', 'api/direct/threads/dth_1/read', {}], get('api/direct/threads/dth_1'),
  ['direct: reply', 'POST', 'api/direct/threads/dth_0/replies', { text: 'Oui', choiceId: 'yes', clientMessageId: 'replay-1' }, { timeout: 60_000 }], get('api/direct/threads/dth_0'),
  ['direct: the same reply again', 'POST', 'api/direct/threads/dth_0/replies', { text: 'Oui', choiceId: 'yes', clientMessageId: 'replay-1' }], get('api/direct/threads'),
  ['direct: unknown form', 'DELETE', 'api/direct/threads/dth_0/forms/frm_000000000000000'],
  // Memory
  ['memory: off', 'PUT', 'api/memory/settings', { enabled: false }], get('api/memory/settings'), ['memory: on', 'PUT', 'api/memory/settings', { enabled: true }],
  ['memory: read one', 'POST', 'api/memory', { operation: { action: 'read', scope: 'global', id: 'long' }, context: { workspaceId: '{w}', directory: '{D}' } }, { pick: ({ observedAt, ...rest }) => rest, save: { revision: (b) => b.entry.revision } }],
  ['memory: edit', 'POST', 'api/memory', { operation: { action: 'save', scope: 'global', id: 'long', revision: '{revision}', content: { title: 'Edited', type: 'fact', text: 'Avignon' } }, context: { workspaceId: '{w}', directory: '{D}' } }],
  ['memory: edit an old revision', 'POST', 'api/memory', { operation: { action: 'save', scope: 'global', id: 'long', revision: '{revision}', content: { title: 'Late', type: 'fact', text: 'x' } }, context: { workspaceId: '{w}', directory: '{D}' } }],
  ['memory: delete unknown', 'POST', 'api/memory', { operation: { action: 'delete', scope: 'global', id: 'absent', revision: '1' }, context: { workspaceId: '{w}', directory: '{D}' } }],
  // Missions
  ['missions: create', 'POST', `${W}/missions/v3`, { title: 'Trial mission', objective: 'Do nothing', directory: '{D}', requestId: 'replay-mission' }, { timeout: 60_000, save: { m: (b) => b.mission?.id ?? b.id } }],
  // Each server makes the conversation of the coordinator in its own time.
  () => new Promise((done) => setTimeout(done, 5000)),
  get(`${W}/missions/v3`), get(`${W}/missions/v3/{m}`), ['missions: stop', 'POST', `${W}/missions/v3/{m}/control`, { action: 'pause' }], get(`${W}/missions/v3/{m}/map`), get(`${W}/missions/v3/{m}/text?field=objective`),
  ['missions: delete', 'DELETE', `${W}/missions/v3/{m}`],
  ['missions: calendar create', 'POST', `${W}/missions/calendars`, { title: 'Weekly', objective: 'x' }], get(`${W}/missions/calendars`),
  // Accounts and usage
  ['accounts: choose unknown', 'PUT', `${W}/provider-accounts/anthropic`, { order: [], rotation: false }], get(`${W}/provider-accounts/anthropic`),
  ['accounts: forget an unknown wait', 'DELETE', 'api/quota-waits/{s}'],
  ['depth: put', 'PUT', `${W}/subagent-depth?directory={d}`, { depth: 2, scope: 'project', directory: '{D}' }], get(`${W}/subagent-depth?directory={d}`),
  ['websearch: put', 'PUT', `${W}/websearch-settings`, { directory: '{D}', scope: 'project', provider: 'opencode' }], get(`${W}/websearch-settings?directory={d}`),
  ['images: put', 'PUT', `${W}/image-settings`, { directory: '{D}', scope: 'project', provider: null }], get(`${W}/image-settings?directory={d}`),
  ['plugins: add a source', 'POST', `${W}/plugin-sources`, { directory: '{D}', scope: 'project', source: 'replay-plugin' }], get(`${W}/plugin-controls?directory={d}`),
  // Push
  ['push: subscribe', 'PUT', 'api/push/subscription', { subscription, preferences: { directMessages: false, needsInput: true, sessionDone: true } }], get('api/push/status'),
  ['push: unsubscribe', 'DELETE', 'api/push/subscription', { endpoint: subscription.endpoint }], get('api/push/status'),
  // Saved servers, previews, SideCars
  ['saved: probe nothing', 'POST', 'api/remote-servers/probe', { baseUrl: 'https://127.0.0.1:1', skipTlsVerify: false }, { timeout: 60_000 }],
  ['saved: probe a plain site', 'POST', 'api/remote-servers/probe', { baseUrl: 'http://127.0.0.1:{site}', skipTlsVerify: false }],
  ['saved: connect unknown', 'POST', 'api/remote-servers/srv-absent/connect', {}], ['saved: forget unknown', 'POST', 'api/remote-servers/srv-absent/forget', {}],
  ['previews: register', 'POST', 'api/previews', { url: 'http://127.0.0.1:{site}/page' }, { save: { token: (b) => b.token ?? b.id ?? b.proxyUrl.split('/').filter(Boolean).at(-1) }, pick: ({ token, proxyUrl, createdAt, ...rest }) => ({ ...rest, token: typeof token, proxyUrl: typeof proxyUrl }) }],
  get('previews/{token}/page'), ['previews: post through', 'POST', 'previews/{token}/form', { a: 1 }], ['previews: remove', 'DELETE', 'api/previews/{token}'], get('previews/{token}/page'),
  ['sidecars: create', 'POST', 'api/sidecars', { name: 'Site', port: '{site}', insecure: true, prefixMode: 'strip' }, { save: { car: (b) => b.id } }],
  ['sidecars: create number', 'POST', 'api/sidecars', { name: 'Autre', port: 4321, insecure: true, prefixMode: 'preserve' }, { save: { car2: (b) => b.id } }],
  get('api/sidecars'), get('sidecars/{car}/page'), ['sidecars: rename', 'PUT', 'api/sidecars/{car2}', { name: 'Autre bis' }], get('api/sidecars'), ['sidecars: delete', 'DELETE', 'api/sidecars/{car2}'], get('api/sidecars'),
  // Panels
  ['panels: inspect nothing', 'POST', 'api/panel-scripts/inspect', { archiveBase64: 'bm90IGEgemlw' }], ['panels: install nothing', 'POST', 'api/panel-extensions', { archiveBase64: 'bm90IGEgemlw', digest: '0', acknowledged: true }],
  // Temporary workspaces
  ['temporary: create', 'POST', 'api/workspaces/temporary', undefined, { save: { t: (b) => b.workspace?.id ?? b.id, tp: (b) => b.workspace?.path ?? b.path } }], get('api/workspaces/temporary'),
  ['temporary: abandon another', 'POST', 'api/workspaces/temporary/abandon', { path: '{tp}', requestId: 'replay-abandon' }],
  ['temporary: keep', 'POST', 'api/workspaces/{t}/keep', {}], ['temporary: discard', 'POST', 'api/workspaces/{t}/discard', {}], get('api/workspaces/temporary'),
  // Updates and the OpenCode service
  ['updates: binary that is none', 'POST', 'api/storage/binaries/validate', { path: '{D}\\README.md' }],
  ['service: unknown action', 'POST', 'api/opencode/service', { action: 'nothing' }],
  ['voice: engine', 'PATCH', 'api/speech/conversation/engine', { engine: 'gemini-live' }], ['voice: consent', 'PUT', 'api/speech/conversation/consent', { engine: 'gemini-live', version: 2 }], get('api/speech/capabilities'),
  ['voice: transcribe nothing', 'POST', 'api/speech/transcribe', {}],
  // Remote control and accounts of this server
  ['remote: pairing without HTTPS', 'POST', 'api/remote-control/pairings', {}], ['remote: previews', 'PUT', 'api/remote-control/previews', { enabled: false }], get('api/remote-control/status'),
  ['bridges: pairing without a token', 'POST', 'api/telegram/pairing', {}], ['bridges: bad token', 'PUT', 'api/slack/config', { botToken: 'x' }], ['bridges: switch off', 'PUT', 'api/discord/config', { enabled: false }],
  ['logout', 'POST', 'api/auth/logout', undefined, { headers: { cookie: 'nothing=1' } }],
]

// ---- OpenCode stopped

const stopped = [
  get('api/meta'), get('api/workspaces'), get(W), get(`${W}/files?path=.`), get(`${T}/git-status`), get(`${W}/worktrees`),
  get(`${I}/api/session?limit=5`), get(`${S}/goal?directory={d}`), get(`${S}/context/usage`), get(`${S}/export`), get(`${S}/automations`), get(`${S}/jobs`),
  get(`${W}/pending-requests?directories={d}`), get(`${W}/permission/saved?directory={d}`), get(`${W}/session-favorites`), get(`${W}/background-shells?directory={d}`),
  get(`${W}/service-usage/owner`), get(`${W}/integrations?directory={d}`), get(`${W}/subagent-depth?directory={d}`), get(`${W}/websearch-settings?directory={d}`), get(`${W}/plugin-controls?directory={d}`), get(`${W}/provider-accounts/anthropic`), get('api/usage/anthropic'),
  get('api/direct/threads/dth_0'), get(`${W}/missions/v3`),
  ['reply with OpenCode stopped', 'POST', 'api/direct/threads/dth_0/replies', { text: 'Non', clientMessageId: 'replay-2' }, { timeout: 60_000 }],
  ['prompt with OpenCode stopped', 'POST', `${I}/api/session/{s}/prompt`, { text: 'hello' }, { timeout: 60_000 }],
  ['favorite with OpenCode stopped', 'PUT', `${W}/session-favorites/{s}`, { favorite: true }],
  ['open a workspace with OpenCode stopped', 'POST', 'api/workspaces', { path: '{root}\\plain-folder' }, { timeout: 60_000 }],
]

// The agents' tools, called by try-model.mjs in a conversation of each server: what each answered.
const agents = [
  async (sides, { ask, openCode, sleep, judge }) => {
    const answers = []
    for (const side of sides) {
      await ask(side, 'PUT', 'api/memory/settings', { enabled: true })
      const at = `workspaces/${side.vars.w}/instance/api/session`
      const made = await ask(side, 'POST', at, { location: { directory: side.repo }, title: 'Tools', model: { providerID: 'trial', id: 'trial' } })
      const sent = await ask(side, 'POST', `${at}/${made.body?.data?.id}/prompt`, { text: 'agent tools' }, { timeout: 60_000 })
      let said = { made: made.status, sent: sent.status }
      for (let i = 0; i < 240 && sent.status < 300; i++) {
        const messages = JSON.stringify(await openCode(side, `/api/session/${made.body.data.id}/message?limit=200&order=desc`))
        const from = messages.lastIndexOf('ANSWERS {')
        if (from >= 0) { said = answered(messages.slice(from + 8)) ?? said; break }
        if (messages.includes('The history has one commit')) { said = { none: 'no tool offered, or its call failed' }; break }
        await sleep(250)
      }
      // An answer is a text, which most tools make of JSON: its members are compared, not their order.
      const opened = (text) => { try { return JSON.parse(text) } catch { return text } }
      answers.push(side.normal(Object.fromEntries(Object.entries(said).map(([tool, text]) => [tool, opened(text)]))))
    }
    // Equal failures would count as equal answers.
    for (const [i, side] of sides.entries()) for (const [tool, said] of Object.entries(answers[i])) console.log(`     ${side.kind} ${tool}: ${JSON.stringify(said).slice(0, 120)}`)
    for (const tool of new Set(answers.flatMap(Object.keys))) judge(`tool ${tool}`, answers[0][tool], answers[1][tool])
    sides.forEach((side) => side.events.splice(0))
  },
]
// The JSON sits inside the texts of a JSON answer: unescaped as often as it was escaped.
function answered(text) {
  for (let i = 0; i < 4; i++, text = text.replaceAll('\\"', '"').replaceAll('\\\\', '\\')) {
    for (let end = text.indexOf('}'); end > 0 && end < 100_000; end = text.indexOf('}', end + 1)) try { return JSON.parse(text.slice(0, end + 1)) } catch {}
  }
}

export const parts = { reads, errors, writes, agents, stopped }
