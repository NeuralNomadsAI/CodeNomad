import assert from 'node:assert/strict'
import {lstat, readFile, realpath} from 'node:fs/promises'
import path from 'node:path'
import {parseArgs} from 'node:util'
import {
  privateWebFixture,
  bundleAssetPaths,
  createPrivateOutputDir,
  privateChromiumEnv,
  fulfillWorkspaceCreation as defaultFulfillWorkspaceCreation,
} from '../web-workspace-policy.mjs'
import {launchOwnedChromium} from '../web-chromium.mjs'
import {
  createAttestedFetch,
  maskSetCookieHeaders,
  parseCookiePairs,
  substitutePlaceholderCookies,
  verifyLoopbackListenerOwner,
  verifyPrivateFixtureServer,
} from '../../native-fixture-http.mjs'
import {mobileContext} from '../web-mobile.mjs'

export const insideRoot = (parent, value) => {
  const rel = path.relative(parent, value)
  return Boolean(rel) && rel !== '..' && !rel.startsWith(`..${path.sep}`) && !path.isAbsolute(rel)
}

export async function parseSmokeConfig(root) {
  const {values} = parseArgs({
    options: {
      url: {type: 'string'},
      out: {type: 'string', default: 'target/rune-web-smoke'},
      executable: {type: 'string'},
      locale: {type: 'string', default: 'fr'},
      'storage-state': {type: 'string'},
      'target-pid': {type: 'string'},
      'launcher-pid': {type: 'string'},
      profile: {type: 'string'},
      connected: {type: 'boolean'},
      workspace: {type: 'string'},
      project: {type: 'string'},
      mobile: {type: 'boolean'},
      'mobile-session-search': {type: 'boolean'},
      timeline: {type: 'boolean'},
      'touch-history': {type: 'boolean'},
      'history-search': {type: 'boolean'},
      'same-origin-pairing': {type: 'boolean'},
      missions: {type: 'boolean'},
      'git-images': {type: 'boolean'},
      'paste-only': {type: 'boolean'},
      'history-return-only': {type: 'boolean'},
      'more-actions-only': {type: 'boolean'},
    },
  })
  const url = new URL(values.url)
  assert(url.hostname === '127.0.0.1', 'Use an isolated 127.0.0.1 server URL')
  assert(!url.username && !url.password && ['http:', 'https:'].includes(url.protocol), 'Server URL must omit credentials')
  if (values.connected) {
    assert(values.workspace && values.project && values['storage-state'])
    url.searchParams.delete('scene')
  } else {
    url.searchParams.set('scene', values['paste-only'] ? 'synthetic-paste' : 'synthetic')
  }
  if (values.mobile) assert(values.connected && url.protocol === 'https:')
  const searchOnly = values['mobile-session-search']
  assert(!searchOnly || values.mobile)
  const historyReturnOnly = values['history-return-only']
  const moreActionsOnly = values['more-actions-only']
  const recallScene = historyReturnOnly || moreActionsOnly
  if (recallScene) assert(values.mobile)
  if (values['paste-only']) assert(!values.connected)
  if (values.missions) assert(values.connected && !values.mobile && url.protocol === 'http:')
  if (values['git-images']) assert(values.connected && !values.mobile && !values.missions && !values['history-search'])
  url.searchParams.set('locale', values.locale)
  const catalogueIndex = JSON.parse(await readFile(path.join(root, 'crates/rune-theme-codenomad/assets/catalogues.json'), 'utf8'))
  assert(catalogueIndex.locales.includes(values.locale), 'Select a supported locale from the generated catalogue')
  const messages = JSON.parse(await readFile(path.join(root, `crates/rune-theme-codenomad/assets/catalogues/${values.locale}.json`), 'utf8'))
  const out = path.resolve(root, values.out)
  const rootReal = await realpath(root)
  const targetReal = await realpath(path.join(rootReal, 'target'))
  assert(insideRoot(rootReal, targetReal), 'Target directory must stay inside canonical worktree')
  const palette = JSON.parse(await readFile(path.join(root, 'crates/rune-theme-codenomad/assets/theme.json'), 'utf8'))
  const assets = await bundleAssetPaths(
    path.resolve(root, process.env.RUNE_WEB_DIR ?? (values.connected ? 'target/rune-web-connected' : 'target/rune-web')),
  )
  if (values.mobile) assets.add('/remote-pair')
  return {
    values,
    url,
    searchOnly,
    historyReturnOnly,
    moreActionsOnly,
    recallScene,
    messages,
    out,
    rootReal,
    palette,
    assets,
  }
}

