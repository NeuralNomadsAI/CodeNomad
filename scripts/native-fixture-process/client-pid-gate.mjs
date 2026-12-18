import {
  evictCachedIdentity,
  isPidInOwnedTree,
  pidAlive,
  probeProcessIdentity,
} from './identity.mjs'
import {
  resolveLoopbackPeerPid,
  verifyLoopbackConnectionPeer,
} from './loopback.mjs'

function isLoopbackIpv4Address(addr){
  return addr==='127.0.0.1'||addr==='::ffff:127.0.0.1'
}

export function createClientPidGate(getPort,verifyPeer=verifyLoopbackConnectionPeer,options={}){
  const {
    allowDescendants=false,
    probeIdentity=probeProcessIdentity,
    maxUnknownStrikes=process.platform==='linux'?5:3,
    maxUnknownMs=2500,
    sweepIntervalMs=500,
  }=options
  const allowedEntries=new Map()
  const pendingPids=new Set()
  const attestedSockets=new WeakMap()
  const inFlightVerify=new WeakMap()
  const descendantEntries=new Map()
  let sweepTimer=null,sweeping=false,sweepTick=0,entryGen=0,closed=false
  const isEntryLive=(pid,entry)=>Boolean(!closed&&entry&&allowedEntries.get(pid)===entry&&entry.tokens.size>0&&entry.startId&&pidAlive(pid))
  const hasTrackedSockets=()=>{
    for(const entry of allowedEntries.values()){if(entry.sockets.size>0)return true}
    return descendantEntries.size>0
  }
  const stopSweepIfIdle=()=>{
    if(sweepTimer&&!hasTrackedSockets()){clearInterval(sweepTimer);sweepTimer=null}
  }
  const destroyDescendantEntry=(peerPid,descEntry)=>{
    if(descendantEntries.get(peerPid)===descEntry)descendantEntries.delete(peerPid)
    for(const socket of [...descEntry.sockets]){try{socket.destroy()}catch{}}
    descEntry.sockets.clear()
    stopSweepIfIdle()
  }
  const destroyRootEntry=(rootPid,entry)=>{
    if(allowedEntries.get(rootPid)===entry)allowedEntries.delete(rootPid)
    for(const socket of [...entry.sockets]){try{socket.destroy()}catch{}}
    entry.sockets.clear()
    for(const [peerPid,descEntry] of [...descendantEntries.entries()]){
      if(descEntry.rootPid===rootPid&&descEntry.rootEntryId===entry.id){
        destroyDescendantEntry(peerPid,descEntry)
      }
    }
    stopSweepIfIdle()
  }
  const recordUnknown=(entry)=>{
    const now=Date.now()
    entry.unknownStrikes++
    if(entry.firstUnknownAt===null)entry.firstUnknownAt=now
    return entry.unknownStrikes>=maxUnknownStrikes||(now-entry.firstUnknownAt)>=maxUnknownMs
  }
  const ensureSweep=()=>{
    if(sweepTimer||!hasTrackedSockets()||sweepIntervalMs<=0)return
    sweepTimer=setInterval(()=>{
      if(sweeping||!hasTrackedSockets())return
      sweeping=true
      sweepTick++
      const refreshIdentity=process.platform==='linux'||probeIdentity!==probeProcessIdentity||(sweepTick%4===0)
      void (async()=>{
        try{
          for(const [rootPid,entry] of [...allowedEntries.entries()]){
            if(entry.sockets.size===0)continue
            if(!isEntryLive(rootPid,entry)){
              evictCachedIdentity(rootPid);destroyRootEntry(rootPid,entry);continue
            }
            if(refreshIdentity){
              const res=await probeIdentity(rootPid,{refresh:true}).catch(()=>({status:'unknown',identity:null}))
              if(allowedEntries.get(rootPid)!==entry)continue
              if(res.status==='dead'||(res.status==='ok'&&res.identity.startId!==entry.startId)){
                destroyRootEntry(rootPid,entry);continue
              }
              if(res.status==='unknown'){
                if(recordUnknown(entry)){destroyRootEntry(rootPid,entry);continue}
              }else{
                entry.unknownStrikes=0;entry.firstUnknownAt=null
              }
            }
          }
          for(const [peerPid,descEntry] of [...descendantEntries.entries()]){
            const rootEntry=allowedEntries.get(descEntry.rootPid)
            if(!rootEntry||rootEntry.id!==descEntry.rootEntryId||!isEntryLive(descEntry.rootPid,rootEntry)||!pidAlive(peerPid)){
              evictCachedIdentity(peerPid);destroyDescendantEntry(peerPid,descEntry);continue
            }
            if(refreshIdentity){
              const peerRes=await probeIdentity(peerPid,{refresh:true}).catch(()=>({status:'unknown',identity:null}))
              if(descendantEntries.get(peerPid)!==descEntry)continue
              if(peerRes.status==='dead'||(peerRes.status==='ok'&&peerRes.identity.startId!==descEntry.startId)){
                destroyDescendantEntry(peerPid,descEntry);continue
              }
              if(peerRes.status==='unknown'){
                if(recordUnknown(descEntry)){destroyDescendantEntry(peerPid,descEntry);continue}
              }else{
                descEntry.unknownStrikes=0;descEntry.firstUnknownAt=null
                if(sweepTick%4===0){
                  const stillDesc=await isPidInOwnedTree(peerPid,descEntry.rootPid,rootEntry.startId).catch(()=>null)
                  if(descendantEntries.get(peerPid)===descEntry&&stillDesc!==descEntry.startId){
                    destroyDescendantEntry(peerPid,descEntry)
                  }
                }
              }
            }
          }
        }finally{sweeping=false;stopSweepIfIdle()}
      })()
    },sweepIntervalMs)
    sweepTimer.unref?.()
  }
  const trackSocket=(rootPid,rootEntry,peerPid,startId,socket)=>{
    rootEntry.sockets.add(socket)
    let descEntry=null
    if(allowDescendants&&peerPid!==rootPid){
      descEntry=descendantEntries.get(peerPid)
      if(descEntry&&(descEntry.startId!==startId||descEntry.rootEntryId!==rootEntry.id)){
        destroyDescendantEntry(peerPid,descEntry)
        descEntry=null
      }
      if(!descEntry){
        descEntry={id:Symbol('desc'),rootPid,rootEntryId:rootEntry.id,startId,unknownStrikes:0,firstUnknownAt:null,sockets:new Set()}
        descendantEntries.set(peerPid,descEntry)
      }
      descEntry.sockets.add(socket)
    }
    ensureSweep()
    socket.once('close',()=>{
      rootEntry.sockets.delete(socket)
      if(descEntry){
        descEntry.sockets.delete(socket)
        if(descEntry.sockets.size===0&&descendantEntries.get(peerPid)===descEntry){
          descendantEntries.delete(peerPid)
        }
      }
      stopSweepIfIdle()
    })
    return descEntry
  }
  const allow=(pidOrPromise,exitPromise)=>{
    const token=Symbol('relay-client')
    const allowGeneration=++entryGen
    let revoked=false,resolvedPid=null,boundEntry=null,task=null
    const revoke=()=>{
      if(revoked)return
      revoked=true
      if(task)pendingPids.delete(task)
      if(resolvedPid!==null&&boundEntry){
        boundEntry.tokens.delete(token)
        if(boundEntry.tokens.size===0){
          destroyRootEntry(resolvedPid,boundEntry)
        }
      }
    }
    task=Promise.resolve(pidOrPromise).then(async resolved=>{
      if(closed||revoked||!Number.isSafeInteger(resolved)||resolved<=0)return
      let info=null
      for(let attempt=0;attempt<3;attempt++){
        const res=await probeIdentity(resolved,{refresh:true}).catch(()=>({status:'unknown',identity:null}))
        if(res.status==='ok'){info=res.identity;break}
        if(res.status==='dead'||closed||revoked)return
        if(attempt<2)await new Promise(resolve=>setTimeout(resolve,100))
      }
      if(closed||revoked||!info?.startId||!pidAlive(resolved))return
      resolvedPid=resolved
      let entry=allowedEntries.get(resolved)
      if(entry&&entry.startId!==info.startId){
        // Never allow an older allow() task to clobber a newer entry generation.
        if(entry.gen>allowGeneration)return
        destroyRootEntry(resolved,entry)
        entry=null
      }
      if(!entry){
        entry={id:Symbol('entry'),gen:allowGeneration,tokens:new Set(),startId:info.startId,unknownStrikes:0,firstUnknownAt:null,sockets:new Set()}
        allowedEntries.set(resolved,entry)
      }
      boundEntry=entry
      entry.tokens.add(token)
    },()=>{})
    pendingPids.add(task)
    const done=()=>pendingPids.delete(task)
    task.then(done,done)
    if(exitPromise){
      const onExit=()=>{revoke()}
      Promise.resolve(exitPromise).then(onExit,onExit)
    }
    return Object.assign(task,{revoke})
  }
  const tryAdmit=async(socket,localPort,remotePort)=>{
    const candidates=[...allowedEntries.entries()].filter(([pid,entry])=>isEntryLive(pid,entry))
    if(!candidates.length)return false
    if(allowDescendants&&verifyPeer===verifyLoopbackConnectionPeer){
      const peerPid=await resolveLoopbackPeerPid(localPort,remotePort).catch(()=>null)
      if(closed||socket.destroyed)return false
      if(peerPid&&pidAlive(peerPid)){
        for(const [rootPid,rootEntry] of candidates){
          if(!isEntryLive(rootPid,rootEntry))continue
          const rootRes=await probeIdentity(rootPid,{refresh:true}).catch(()=>({status:'unknown',identity:null}))
          if(closed||socket.destroyed)return false
          if(allowedEntries.get(rootPid)!==rootEntry)continue
          if(rootRes.status==='dead'||(rootRes.status==='ok'&&rootRes.identity.startId!==rootEntry.startId)){
            destroyRootEntry(rootPid,rootEntry);continue
          }
          if(rootRes.status==='unknown')continue
          const startId=await isPidInOwnedTree(peerPid,rootPid,rootEntry.startId)
          if(closed||socket.destroyed)return false
          if(startId&&isEntryLive(rootPid,rootEntry)){
            if(peerPid===rootPid&&rootEntry.startId!==startId)continue
            const descEntry=trackSocket(rootPid,rootEntry,peerPid,startId,socket)
            attestedSockets.set(socket,{
              rootPid,
              rootEntryId:rootEntry.id,
              rootStartId:rootEntry.startId,
              peerPid,
              startId,
              descEntryId:descEntry?.id??null,
            })
            return true
          }
        }
      }
      return false
    }
    try{
      const matched=await Promise.any(candidates.map(([clientPid,entry])=>
        verifyPeer(localPort,remotePort,clientPid).then(()=>({clientPid,entry}))))
      if(closed||socket.destroyed||!isEntryLive(matched.clientPid,matched.entry))return false
      const res=await probeIdentity(matched.clientPid,{refresh:true}).catch(()=>({status:'unknown',identity:null}))
      if(closed||socket.destroyed)return false
      if(allowedEntries.get(matched.clientPid)!==matched.entry)return false
      if(res.status==='dead'||(res.status==='ok'&&res.identity.startId!==matched.entry.startId)){
        destroyRootEntry(matched.clientPid,matched.entry);return false
      }
      if(res.status==='unknown'||!isEntryLive(matched.clientPid,matched.entry))return false
      trackSocket(matched.clientPid,matched.entry,matched.clientPid,matched.entry.startId,socket)
      attestedSockets.set(socket,{
        rootPid:matched.clientPid,
        rootEntryId:matched.entry.id,
        rootStartId:matched.entry.startId,
        peerPid:matched.clientPid,
        startId:matched.entry.startId,
        descEntryId:null,
      })
      return true
    }catch{
      return false
    }
  }
  const verify=async socket=>{
    if(closed||socket.destroyed)return false
    if(!isLoopbackIpv4Address(socket.localAddress)||!isLoopbackIpv4Address(socket.remoteAddress))return false
    const known=attestedSockets.get(socket)
    if(known!==undefined){
      const rootEntry=allowedEntries.get(known.rootPid)
      const rootValid=Boolean(rootEntry&&rootEntry.id===known.rootEntryId&&isEntryLive(known.rootPid,rootEntry)&&rootEntry.startId===known.rootStartId)
      const descValid=!allowDescendants||known.peerPid===known.rootPid
        ||descendantEntries.get(known.peerPid)?.id===known.descEntryId
      if(rootValid&&pidAlive(known.peerPid)&&descValid)return true
      if(known.peerPid!==known.rootPid){
        const d=descendantEntries.get(known.peerPid)
        if(d&&d.id===known.descEntryId)destroyDescendantEntry(known.peerPid,d)
      }else if(rootEntry&&rootEntry.id===known.rootEntryId){
        destroyRootEntry(known.rootPid,rootEntry)
      }
      socket.destroy()
      return false
    }
    if(inFlightVerify.has(socket))return inFlightVerify.get(socket)
    const work=(async()=>{
      const localPort=getPort()
      const remotePort=socket.remotePort
      if(closed||!localPort||!remotePort||socket.destroyed)return false
      // Try already-active allowed entries first so an unrelated slow/pending allow() never blocks them.
      if(allowedEntries.size>0&&await tryAdmit(socket,localPort,remotePort))return true
      if(pendingPids.size>0){
        await Promise.race([
          Promise.allSettled([...pendingPids]),
          new Promise(resolve=>{const t=setTimeout(resolve,5000);t.unref?.()}),
        ])
      }
      if(closed||!allowedEntries.size||socket.destroyed)return false
      for(let attempt=0;attempt<6;attempt++){
        if(closed||socket.destroyed)return false
        if(await tryAdmit(socket,localPort,remotePort))return true
        if(attempt<5&&!closed&&!socket.destroyed)await new Promise(resolve=>setTimeout(resolve,20))
      }
      return false
    })()
    inFlightVerify.set(socket,work)
    try{return await work}finally{if(inFlightVerify.get(socket)===work)inFlightVerify.delete(socket)}
  }
  const close=()=>{
    closed=true
    if(sweepTimer){clearInterval(sweepTimer);sweepTimer=null}
    pendingPids.clear()
    for(const [pid,entry] of [...allowedEntries.entries()])destroyRootEntry(pid,entry)
    for(const [peerPid,descEntry] of [...descendantEntries.entries()])destroyDescendantEntry(peerPid,descEntry)
    allowedEntries.clear()
    descendantEntries.clear()
  }
  return {allow,verify,close}
}
