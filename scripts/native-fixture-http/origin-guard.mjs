import assert from 'node:assert/strict'
import {createServer,request as httpRequest} from 'node:http'
import net from 'node:net'
import {
  attestPeerWithRetry,
  createClientPidGate,
  probeProcessIdentity,
  verifyLoopbackConnectionPeer,
  verifyLoopbackListenerOwner,
} from '../native-fixture-process.mjs'
import {assertTargetIncarnation,createAttestedHttpAgent} from './attested-transport.mjs'
import {maskSetCookieHeaders,parseCookiePairs,substitutePlaceholderCookies} from './redaction.mjs'

export async function originGuardProxy(localOrigin,targetPid,options={}){
  const {requireClientAttestation=false,allowDescendants=false,allowedClientPids=[],injectCookie,targetStartId:initialStartId=null,probeIdentity=probeProcessIdentity}=options
  if(!Number.isSafeInteger(targetPid)||targetPid<=0)throw Error('Attested origin guard target PID required')
  const base=new URL(localOrigin)
  assert(['http:','https:'].includes(base.protocol)&&base.hostname==='127.0.0.1'&&base.port,'Expected a loopback HTTP(S) origin for originGuardProxy')
  const isHttps=base.protocol==='https:'
  const targetPort=Number(base.port)
  let currentTargetPid=targetPid
  let currentTargetStartId=initialStartId??await assertTargetIncarnation(targetPid,null,probeIdentity)
  let generation=0
  let closed=false
  let closePromise=null
  let agent=isHttps?null:createAttestedHttpAgent(targetPort,currentTargetPid,{targetStartId:currentTargetStartId,probeIdentity})
  const injectCookieMap=parseCookiePairs(injectCookie)
  let proxyPort=0
  const clientGate=createClientPidGate(()=>proxyPort,verifyLoopbackConnectionPeer,{allowDescendants})
  for(const clientPid of allowedClientPids)clientGate.allow(clientPid)
  const detachedSockets=new Set()
  const tunnelSockets=new Set()
  const rejectDetached=(_req,socket)=>{
    detachedSockets.add(socket)
    socket.once('close',()=>detachedSockets.delete(socket))
    socket.once('error',()=>{})
    socket.end('HTTP/1.1 403 Forbidden\r\n\r\n',()=>{try{socket.destroy()}catch{}})
  }
  const server=createServer(async(req,res)=>{
    if(isHttps){res.writeHead(403);res.end('HTTPS origin requires CONNECT tunnel');return}
    let target
    try{target=new URL(req.url,localOrigin)}catch{res.writeHead(403);res.end();return}
    if(target.origin!==localOrigin){res.writeHead(403);res.end('Foreign browser origin forbidden');return}
    const reqGen=generation
    if(requireClientAttestation){
      req.pause()
      const ok=await clientGate.verify(req.socket)
      if(res.destroyed||req.socket.destroyed)return
      if(!ok){req.resume();res.writeHead(403,{connection:'close'});res.end('Attested browser client PID required');return}
    }
    if(closed||reqGen!==generation||!agent){
      if(!res.headersSent)res.writeHead(502)
      res.end('Target rotated during request admission')
      return
    }
    const reqAgent=agent
    const headers={...req.headers}
    delete headers['proxy-connection']
    if(injectCookieMap.size&&typeof headers.cookie==='string'){
      headers.cookie=substitutePlaceholderCookies(headers.cookie,injectCookieMap)
    }
    const upstream=httpRequest(target,{agent:reqAgent,method:req.method,headers:{...headers,host:target.host}},response=>{
      const location=response.headers.location
      if(response.statusCode>=300&&response.statusCode<400&&location){
        let redirected
        try{redirected=new URL(location,target)}catch{}
        if(!redirected||redirected.origin!==localOrigin){
          response.resume()
          res.writeHead(403);res.end('Cross-origin browser redirect forbidden')
          return
        }
      }
      const outHeaders={...response.headers}
      if(injectCookieMap.size&&outHeaders['set-cookie']){
        outHeaders['set-cookie']=maskSetCookieHeaders(outHeaders['set-cookie'],injectCookieMap)
      }
      res.writeHead(response.statusCode,outHeaders)
      response.on('close',()=>{if(!response.complete)res.destroy()})
      response.on('error',()=>res.destroy())
      response.pipe(res)
    })
    upstream.on('error',()=>{if(!res.headersSent)res.writeHead(502);res.end()})
    req.on('aborted',()=>upstream.destroy())
    res.on('close',()=>upstream.destroy())
    if(req.readableEnded)upstream.end()
    else req.pipe(upstream)
  })
  server.on('connect',(req,socket,head)=>{
    if(!isHttps||req.url!==`127.0.0.1:${targetPort}`){
      rejectDetached(req,socket)
      return
    }
    let upstream
    let tunneled=false
    const teardown=(status)=>{
      if(status&&!tunneled&&!socket.destroyed){
        socket.end(`HTTP/1.1 ${status}\r\n\r\n`,()=>{try{socket.destroy()}catch{}})
      }else{
        try{socket.destroy()}catch{}
      }
      try{upstream?.destroy()}catch{}
    }
    tunnelSockets.add(socket)
    socket.once('close',()=>{tunnelSockets.delete(socket);try{upstream?.destroy()}catch{}})
    socket.once('error',()=>teardown())
    if(closed){teardown('503 Service Unavailable');return}
    socket.pause()
    const pid=currentTargetPid
    const expectedStartId=currentTargetStartId
    const reqGen=generation
    const gate=requireClientAttestation?clientGate.verify(socket):Promise.resolve(true)
    const listenerCheck=verifyLoopbackListenerOwner(targetPort,pid,undefined,{coalesce:true}).then(()=>true,()=>false)
    Promise.all([gate.catch(()=>false),listenerCheck]).then(([allowed,listenerOk])=>{
      if(!allowed||closed||socket.destroyed){teardown('403 Forbidden');return}
      if(!listenerOk||reqGen!==generation||pid!==currentTargetPid){teardown('502 Bad Gateway');return}
      upstream=net.createConnection({host:'127.0.0.1',port:targetPort})
      tunnelSockets.add(upstream)
      upstream.once('close',()=>{tunnelSockets.delete(upstream);try{socket.destroy()}catch{}})
      upstream.once('error',()=>teardown('502 Bad Gateway'))
      upstream.once('connect',()=>{
        if(closed||socket.destroyed||upstream.destroyed||!upstream.localPort||reqGen!==generation||pid!==currentTargetPid){
          teardown('502 Bad Gateway');return
        }
        attestPeerWithRetry(upstream.localPort,targetPort,pid,verifyLoopbackConnectionPeer,()=>closed||socket.destroyed||upstream.destroyed||reqGen!==generation||pid!==currentTargetPid)
          .then(()=>assertTargetIncarnation(pid,expectedStartId,probeIdentity))
          .then(()=>{
            if(closed||socket.destroyed||upstream.destroyed||reqGen!==generation||pid!==currentTargetPid){teardown('502 Bad Gateway');return}
            tunneled=true
            socket.write('HTTP/1.1 200 Connection Established\r\n\r\n')
            if(head?.length)upstream.write(head)
            socket.pipe(upstream)
            upstream.pipe(socket)
            socket.resume()
          })
          .catch(()=>teardown('502 Bad Gateway'))
      })
    }).catch(()=>teardown('502 Bad Gateway'))
  })
  server.on('upgrade',rejectDetached)
  await new Promise((resolve,reject)=>{server.once('error',reject);server.listen(0,'127.0.0.1',resolve)})
  proxyPort=server.address().port
  return {
    port:proxyPort,
    allowClientPid:clientGate.allow,
    substituteCookies:header=>substitutePlaceholderCookies(header,injectCookieMap),
    maskSetCookies:setCookie=>maskSetCookieHeaders(setCookie,injectCookieMap),
    setTargetPid(nextPid,nextStartId=null){
      assert(Number.isSafeInteger(nextPid)&&nextPid>0,'Attested origin guard target PID required')
      generation++
      currentTargetPid=nextPid
      currentTargetStartId=nextStartId
      for(const socket of [...tunnelSockets]){try{socket.destroy()}catch{}}
      tunnelSockets.clear()
      if(!isHttps){
        agent?.destroy()
        agent=createAttestedHttpAgent(targetPort,currentTargetPid,{targetStartId:currentTargetStartId,probeIdentity})
      }
    },
    close:()=>{
      if(closePromise)return closePromise
      closed=true
      clientGate.close()
      for(const socket of [...detachedSockets,...tunnelSockets]){try{socket.destroy()}catch{}}
      detachedSockets.clear()
      tunnelSockets.clear()
      agent?.destroy()
      server.closeAllConnections()
      closePromise=new Promise((resolve,reject)=>server.close(err=>{
        if(err&&err.code!=='ERR_SERVER_NOT_RUNNING')reject(err)
        else resolve()
      }))
      return closePromise
    },
  }
}
