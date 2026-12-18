export const RELAY_PLACEHOLDER_PASSWORD='attested-loopback-relay'
export const RELAY_PLACEHOLDER_COOKIE='fixture-relay-placeholder'

export function parseCookiePairs(header){
  const map=new Map()
  if(typeof header!=='string')return map
  for(const part of header.split(';')){
    const eq=part.indexOf('=')
    if(eq<=0)continue
    const name=part.slice(0,eq).trim()
    const value=part.slice(eq+1).trim()
    if(name)map.set(name,value)
  }
  return map
}

export function substitutePlaceholderCookies(cookieHeader,cookieMap){
  if(typeof cookieHeader!=='string'||!cookieHeader.includes(RELAY_PLACEHOLDER_COOKIE)||!cookieMap.size){
    return cookieHeader
  }
  return cookieHeader.split(';').map(part=>{
    const trimmed=part.trim()
    const eq=trimmed.indexOf('=')
    if(eq<=0)return trimmed
    const name=trimmed.slice(0,eq).trim()
    const value=trimmed.slice(eq+1).trim()
    if(value===RELAY_PLACEHOLDER_COOKIE&&cookieMap.has(name)){
      return `${name}=${cookieMap.get(name)}`
    }
    return trimmed
  }).join('; ')
}

export function maskSetCookieHeaders(setCookie,cookieMap){
  if(!setCookie)return setCookie
  const list=Array.isArray(setCookie)?setCookie:[setCookie]
  const masked=[]
  for(const item of list){
    const [pair,...attrs]=item.split(';')
    const eq=pair.indexOf('=')
    if(eq>0){
      const name=pair.slice(0,eq).trim()
      const value=pair.slice(eq+1).trim()
      if(name){
        cookieMap.set(name,value)
        masked.push([`${name}=${RELAY_PLACEHOLDER_COOKIE}`,...attrs].join(';'))
        continue
      }
    }
    masked.push(item)
  }
  return masked
}

export function redactSecrets(text,secrets=[]){
  let value=String(text??'')
  for(const secret of secrets){
    if(!secret)continue
    for(const token of [secret,Buffer.from(`opencode:${secret}`).toString('base64'),Buffer.from(`codenomad:${secret}`).toString('base64')]){
      value=value.replaceAll(token,'<fixture password>')
    }
  }
  return value
}

function safePrefixLength(text,tokens,minLen=1){
  if(!text||!tokens.length)return text.length
  let unsafeSuffix=0
  for(const token of tokens){
    const maxCheck=Math.min(text.length,token.length-1)
    for(let len=maxCheck;len>=minLen&&len>unsafeSuffix;len--){
      if(text.endsWith(token.slice(0,len))){
        unsafeSuffix=len
        break
      }
    }
  }
  return text.length-unsafeSuffix
}

export function createStreamRedactor(secrets=[]){
  const tokens=[]
  for(const secret of secrets){
    if(!secret)continue
    tokens.push(secret,Buffer.from(`opencode:${secret}`).toString('base64'),Buffer.from(`codenomad:${secret}`).toString('base64'))
  }
  const overlap=tokens.reduce((max,token)=>Math.max(max,token.length),0)
  let tail=''
  return {
    push(chunk){
      if(!overlap)return String(chunk??'')
      const combined=redactSecrets(tail+String(chunk??''),secrets)
      if(combined.length<=overlap){
        tail=combined
        return ''
      }
      const cut=combined.length-overlap
      tail=combined.slice(cut)
      return combined.slice(0,cut)
    },
    flush(){
      const redacted=redactSecrets(tail,secrets)
      tail=''
      const safeLen=safePrefixLength(redacted,tokens,4)
      return safeLen<redacted.length?`${redacted.slice(0,safeLen)}<truncated>`:redacted
    },
    peek(){
      const redacted=redactSecrets(tail,secrets)
      return redacted.slice(0,safePrefixLength(redacted,tokens,1))
    },
  }
}
