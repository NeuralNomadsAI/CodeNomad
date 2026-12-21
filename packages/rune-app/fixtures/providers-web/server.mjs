import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {readFile} from 'node:fs/promises'
import {createServer} from 'node:http'
import path from 'node:path'
import {
  base,
  configFile,
  configOther,
  configPath,
  date,
  day,
  deviceId,
  directory,
  directOrigin,
  fixtureEnvSecret,
  fixtureSearchKey,
  project,
  proof,
  releasePage,
  searchConnect,
  serverId,
  snapshot,
  usageRoute,
} from './context.mjs'
import {handleUiConfigRoute} from './ui-config.mjs'

const mime = {
  '.html':'text/html',
  '.js':'text/javascript',
  '.wasm':'application/wasm',
  '.css':'text/css',
  '.json':'application/json',
  '.woff2':'font/woff2',
  '.png':'image/png',
}

async function readJson(req) {
  let body = ''
  for await (const chunk of req) body += chunk
  return JSON.parse(body)
}

export function createFixtureServer(ctx) {
  return createServer(async (req,res) => {
    const url = new URL(req.url,'http://localhost')
    const p = url.pathname
    const json = value => res.writeHead(200,{'content-type':'application/json'}).end(JSON.stringify(value))
    try {
      if (p === '/api/meta') {
        const meta = {apiContract:1,serverId,
          capabilities:['integrations','settings-atomic-patches','device-tabs',...(ctx.configFiles?['config-files']:[]),...(ctx.stats?['service-usage']:[])],localRequest:ctx.local,
          ...(ctx.websearchKey && {serversUsable:true,secretEntryAllowed:ctx.secretEntryAllowed})}
        if (!ctx.about) return json(meta)
        ctx.infoReads++
        return json({...meta,updateFeed:ctx.updateFeed,serverVersion:'9.0.1',ui:{version:'9.0.2',source:'fixture'},
          listeningMode:'all',host:'192.0.2.10',localUrl:'http://127.0.0.1:3456',
          remoteUrl:'https://192.0.2.10:3457',workspaceRoot:directory,system:{platform:'win32',arch:'x64'},
          addresses:[{ip:'192.0.2.10',family:'ipv4',scope:'internal',remoteUrl:'https://192.0.2.10:3457'},
            {ip:'192.0.2.11',family:'ipv4',scope:'internal',remoteUrl:'https://192.0.2.11:3457'}],
          update:ctx.updateFeed!=='preview'?null:ctx.invalidOffer?
            {version:'9.2.0-dev',tag:'v9.2.0-dev',channel:'preview',rune:true,url:'https://example.test/release'}:
            {version:'9.1.0-dev',tag:'v9.1.0-dev',channel:'preview',rune:true,url:releasePage}})
      }
      if (p.startsWith(configPath)) {
        assert(ctx.configFiles)
        if (p === configPath) return json([
          {id:'opencode-global-config-jsonc',label:'OpenCode Global Config (JSONC)',path:'~/.config/opencode/opencode.jsonc',language:'jsonc'},
          {id:'opencode-global-config',label:'OpenCode Global Config',path:'~/.config/opencode/opencode.json',language:'json'},
        ])
        if (p === configFile && req.method === 'PUT') {
          const {contents,expectedVersion} = await readJson(req)
          if (expectedVersion !== ctx.configVersion) return res.writeHead(409).end()
          ctx.configWrites++
          ctx.configContent = contents
          ctx.configVersion = 'b'.repeat(64)
          return res.writeHead(204,{etag:`"${ctx.configVersion}"`}).end()
        }
        if (p === configFile) {
          ctx.configReads++
          const contentHash = createHash('sha256').update(ctx.configContent).digest('hex')
          return json({id:'opencode-global-config-jsonc',contents:ctx.configContent,exists:true,version:ctx.configVersion,path:'~/.config/opencode/opencode.jsonc',contentHash})
        }
        if (p === configOther) return json({id:'opencode-global-config',contents:'',exists:false,version:'0'.repeat(64),path:'~/.config/opencode/opencode.json'})
      }
      if (p === '/api/opencode/update') {
        ctx.opencodeRequests.push(`${req.method}${url.search}`)
        if (ctx.about) {
          assert.equal(req.method,'GET')
          return json({state:'ready',serviceState:'ready',currentVersion:'2.3.2',daemonVersion:'2.3.1'})
        }
        assert(ctx.local,'The remote pane must not try to read or mutate OpenCode')
        if (req.method === 'POST') {
          assert.deepEqual(await readJson(req),{})
          await ctx.installReady
          ctx.installed = true
          return json({success:true,version:'2.3.2'})
        }
        assert.equal(req.method,'GET')
        return json({state:'ready',serviceState:'ready',currentVersion:ctx.installed?'2.3.2':'2.3.0',
          latestVersion:'2.3.2',updateAvailable:!ctx.installed,canUpgrade:!ctx.installed,installationSource:'managed',binaryPath:'/fixture/opencode'})
      }
      if (p === '/api/opencode/login-start') {
        assert(ctx.local,'The remote pane must not read or mutate login-start')
        if (req.method === 'POST') {
          const change = await readJson(req)
          ctx.loginStartWrites.push(change)
          ctx.loginStartState = change.enabled ? 'on' : 'off'
        }
        return json({state:ctx.loginStartState})
      }
      if (p === '/api/opencode/logs') {
        assert(ctx.local,'The remote pane must not read OpenCode logs')
        ctx.opencodeLogsReads++
        return json({path:'/fixture/opencode.log',text:'fixture opencode log line\n',truncated:false})
      }
      if (p === '/api/storage/binaries/validate') {
        assert(ctx.local,'The remote pane must not validate OpenCode binaries')
        return json({valid:true,version:'2.3.2'})
      }
      if (p === '/api/auth/status') return json({authenticated:true})
      if (ctx.stats && p.startsWith(usageRoute)) {
        assert.equal(req.method,'GET')
        if (p === `${usageRoute}/owner`) return json(proof)
        assert.equal(url.searchParams.get('timezone'),'Europe/Paris')
        if (p === `${usageRoute}/cache`) {
          const days = Number(url.searchParams.get('days') ?? ctx.selectedPeriod)
          const id = days === 90 ? 'other-window' : days === 7 ? 'cached' : undefined
          return json({days,...proof,...(id && {snapshot:snapshot(1_800_000_000_000,days,id)})})
        }
        assert.equal(p,usageRoute)
        const query = url.searchParams
        const to = Number(query.get('to')), days = (to-Number(query.get('from')))/day
        const restore = query.get('restorePeriod') === 'true'
        assert([7,30,90,365].includes(days))
        const index = ctx.aggregates.push({days,restore}) - 1
        if (index === 0) return ctx.statsRead = () => json(snapshot(to,7,'fresh'))
        if (index === 2) return res.writeHead(503).end()
        if (index === 4) {
          res.on('close',()=>ctx.closeHeld(!res.writableEnded))
          ctx.startHeld()
          return
        }
        if (!restore) ctx.selectedPeriod = days
        return json(snapshot(to,restore ? ctx.selectedPeriod : days,index === 1 ? 'updated' : undefined))
      }
      if (p.startsWith('/api/remote-control/')) {
        assert(ctx.remoteAccess && ctx.local)
        ctx.remoteRequests.push(`${req.method} ${p.slice('/api/remote-control/'.length)}`)
        if (p === '/api/remote-control/status') {
          return json({manageable:true,enabled:false,state:'stopped',directOrigins:ctx.noDeviceRegistry?[]:[directOrigin]})
        }
        if (p === '/api/remote-control/devices') {
          if (ctx.noDeviceRegistry) return res.writeHead(501).end()
          if (ctx.failDeviceRead) {
            ctx.failDeviceRead = false
            return res.writeHead(503).end()
          }
          return json({devices:ctx.deviceExists?[{id:deviceId,name:'Fixture Tablet',origin:directOrigin,lastSeenAt:date}]:[]})
        }
        if (p === '/api/remote-control/pairings') {
          assert.equal(req.method,'POST')
          assert.deepEqual(await readJson(req),{origin:directOrigin})
          if (ctx.losePair) {
            ctx.losePair = false
            res.writeHead(200,{'content-type':'application/json','content-length':'80'})
            res.write('{"url":')
            return setTimeout(()=>res.destroy(),50)
          }
          return json({url:`${directOrigin}/remote-pair#abcdefghijklmnopqrstuv`,expiresAt:new Date(Date.now()+240000).toISOString()})
        }
        assert.equal(p,`/api/remote-control/devices/${deviceId}`)
        assert.equal(req.method,'DELETE')
        ctx.deviceExists = false
        if (ctx.remoteReceipts) {
          ctx.failDeviceRead = true
          res.writeHead(200,{'content-type':'application/json','content-length':'80'})
          res.write('{')
          return setTimeout(()=>res.destroy(),50)
        }
        return res.writeHead(204).end()
      }
      if (p === '/api/workspaces' && req.method === 'GET') return json([project])
      if (p === '/api/workspaces' && req.method === 'POST') {
        const {path:requested,requestId} = await readJson(req)
        assert.equal(requested,directory)
        ctx.projectClaims.add(requestId)
        return json({...project,requestId})
      }
      if (p === `/api/workspaces/${project.id}/creation/release` && req.method === 'POST') {
        assert(ctx.projectClaims.delete((await readJson(req)).requestId),'Release must match a fixture project claim')
        return res.writeHead(204).end()
      }
      if (p === '/api/workspaces/catalogue' && req.method === 'DELETE') return res.writeHead(204).end()
      if (p === '/api/events') {
        const client = url.searchParams.get('clientId')
        if (ctx.detached) return res.writeHead(503).end()
        res.writeHead(200,{'content-type':'text/event-stream','cache-control':'no-cache'})
        res.write(': ready\n\n')
        ctx.streams.set(client,res)
        res.on('close',()=>{if(ctx.streams.get(client)===res) ctx.streams.delete(client)})
        return
      }
      if (p === '/api/storage/config/ui') return await handleUiConfigRoute(req, res, ctx, json, readJson)
      if (p === '/api/storage/state/ui') {
        await ctx.stateReady
        if (req.method === 'PATCH') {
          const patch = await readJson(req)
          ctx.stateWrites.push(patch)
          if (patch.recentFolders) ctx.recentFolders = patch.recentFolders
          if (patch.deviceTabs?.mobile?.rows) Object.assign(ctx.deviceTabs.mobile.rows,patch.deviceTabs.mobile.rows)
          if (patch.appearancePreferences) {
            ctx.appearancePreferences = {
              ...ctx.appearancePreferences,
              ...patch.appearancePreferences,
            }
          }
        }
        return json({appearancePreferences:ctx.appearancePreferences,recentFolders:ctx.recentFolders,...(!ctx.local && {deviceTabs:ctx.deviceTabs})})
      }
      if (p === '/api/memory/settings') {
        ctx.memoryRequests.push(req.method)
        if (req.method === 'PUT') {
          assert.deepEqual(await readJson(req),{enabled:true})
          ctx.memoryEnabled = true
        }
        return json({enabled:ctx.memoryEnabled})
      }
      if (p === '/api/memory' && req.method === 'POST') {
        const {operation,context} = await readJson(req)
        ctx.reviews.push({operation,context})
        if (operation.action === 'list') {
          assert.equal(context.workspaceId,'catalogue')
          return json({scopeKey:operation.scope === 'project' ? '0'.repeat(64) : 'global',observedAt:date,cleanupDirectory:directory,cleanupWritable:operation.scope==='global',
            entries:operation.scope === 'project' ? ctx.projectEntries : [ctx.personal]})
        }
        assert.deepEqual(context,{workspaceId:'catalogue',directory})
        assert.equal(operation.scope,'project')
        assert.equal(operation.id,ctx.entry.id)
        assert.equal(operation.revision,ctx.projectEntries[0].revision)
        if (operation.action === 'save') {
          assert.deepEqual(operation.content,{title:'Edited project memory',type:'fact',text:ctx.entry.text})
          ctx.projectEntries = [{...ctx.entry,...operation.content,revision:'b'.repeat(64)}]
          return json({id:ctx.entry.id,revision:ctx.projectEntries[0].revision,flagged:true})
        }
        assert.equal(operation.action,'delete')
        ctx.projectEntries = []
        return json({deleted:true})
      }
      if (p === '/api/storage/config/server') {
        if (ctx.configFiles) {
          if (req.method === 'PATCH') {
            const patch = await readJson(req)
            assert.deepEqual(patch,{environmentVariables:{CN_FIXTURE:fixtureEnvSecret},secureEnvVarsMask:{CN_FIXTURE:true}})
            ctx.environmentVariables = {...ctx.environmentVariables,...patch.environmentVariables}
            for (const [name,masked] of Object.entries(patch.secureEnvVarsMask ?? {})) {
              ctx.secureEnvVars = ctx.secureEnvVars.filter(k => k.toLowerCase() !== name.toLowerCase())
              if (masked) ctx.secureEnvVars.push(name)
            }
          }
          return json({environmentVariables:ctx.environmentVariables,secureEnvVars:ctx.secureEnvVars})
        }
        if (ctx.about) {
          if (req.method === 'PATCH') {
            const patch = await readJson(req)
            assert.deepEqual(patch,{updateFeed:ctx.failFeed?'stable':'preview'})
            ctx.feedWrites.push(patch)
            if (ctx.failFeed) return res.writeHead(503).end()
            ctx.updateFeed = patch.updateFeed
          }
          return json({updateFeed:ctx.updateFeed})
        }
        assert(ctx.local,'Only the local OpenCode pane reads server configuration')
        if (req.method === 'PATCH') {
          const change = await readJson(req)
          assert.deepEqual(change,{logLevel:'WARN'})
          ctx.logLevelWrites.push(change)
          ctx.logLevel = change.logLevel
        }
        return json({logLevel:ctx.logLevel})
      }
      if (p.startsWith('/api/storage/')) return json({})
      if (p === '/api/workspaces/catalogue/worktrees') return json({repository:'uninitialized',worktrees:[]})
      if (p === '/api/workspaces/catalogue/provider-accounts/example') {
        assert.equal(url.searchParams.get('directory'),directory)
        return json({supported:false,enabled:false,logins:{active:'account@example.test',secondary:'other@example.test'}})
      }
      if (p === `${base}session` && req.method === 'POST') {
        assert.deepEqual(await readJson(req),{title:'Tidy up',location:{directory}})
        ctx.cleanupSession = 'ses_fixture'
        ctx.cleanupCreates++
        return json({data:{id:ctx.cleanupSession,title:'Tidy up',location:{directory}}})
      }
      if (ctx.cleanupSession && p === `${base}session/${ctx.cleanupSession}/prompt`) {
        const prompt = await readJson(req)
        assert(prompt.id)
        assert.match(prompt.text,/Review and tidy only the global scope/)
        assert(!prompt.text.includes(ctx.personal.text))
        ctx.cleanupPrompts++
        ctx.promptIds.add(prompt.id)
        if (ctx.mismatchedReceipt) return json({data:{id:'msg_wrong_receipt',sessionID:ctx.cleanupSession}})
        if (ctx.loseHeaders && ctx.cleanupPrompts === 1) return res.destroy()
        // Deliver the response headers, then cut the receipt body. With no headers Chromium
        // can replay the HTTP request itself; this case checks the app's own recovery path.
        res.writeHead(200,{'content-type':'application/json','content-length':'80'})
        res.write('{"data":')
        return setTimeout(()=>res.destroy(),50)
      }
      if (ctx.cleanupSession && p === `${base}session/${ctx.cleanupSession}`) return json({data:{id:ctx.cleanupSession,title:'Tidy up',location:{directory},time:{}}})
      if (ctx.cleanupSession && p === `/api/workspaces/${project.id}/session-history/window` && req.method === 'POST') {
        assert.equal((await readJson(req)).sessionID,ctx.cleanupSession)
        return json({status:'window',messages:[],older:null,newer:null,resume:{kind:'latest'},latest:true})
      }
      if (p === `${base}session`) return json({data:[],cursor:{}})
      if (req.method === 'GET') {
        if (p === `${base}session/active`) return json({paginated:true,data:{}})
        if (ctx.cleanupSession && p === `/api/workspaces/${project.id}/sessions/${ctx.cleanupSession}/permission-receipts`) {
          return json({receipts:[],next:null})
        }
        if (p === `${base}form` || (ctx.cleanupSession && [
          `${base}command`, `${base}agent`,
          `${base}session/${ctx.cleanupSession}/inbox`,
          `${base}session/${ctx.cleanupSession}/permission`, `${base}session/${ctx.cleanupSession}/form`,
        ].includes(p))) return json({location:{directory},data:[]})
        if (p === '/api/speech/capabilities') return json({available:false,configured:false})
        if (!url.search && p === '/api/direct/threads') return json({threads:[]})
      }
      if (ctx.websearchKey && p === `/api/workspaces/${project.id}/websearch-settings`) {
        return json({location:{directory},effective:null,scopes:[
          {scope:'global',path:'/fixture/global.jsonc',selection:null},
          {scope:'project',path:`${directory}/opencode.jsonc`,selection:null},
        ]})
      }
      if (p === searchConnect && req.method === 'POST') {
        assert(ctx.secretEntryAllowed)
        assert.deepEqual(await readJson(req),{key:fixtureSearchKey})
        assert(!ctx.searchConnected,'Web Search credential must be submitted only once')
        ctx.searchConnected = true
        return res.writeHead(204).end()
      }
      if (p.startsWith(base) && ['integration','provider','model','websearch/provider'].includes(p.slice(base.length))) {
        ctx.reads.push(p)
        const data = {
          integration:[{id:'example',name:'Fixture Provider',connections:[{type:'credential',id:'active',label:ctx.account}]}],
          provider:[{id:'example',name:'Fixture Provider'}],
          model:[{id:'model',providerID:'example'}],
          'websearch/provider':ctx.websearchKey && ctx.searchOffered?[{id:'tavily',name:'Tavily'}]:[],
        }
        if (ctx.websearchKey && ctx.searchOffered) data.integration.push({id:'tavily',name:'Tavily',methods:[{type:'key'}],
          connections:ctx.searchConnected?[{type:'credential',id:'search-key',label:'Fixture search account'}]:[]})
        return json({location:{directory},data:data[p.slice(base.length)]})
      }
      if (ctx.files.has(p)) {
        const filename = p === '/' ? '/index.html' : p
        const bytes = await readFile(path.join(ctx.bundle, filename))
        return res.writeHead(200,{'content-type':mime[path.extname(filename)] ?? 'application/octet-stream'}).end(bytes)
      }
      ctx.unexpected.push(`${req.method} ${p}`)
      res.writeHead(404).end()
    } catch (error) {
      ctx.unexpected.push(String(error))
      res.writeHead(500).end()
    }
  })
}
