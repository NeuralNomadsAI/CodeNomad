import assert from 'node:assert/strict'
import {launchChromium} from '../../../scripts/rune/web-chromium.mjs'
import {bundleAssetPaths,routeGithubStars} from '../../../scripts/rune/web-workspace-policy.mjs'
import {createFixtureContext,parseFixtureFlags} from './providers-web/context.mjs'
import {createFixtureServer} from './providers-web/server.mjs'
import {createPageHelpers,setupPageHooks} from './providers-web/page-helpers.mjs'
import {checkProviders,checkVisibilityClose,checkWebsearchKey} from './providers-web/checks-providers.mjs'
import {checkConfigFiles,checkInfo,checkNotifications,checkShortcuts} from './providers-web/checks-settings-sections.mjs'
import {checkOpenCode,checkRemoteAccess,checkStats} from './providers-web/checks-runtime-sections.mjs'

const flags = parseFixtureFlags(process.argv)
const files = await bundleAssetPaths(flags.bundle)
const ctx = createFixtureContext(flags, files)
const server = createFixtureServer(ctx)

await new Promise(resolve => server.listen(0,'127.0.0.1',resolve))
const origin = `http://127.0.0.1:${server.address().port}`
let browser, page
try {
  browser = await launchChromium(process.env.CODENOMAD_BROWSER_PATH||undefined)
  page = await browser.newPage({viewport:{width:390,height:844},hasTouch:true,isMobile:true,
    ...(ctx.stats && {timezoneId:'Europe/Paris'})})
  await setupPageHooks(page, ctx)
  await routeGithubStars(page, origin)
  const ui = createPageHelpers(page)
  await page.goto(`${origin}/?locale=en`)
  await Promise.all([
    page.waitForResponse(response=>new URL(response.url()).pathname==='/api/storage/config/ui'),
    page.waitForRequest(request=>new URL(request.url()).pathname==='/api/storage/state/ui'),
    ui.click('Connect'),
  ])
  await page.getByRole('button',{name:'Connect',exact:true}).waitFor({state:'detached'})
  assert.equal(await page.getByRole('button',{name:ctx.recentProject,exact:true}).count(),0,'No app content while appearance state is pending')
  ctx.releaseState()
  await ui.click(ctx.recentProject)
  await ui.visible('Start a conversation')
  if (ctx.visibility) await checkVisibilityClose(page, ui, ctx)
  else if (ctx.websearchKey) await checkWebsearchKey(page, ui, ctx)
  else if (ctx.configFiles) await checkConfigFiles(page, ui, ctx)
  else if (ctx.about) await checkInfo(page, ui, ctx)
  else if (ctx.shortcuts) await checkShortcuts(page, ui, ctx)
  else if (ctx.stats) await checkStats(page, ui, ctx)
  else if (ctx.notifications) await checkNotifications(page, ui, ctx)
  else if (ctx.remoteAccess) await checkRemoteAccess(page, ui, ctx)
  else if (ctx.opencodeMode) await checkOpenCode(page, ui, ctx)
  else await checkProviders(page, ui, ctx)
} catch (error) {
  console.error(JSON.stringify({opencodeRequests:ctx.opencodeRequests,writes:ctx.writes,focus:await page?.evaluate(() => ({
    tag:document.activeElement?.tagName,
    name:document.activeElement?.getAttribute('aria-label'),
    descendant:document.getElementById(document.activeElement?.getAttribute('aria-activedescendant'))?.getAttribute('aria-label'),
  })),mirror:await page?.locator('body').innerText()}))
  throw error
} finally {
  ctx.releaseInstall()
  ctx.releaseState()
  await browser?.close()
  server.closeAllConnections()
  await new Promise(resolve=>server.close(resolve))
}
