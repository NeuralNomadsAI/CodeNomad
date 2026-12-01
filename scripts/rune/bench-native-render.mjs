// Compare distribution binaries against the same private loopback transcript and GPU workload.
// CPU timings end at submission; paced intervals include trace/readback overhead, not desktop presentation.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {createReadStream} from 'node:fs'
import {copyFile, mkdtemp, mkdir, readFile, writeFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import path from 'node:path'
import {createInterface} from 'node:readline'
import {parseArgs} from 'node:util'
import {FixtureStore} from '../../packages/rune-app/fixtures/fixture-store.mjs'
import {privateEnvironment} from '../../packages/rune-app/fixtures/private-profile.mjs'
import {spawnFixtureChild, stopFixtureChild} from '../native-fixture-guards.mjs'
import {resolveLocalExecutable} from '../native-fixture-http.mjs'

const {values: {out, rounds, adapter}, positionals} = parseArgs({
  allowPositionals: true,
  options: {out: {type: 'string'}, rounds: {type: 'string', default: '6'}, adapter: {type: 'string'}},
})
const count = Number(rounds)
assert(out && adapter?.trim() && positionals.length >= 2 && Number.isInteger(count) && count > 0,
  'Usage: node scripts/rune/bench-native-render.mjs --out DIR --adapter NAME [--rounds N] BASELINE.exe CANDIDATE.exe [...]')
await mkdir(out, {recursive: true})
const root = await mkdtemp(path.resolve(out, 'rune-render-'))
const binaries = await Promise.all(positionals.map(async (file, i) => {
  const binary = resolveLocalExecutable(file, 'Rune distribution binary')
  // Give every executable the same DLL lookup directory.
  const staged = path.join(root, `rune-${i}${path.extname(binary)}`)
  await copyFile(binary, staged)
  const hash = createHash('sha256')
  for await (const chunk of createReadStream(staged)) hash.update(chunk)
  return {binary, staged, sha256: hash.digest('hex')}
}))
const store = new FixtureStore()
for (const [i, row] of store.rows.entries()) {
  const code = Array.from({length: 16}, (_, j) => `    result += value.chars().skip(${j}).count();`)
  row.content[0].text = [
    `## Transcript ${i}`, '', `Multilingual shaping: été · 日本語 · עברית · ภาษาไทย · 🦀. **Bold** and \`inline code\`.`, '',
    '```rust', `fn transcript_${i}(value: &str) -> usize {`, '    let mut result = 0;',
    ...code, '    result', '}', '```',
    '', '> A quoted paragraph with a **formatted** word.',
  ].join('\n')
}
const workspace = 'rune-render-bench'
const session = 'ses_rune_render_bench'
const directory = root
const history = `/api/workspaces/${workspace}/session-history/window`
let servedHistoryAt
const server = createServer(async (req, res) => {
  const url = new URL(req.url, 'http://127.0.0.1')
  const reply = (value, status = 200) => res.writeHead(status, {'content-type': 'application/json'}).end(JSON.stringify(value))
  if (req.method === 'GET' && url.pathname === '/api/meta') return reply({apiContract: 1, serverId: workspace})
  if (req.method === 'GET' && url.pathname === '/api/storage/config/ui') return reply({settings: {locale: 'en'}})
  if (req.method === 'GET' && url.pathname === '/api/storage/state/ui') return reply({})
  if (req.method === 'GET' && url.pathname === `/workspaces/${workspace}/instance/api/session/${session}`) {
    return reply({data: {id: session, location: {directory}, time: {created: 1}}})
  }
  if (req.method === 'GET' && url.pathname === '/api/events') {
    res.writeHead(200, {'content-type': 'text/event-stream'})
    res.write('event: codenomad.client.ping\ndata: {"ts":1}\n\n')
    return
  }
  if (req.method === 'POST' && url.pathname === '/api/client-connections/pong') return res.writeHead(204).end()
  if (req.method === 'GET' && url.pathname === `/api/workspaces/${workspace}/sessions/${session}/permission-receipts`) {
    return reply({receipts: [], next: null})
  }
  if (req.method === 'POST' && url.pathname === history) {
    let raw = ''
    for await (const chunk of req) {
      raw += chunk
      if (raw.length > 4096) return reply({}, 413)
    }
    try {
      const request = JSON.parse(raw)
      assert.equal(request.sessionID, session)
      reply(store.window(request.target))
      if (request.target.kind === 'latest') servedHistoryAt ??= performance.now()
    } catch { reply({}, 400) }
    return
  }
  reply({}, 404)
})
const script = path.join(root, 'input.json')
const scrollFrames = 120
const scrollStart = 60
const frames = 190
const events = Array.from({length: frames}, (_, i) => {
  const t = i / 60
  const mark = {t, type: 'mark', name: `tick-${i}`}
  const scrollTick = i - scrollStart
  return scrollTick >= 0 && scrollTick < scrollFrames
    ? [mark, {t, type: 'wheel', key: 'history', dx: 0, dy: scrollTick < 80 ? 72 : -72}]
    : [mark]
}).flat()
await writeFile(script, JSON.stringify({events}))
const percentile = (samples, rank) => [...samples].sort((a, b) => a - b)[Math.ceil(samples.length * rank) - 1]

async function observe(binary, args, cwd, env) {
  const started = performance.now()
  const child = spawnFixtureChild(binary, args, {cwd, env, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe']})
  const done = new Promise(resolve => {
    child.once('close', code => resolve({code}))
    child.once('error', error => resolve({error}))
  })
  const marks = new Map()
  let firstPixels, firstPixelsFromSpawnMs, stdout = '', stderr = ''
  const lines = createInterface({input: child.stdout})
  lines.on('line', line => {
    const now = performance.now()
    stdout += line + '\n'
    if (line.startsWith('rune-first-pixels ')) {
      firstPixels = line.slice('rune-first-pixels '.length)
      firstPixelsFromSpawnMs = now - started
    }
    const mark = line.match(/^rune-mark tick-(\d+) /)
    if (mark) marks.set(Number(mark[1]), now)
  })
  child.stderr.setEncoding('utf8').on('data', chunk => {stderr = (stderr + chunk).slice(-65536)})
  let timer
  try {
    const timeout = new Promise((_, reject) => {
      timer = setTimeout(() => reject(Error('Rune offscreen benchmark timed out')), 45_000)
    })
    const {code, error} = await Promise.race([done, timeout])
    if (error) throw error
    assert.equal(code, 0, stderr + stdout.slice(-3000))
    return {firstPixels: JSON.parse(firstPixels ?? 'null'), firstPixelsFromSpawnMs, marks, stdout, stderr}
  } finally {
    clearTimeout(timer)
    lines.close()
    await stopFixtureChild(child, done)
  }
}

async function trial(binary, name) {
  const run = path.join(root, name)
  await mkdir(run)
  const env = await privateEnvironment(run)
  Object.assign(env, {
    RUNE_BACKEND: `http://127.0.0.1:${server.address().port}/`,
    RUNE_WORKSPACE: workspace, RUNE_SESSION: session,
    RUNE_BOOTSTRAP_TOKEN: '', RUNE_LOCALE: 'en', RUNE_GPU_LOG: '1', CODENOMAD_PROFILE: 'trial-rune-render-bench',
    WGPU_ADAPTER_NAME: adapter,
  })
  const tree = path.join(run, 'tree.json')
  const snap = path.join(run, 'frame.png')
  const trace = path.join(run, 'frames.jsonl')
  const strip = path.join(run, 'strip.png')
  servedHistoryAt = undefined
  const {stdout, stderr, firstPixels, firstPixelsFromSpawnMs, marks} = await observe(binary,
    ['--realtime', '--first-pixels', '--snap', snap, '--at', '0.9', '--tree', tree, '--tree-at', '3.15', '--trace', trace,
      '--strip', strip, '--crop', '0,0,1,1',
      '--script', script, '--size', '960x760', '--scale', '1', '--theme', 'dark', '--frames', `${frames}`],
    run, env)
  await writeFile(path.join(run, 'rune.log'), stdout + stderr)
  const adapters = [...stderr.matchAll(/^rune: GPU ("[^"]+" \([^)]+\)): (.+)$/gm)]
  assert(adapters.length > 0 && adapters.every(([, info, reason]) =>
    info.toLowerCase().includes(adapter.toLowerCase()) && /\b(?:IntegratedGpu|DiscreteGpu)\b/.test(info)
      && reason.includes('WGPU_ADAPTER_NAME')), 'Expected the pinned hardware GPU for every adapter pick')
  const gpu = adapters[0][1]
  assert.equal(firstPixels?.pixel_bytes, 960 * 760 * 4, 'Rune must read back the first rendered GPU frame')
  assert(Number.isFinite(servedHistoryAt), 'Rune must load transcript through the loopback API')
  const end = JSON.parse(await readFile(path.join(run, 'tree.0.json'), 'utf8'))
  const before = JSON.parse(await readFile(tree, 'utf8'))
  function scroll(node) {
    if (node.key === 'history') return node.scroll
    for (const child of node.children ?? []) {
      const position = scroll(child)
      if (position) return position
    }
  }
  const startScroll = scroll(before.accessibility)
  const endScroll = scroll(end.accessibility)
  assert(startScroll && endScroll && startScroll[2] > 0, 'Transcript viewport must be laid out')
  const rows = t => t.elements.filter(el => /^message-\d+$/.test(el.key ?? '')).map(el => el.key)
  assert(rows(before).includes('message-09999') && Math.abs(startScroll[1] - startScroll[2]) < 1,
    'Latest transcript must load before scroll')
  assert(startScroll[1] - endScroll[1] > 500, 'Wheel must move the scrollbar')
  assert.notDeepEqual(rows(end), rows(before), 'Sustained wheel must move through transcript rows')
  function hasVisibleCode(tree) {
    const [x, y, w, h] = tree.elements.find(el => el.key === 'history').rect
    return tree.elements.some(el => {
      if (!el.text?.includes('result += value.chars().skip(15)') || !el.rect || !el.textStyle?.lineHeight) return false
      const [left, top, width] = el.rect
      const line = el.textStyle.lineHeight
      return left < x + w && left + width > x && el.text.split('\n').some((text, i) =>
        text.includes('result += value.chars().skip(') && top + i * line >= y && top + (i + 1) * line <= y + h)
    })
  }
  assert(hasVisibleCode(before) && hasVisibleCode(end), 'Long code must render in the viewport before and after scroll')
  const png = await readFile(snap)
  assert(png.length > 10_000 && png.readUInt32BE(16) === 960 && png.readUInt32BE(20) === 760,
    'Expected a non-empty full-size GPU capture of the transcript')
  const traceFrames = (await readFile(trace, 'utf8')).trimEnd().split('\n').map(line => JSON.parse(line))
    .filter(frame => Number.isFinite(frame.quality?.cpu_ms))
  assert.equal(traceFrames.length, frames, 'Missing Rune frame samples')
  const codeCards = new Set()
  const firstTranscript = traceFrames.findIndex(frame => {
    for (const element of frame.m ?? []) {
      if (element.role === 'code' && element.nm?.includes('/rows/message-')) codeCards.add(element.id)
    }
    return frame.e?.some(([id, x, y, w, h, opacity, , , vx = x, vy = y, vw = w, vh = h]) =>
      codeCards.has(id) && opacity > 0 && vw > 0 && vh >= 20 && vx < 960 && vy < 760 && vx + vw > 0 && vy + vh > 0)
  })
  assert(firstTranscript >= 0 && firstTranscript < 54, 'Trace must include a visible code layout before the capture')
  assert.equal(marks.size, frames, 'Missing real-time frame markers')
  const historyToCodeCardTickMs = marks.get(firstTranscript + 1) - servedHistoryAt
  assert(historyToCodeCardTickMs > 0, 'Transcript must render after the history response')
  const scrollTimes = traceFrames.slice(scrollStart, scrollStart + scrollFrames).map(frame => frame.quality.cpu_ms)
  assert.equal(scrollTimes.length, scrollFrames, 'Missing Rune scroll frame samples')
  const frameBudget = 1000 / 60
  const intervals = Array.from({length: scrollFrames}, (_, i) => marks.get(scrollStart + i + 1) - marks.get(scrollStart + i))
  assert(intervals.every(elapsed => elapsed >= 0), 'Unordered real-time scroll markers')
  return {
    gpu, firstPixels, firstPixelsFromSpawnMs,
    historyToCodeCardTickMs, transcriptFrameMs: traceFrames[firstTranscript].quality.cpu_ms,
    scrollP50Ms: percentile(scrollTimes, 0.50), scrollP95Ms: percentile(scrollTimes, 0.95),
    scrollP99Ms: percentile(scrollTimes, 0.99), scrollFramesOverBudget: scrollTimes.filter(ms => ms > frameBudget).length,
    pacedP95Ms: percentile(intervals, 0.95), pacedP99Ms: percentile(intervals, 0.99),
    pacedLongIntervals: intervals.filter(ms => ms >= 1.5 * frameBudget).length,
    scrollPixels: startScroll[1] - endScroll[1],
  }
}

await new Promise((resolve, reject) => server.once('error', reject).listen(0, '127.0.0.1', resolve))
try {
  const warmup = await trial(binaries[0].staged, 'warmup-0')
  for (let i = 1; i < binaries.length; i++) {
    assert.equal((await trial(binaries[i].staged, `warmup-${i}`)).gpu, warmup.gpu)
  }
  for (let round = 0; round < count; round++) {
    const order = binaries.map((_, i) => (i + Math.floor(round / 2)) % binaries.length)
    if (round % 2) order.reverse()
    let distance
    for (const i of order) {
      const {staged, binary, sha256} = binaries[i]
      const result = await trial(staged, `round-${round + 1}-${i}`)
      assert.equal(result.gpu, warmup.gpu, 'GPU adapter changed during comparison')
      distance ??= result.scrollPixels
      assert(Math.abs(result.scrollPixels - distance) < 1, 'The same input must scroll the same distance')
      console.log(JSON.stringify({round: round + 1, variant: i, binary, sha256, ...result}))
    }
  }
} finally {
  server.closeAllConnections()
  server.close()
}
