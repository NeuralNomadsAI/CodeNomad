// Embedded with its catalogue and theme so an unpaired device needs only this document.
const messages = __RUNE_WEB_PAIR_MESSAGES__
const page = new URL(location.href)
const code = page.hash.slice(1).split('&tlsPin=', 1)[0].trim()
history.replaceState(null, '', page.pathname + page.search)
let savedLocale = null
try { savedLocale = localStorage.getItem('codenomad.locale') } catch {}
const requested = [page.searchParams.get('locale'), savedLocale, ...(navigator.languages ?? []), navigator.language, 'en']
const locale = requested.filter(Boolean).map(candidate => {
  const tag = candidate.toLowerCase().replaceAll('_', '-')
  const locales = Object.keys(messages)
  const language = tag.split('-')[0]
  return locales.find(key => key.toLowerCase() === tag) ?? (language === 'zh' ? 'zh-Hans' : locales.find(key => key === language))
}).find(Boolean)
const t = messages[locale]
document.documentElement.lang = locale
document.documentElement.dir = t.direction
document.title = t.title
document.querySelector('h1').textContent = t.heading
const guidance = document.querySelector('#pair-guidance')
const status = document.querySelector('#pair-status')
const request = document.querySelector('#pair-request')
const info = document.querySelector('#pair-request-info')
const help = document.querySelector('#pair-request-help')
const shownCode = document.querySelector('#pair-code')
const codeValue = shownCode.querySelector('bdi')
guidance.textContent = t.guidance
const ready = () => location.replace(`/?locale=${encodeURIComponent(locale)}`)
if (code && location.protocol === 'https:') {
  status.textContent = t.loading
  try {
    const response = await fetch('/api/remote-control/pair', {
      method: 'POST', credentials: 'same-origin', headers: {'Content-Type': 'application/json'},
      body: JSON.stringify({code}), signal: AbortSignal.timeout(15000),
    })
    if (response.ok) ready()
    else if (response.status === 401) status.textContent = t.expired
    else if (response.status === 429) status.textContent = t.limited
    else if (response.status === 503) status.textContent = t.unavailable
    else if (response.status === 409 && (await response.json()).code === 'invitation_full') status.textContent = t.full
    else status.textContent = t.failed
  } catch {
    status.textContent = t.failed
  }
}

const approvalAvailable = async () => {
  if (location.protocol !== 'https:') return false
  try {
    const response = await fetch('/api/auth/status', {signal: AbortSignal.timeout(5000)})
    return response.ok && (await response.json()).deviceApprovalAvailable === true
  } catch {
    return false
  }
}
if ((!code || status.textContent !== t.loading) && await approvalAvailable()) {
  request.textContent = t.request
  info.setAttribute('aria-label', t.waiting)
  help.textContent = t.help
  shownCode.querySelector('span').textContent = t.code
  info.onclick = () => {
    help.hidden = !help.hidden
    info.setAttribute('aria-expanded', String(!help.hidden))
  }
  request.hidden = false
  const begin = async () => {
    request.disabled = true
    status.textContent = t.loading
    let cancellation
    try {
      const create = await fetch('/api/remote-control/device-requests', {
        method: 'POST', credentials: 'same-origin', redirect: 'error', signal: AbortSignal.timeout(15000),
      })
      if (!create.ok) {
        let label = create.status === 429 ? t.limited : t.unavailable
        if (create.status === 409) {
          label = (await create.json()).code === 'approval_full' ? t.full : t.pending
        }
        status.textContent = label
        return
      }
      const {code, proof, expiresIn} = await create.json()
      if (!/^[A-Z2-9]{6}$/.test(code) || !/^[A-Za-z0-9_-]{43}$/.test(proof)
          || !Number.isInteger(expiresIn) || expiresIn < 1 || expiresIn > 300) {
        throw new Error()
      }
      const until = performance.now() + expiresIn * 1000
      const postProof = action => fetch(`/api/remote-control/device-requests/${action}`, {
        method: 'POST', credentials: 'same-origin', redirect: 'error',
        headers: {'Content-Type': 'application/json'}, body: JSON.stringify({proof}),
        signal: AbortSignal.timeout(15000),
      })
      request.textContent = t.cancel
      request.onclick = () => {
        if (cancellation) return
        request.disabled = true
        cancellation = postProof('cancel').then(
          response => response.ok || response.status === 410 ? '' : t.unavailable,
          () => t.unavailable,
        )
      }
      request.disabled = false
      codeValue.textContent = code
      shownCode.hidden = false
      info.hidden = false
      guidance.hidden = true
      status.textContent = t.waiting
      while (!cancellation && performance.now() < until) {
        await new Promise(resolve => setTimeout(resolve, 2000))
        if (cancellation) break
        let poll
        try {
          poll = await postProof('claim')
        } catch {
          continue
        }
        if (!poll.ok) {
          if (cancellation) break
          if (poll.status === 503) {
            status.textContent = t.unavailable
            continue
          }
          if (poll.status === 409 && (await poll.json()).code === 'approval_full') {
            status.textContent = t.full
            continue
          }
          status.textContent = poll.status === 410 ? t.requestExpired : t.unavailable
          return
        }
        const {state} = await poll.json()
        if (state === 'approved') {
          ready()
          return
        }
        if (cancellation) break
        if (state === 'refused') {
          status.textContent = t.refused
          return
        }
        if (state !== 'pending') throw new Error()
        if (status.textContent !== t.waiting) status.textContent = t.waiting
      }
      if (!cancellation) status.textContent = t.requestExpired
    } catch {
      if (!cancellation) status.textContent = t.unavailable
    } finally {
      if (cancellation) status.textContent = await cancellation
      request.onclick = begin
      request.textContent = t.request
      request.disabled = false
      shownCode.hidden = true
      codeValue.textContent = ''
      info.hidden = true
      help.hidden = true
      info.setAttribute('aria-expanded', 'false')
      guidance.hidden = false
    }
  }
  request.onclick = begin
}
