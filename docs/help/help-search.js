// First-party, current-locale only. Native anchor links remain the navigation path.
(() => {
  const host = document.querySelector('.help-search')
  if (!host) return
  const t = JSON.parse(host.dataset.strings)
  const input = host.querySelector('input'), clear = host.querySelector('button')
  const panel = host.querySelector('.search-results'), status = host.querySelector('.search-status')
  const list = host.querySelector('ul')
  let index, loading, failed = false, selected = -1, restore
  const normalize = (text) => text.normalize('NFKC').toLocaleLowerCase(document.documentElement.lang)
  const hide = () => { panel.hidden = true; selected = -1; restore = undefined }
  // About 240 characters around the longest word found in the section's text.
  const excerpt = ({ text, keys: [, , haystack] }, words) => {
    const [word] = words.filter((word) => haystack.includes(word)).sort((a, b) => b.length - a.length)
    let at = word ? haystack.indexOf(word) : 0
    // NFKC can change lengths: map the offset back to the displayed text.
    if (haystack.length !== text.length) {
      let seen = 0, offset = 0
      for (const char of text) {
        seen += normalize(char).length
        if (seen > at) break
        offset += char.length
      }
      at = offset
    }
    let start = Math.max(0, at - 60)
    const space = text.indexOf(' ', start)
    if (start && space >= 0 && space < at) start = space + 1
    return `${start ? '…' : ''}${text.slice(start, start + 240)}${start + 240 < text.length ? '…' : ''}`
  }
  const draw = () => {
    panel.hidden = false
    list.replaceChildren()
    selected = -1
    const query = input.value.trim()
    if (failed) { status.textContent = t.failure; return }
    if (!query) { status.textContent = t.empty; return }
    if (!index) { status.textContent = t.loading; return }
    // Every word, in any order; a language written without spaces matches as one substring.
    const words = normalize(query).split(/\s+/)
    const found = (key) => words.filter((word) => key.includes(word)).length
    // Sections whose heading holds the words come first, then page titles, then text; ties keep menu order.
    const matches = index.filter(({ keys }) => words.every((word) => keys.some((key) => key.includes(word))))
      .sort((a, b) => found(b.keys[0]) - found(a.keys[0]) || found(b.keys[1]) - found(a.keys[1]))
    status.textContent = matches.length ? t.count.replace('{count}', matches.length) : t.noResults.replace('{query}', () => query)
    for (const entry of matches) {
      const row = document.createElement('li'), link = document.createElement('a')
      link.href = entry.href
      const title = document.createElement('strong'), context = document.createElement('span')
      title.textContent = entry.heading ? `${entry.title} → ${entry.heading}` : entry.title
      context.textContent = excerpt(entry, words)
      link.append(title, context); row.append(link); list.append(row)
    }
  }
  const load = () => {
    if (!loading) loading = fetch('search-index.json').then((response) => {
      if (!response.ok) throw new Error('search unavailable')
      return response.json()
    }).then((entries) => {
      index = entries.map((entry) => ({ ...entry, keys: [entry.heading, entry.title, entry.text].map(normalize) }))
    }).catch(() => { failed = true }).finally(() => { if (!panel.hidden) draw() })
    draw()
  }
  host.hidden = false
  input.addEventListener('focus', load)
  input.addEventListener('input', draw)
  clear.addEventListener('click', () => { input.value = ''; input.focus(); draw() })
  document.addEventListener('pointerdown', (event) => { if (!host.contains(event.target)) hide() })
  document.addEventListener('keydown', (event) => {
    if (event.isComposing || event.keyCode === 229) return
    if ((event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey && event.key.toLowerCase() === 'k') {
      event.preventDefault()
      if (!host.contains(document.activeElement)) restore = document.activeElement
      if (document.activeElement === input) load()
      else input.focus()
      return
    }
    if (!host.contains(event.target) || panel.hidden) return
    if (event.key === 'Escape') { event.preventDefault(); (restore || input).focus(); hide(); return }
    if (event.target !== input || event.ctrlKey || event.metaKey || event.altKey) return
    const links = [...list.querySelectorAll('a')]
    if (event.key === 'Enter' && selected >= 0) { event.preventDefault(); links[selected].click() }
    if ((event.key === 'ArrowDown' || event.key === 'ArrowUp') && links.length) {
      event.preventDefault()
      selected = selected < 0 ? (event.key === 'ArrowDown' ? 0 : links.length - 1) : (selected + (event.key === 'ArrowDown' ? 1 : -1) + links.length) % links.length
      links.forEach((link, i) => link.toggleAttribute('data-selected', i === selected))
      status.textContent = `${t.count.replace('{count}', links.length)}: ${links[selected].querySelector('strong').textContent}`
      links[selected].scrollIntoView({ block: 'nearest' })
    }
  })
})()