export async function initSmokeSession({root, rootReal, out, url, values}, runtime) {
  let realCookieHeader
  let realCookieMap = new Map()
  let browserStorageState
  let currentTargetPid = Number(values['target-pid'])
  assert(Number.isSafeInteger(currentTargetPid) && currentTargetPid > 0, 'Web smoke requires --target-pid <owned server PID>')
  const launcherPid = Number(values['launcher-pid'])
  assert(Number.isSafeInteger(launcherPid) && launcherPid > 0, 'Web smoke requires --launcher-pid <private launcher PID>')

  let browserProfile
  if (values.connected) {
    const privateScope = await privateWebFixture({
      root,
      project: values.project,
      storageState: values['storage-state'],
      out,
      origin: url.origin,
    })
    browserProfile = privateScope.profile
    runtime.outputRootReal = privateScope.profile
  } else {
    assert(values.profile, 'Synthetic web smoke requires --profile <private fixture profile>')
    const testsReal = await realpath(path.join(rootReal, 'target/rune-web-tests'))
    assert(insideRoot(rootReal, testsReal), 'Fixture test root must stay inside canonical worktree')
    browserProfile = await realpath(values.profile)
    assert(
      insideRoot(testsReal, browserProfile) && /^(?:trial|launcher)-/.test(path.basename(browserProfile)),
      'Synthetic profile must stay inside target/rune-web-tests',
    )
    const outParent = await realpath(path.dirname(out))
    const outLeaf = await lstat(out).catch(error => {
      if (error.code !== 'ENOENT') throw error
      return null
    })
    assert(
      (outParent === browserProfile || insideRoot(browserProfile, outParent)) &&
        (!outLeaf || (outLeaf.isDirectory() && !outLeaf.isSymbolicLink())),
      'Synthetic output must stay in the private fixture profile',
    )
    if (values['storage-state']) {
      const storageReal = await realpath(values['storage-state'])
      assert(insideRoot(browserProfile, storageReal), 'Synthetic storage state must come from this private fixture profile')
      const auth = JSON.parse(await readFile(storageReal, 'utf8'))
      const seenNames = new Set()
      assert(Array.isArray(auth.cookies) && auth.cookies.length > 0, 'Private 127.0.0.1 cookie state required')
      for (const c of auth.cookies) {
        assert(c.domain === '127.0.0.1' && (!c.path || c.path === '/'), 'Private 127.0.0.1 root-scoped cookie state only')
        assert(typeof c.name === 'string' && c.name.length > 0 && !seenNames.has(c.name), 'Ambiguous duplicate cookie name')
        seenNames.add(c.name)
      }
    }
    runtime.outputRootReal = browserProfile
  }

  await verifyLoopbackListenerOwner(Number(url.port), currentTargetPid)
  let currentTargetStartId = (
    await verifyPrivateFixtureServer({targetPid: currentTargetPid, launcherPid, profile: browserProfile, root})
  ).targetStartId
  await createPrivateOutputDir(out, runtime.outputRootReal)
  runtime.outputAuthorized = true

  if (values['storage-state']) {
    const rawStorage = JSON.parse(await readFile(values['storage-state'], 'utf8'))
    realCookieHeader = (rawStorage?.cookies ?? []).map(c => `${c.name}=${c.value}`).join('; ')
    realCookieMap = parseCookiePairs(realCookieHeader)
    if (url.protocol === 'http:') {
      browserStorageState = {
        ...rawStorage,
        cookies: (rawStorage?.cookies ?? []).map(c => ({...c, value: 'fixture-relay-placeholder'})),
      }
    } else {
      browserStorageState = rawStorage
    }
  }

  const caCert =
    url.protocol === 'https:'
      ? await readFile(path.join(browserProfile, 'identity.data/tls/ca-cert.pem')).catch(() => undefined)
      : undefined
  const chromiumEnv = await privateChromiumEnv(browserProfile)
  runtime.attestedFetch = createAttestedFetch(url.origin, Number(url.port), currentTargetPid, {
    ...(caCert ? {ca: caCert} : {allowSelfSigned: url.protocol === 'https:'}),
    targetStartId: currentTargetStartId,
  })
  runtime.ownedBrowser = await launchOwnedChromium({
    executablePath: values.executable,
    profile: browserProfile,
    env: chromiumEnv,
    origin: url.origin,
    targetPid: currentTargetPid,
    targetStartId: currentTargetStartId,
    ...(url.protocol === 'http:' && realCookieHeader ? {injectCookie: realCookieHeader} : {}),
  })
  runtime.browser = runtime.ownedBrowser.browser
  const imagePage = await runtime.browser.newPage()

  const attestedFetch = (...args) => runtime.attestedFetch(...args)

  const cookieHeaderFor = async context =>
    url.protocol === 'http:'
      ? realCookieHeader
      : (await context.cookies(url.origin)).map(c => `${c.name}=${c.value}`).join('; ')

  const fulfillWorkspaceCreation = async (route, policy, _context) => {
    if (!runtime.attestedFetch) return defaultFulfillWorkspaceCreation(route, policy)
    const req = route.request()
    const headers = {...(await req.allHeaders())}
    delete headers['host']
    delete headers['content-length']
    if (url.protocol === 'http:' && headers['cookie']) {
      headers['cookie'] = runtime.ownedBrowser
        ? runtime.ownedBrowser.substituteCookies(headers['cookie'])
        : realCookieMap.size
          ? substitutePlaceholderCookies(headers['cookie'], realCookieMap)
          : headers['cookie']
    }
    const res = await runtime.attestedFetch(req.url(), {
      method: req.method(),
      headers,
      body: req.postDataBuffer() ?? undefined,
      signal: AbortSignal.timeout(30000),
    })
    const bytes = Buffer.from(await res.arrayBuffer())
    assert(bytes.length <= 1048576, 'Workspace response exceeds fixture admission bound')
    if (res.ok) policy.admit(req.postDataJSON(), JSON.parse(bytes.toString('utf8')), req.url())
    const outHeaders = Object.fromEntries(res.headers.entries())
    const rawSetCookies = res.headers.getSetCookie?.() ?? (outHeaders['set-cookie'] ? [outHeaders['set-cookie']] : [])
    if (rawSetCookies.length) {
      outHeaders['set-cookie'] = (
        url.protocol === 'http:'
          ? runtime.ownedBrowser
            ? runtime.ownedBrowser.maskSetCookies(rawSetCookies)
            : realCookieMap.size
              ? maskSetCookieHeaders(rawSetCookies, realCookieMap)
              : rawSetCookies
          : rawSetCookies
      ).join('\n')
    }
    await route.fulfill({status: res.status, headers: outHeaders, body: bytes})
    return {status: res.status, admitted: res.ok}
  }

  const onRestart = async nextPid => {
    assert(Number.isSafeInteger(nextPid) && nextPid > 0, 'Restarted fixture must report owned server PID')
    await verifyLoopbackListenerOwner(Number(url.port), nextPid)
    const nextStartId = (
      await verifyPrivateFixtureServer({targetPid: nextPid, launcherPid, profile: browserProfile, root})
    ).targetStartId
    const previousFetch = runtime.attestedFetch
    currentTargetPid = nextPid
    currentTargetStartId = nextStartId
    runtime.attestedFetch = createAttestedFetch(url.origin, Number(url.port), currentTargetPid, {
      ...(caCert ? {ca: caCert} : {allowSelfSigned: url.protocol === 'https:'}),
      targetStartId: currentTargetStartId,
    })
    runtime.ownedBrowser?.setTargetPid(nextPid, currentTargetStartId)
    await previousFetch?.close().catch(() => {})
  }

  const attestedRequest = async (pathname, ctx, init = {}) => {
    const cookie = await cookieHeaderFor(ctx)
    const headers = {...init.headers, ...(cookie ? {cookie} : {})}
    return runtime.attestedFetch(new URL(pathname, url).href, {
      ...init,
      headers: Object.keys(headers).length ? headers : undefined,
      signal: AbortSignal.timeout(15000),
    })
  }
  const attestedGet = (pathname, ctx) => attestedRequest(pathname, ctx)
  const attestedPatch = (pathname, body, ctx) =>
    attestedRequest(pathname, ctx, {
      method: 'PATCH',
      headers: {'content-type': 'application/json'},
      body: JSON.stringify(body),
    })

  const android = mobileContext(runtime.browser)
  const sizes =
    values.missions || values['git-images']
      ? [['desktop', 1200, 900, false]]
      : values['touch-history']
        ? [['phone', 390, 844, true]]
        : values.mobile
          ? [
              ['phone', android.viewport.width, android.viewport.height, true],
              ['phone-dpr1-control', 390, 844, true],
            ]
          : [
              ['desktop', values.timeline || values['history-search'] ? 1400 : 960, 760, false],
              ['tablet', 768, 1024, true],
              ['phone', 390, 844, true],
            ]

  return {
    browser: runtime.browser,
    imagePage,
    browserStorageState,
    attestedFetch,
    cookieHeaderFor,
    fulfillWorkspaceCreation,
    onRestart,
    attestedGet,
    attestedPatch,
    android,
    sizes,
  }
}
