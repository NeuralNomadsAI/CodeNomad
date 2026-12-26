// First-party, every page, loaded before the first paint: theme, remembered language, copy buttons
// and the outline's current section. Without it the site is light and complete.
(() => {
  const root = document.documentElement
  const recall = (key) => { try { return localStorage.getItem(key) } catch { return null } }
  const remember = (key, value) => { try { localStorage.setItem(key, value) } catch { /* This page only. */ } }
  const system = matchMedia('(prefers-color-scheme: dark)')
  let choice = recall('theme')
  const isDark = () => choice === 'dark' || (choice !== 'light' && system.matches)
  const paint = () => {
    root.dataset.theme = isDark() ? 'dark' : 'light'
    document.querySelector('.theme-toggle')?.setAttribute('aria-pressed', String(isDark()))
  }
  paint()
  system.addEventListener('change', paint)

  addEventListener('DOMContentLoaded', () => {
    const tour = document.querySelector('.tour video')
    if (tour && matchMedia('(prefers-reduced-motion: no-preference) and (min-width: 721px)').matches) {
      tour.play().catch(() => { /* The browser may require a press on Play. */ })
    }

    const toggle = document.querySelector('.theme-toggle')
    toggle.hidden = false
    toggle.addEventListener('click', () => {
      choice = isDark() ? 'light' : 'dark'
      remember('theme', choice)
      paint()
    })
    paint()
    for (const link of document.querySelectorAll('.language-menu a')) link.addEventListener('click', () => remember('language', link.hreflang))

    for (const block of document.querySelectorAll('.code-block')) {
      const button = document.createElement('button')
      button.type = 'button'
      button.className = 'copy-mini'
      button.textContent = document.body.dataset.copy
      button.setAttribute('aria-live', 'polite')
      let reset
      button.addEventListener('click', async () => {
        clearTimeout(reset)
        try {
          await navigator.clipboard.writeText(block.querySelector('code').textContent.trimEnd())
          button.textContent = document.body.dataset.copied
        } catch {
          button.textContent = document.body.dataset.failure
        }
        reset = setTimeout(() => { button.textContent = document.body.dataset.copy }, 1600)
      })
      block.append(button)
    }

    const topics = document.querySelector('.topics-wide')
    if (!topics) return
    const selected = topics.querySelector('[aria-current]')
    const bounds = topics.getBoundingClientRect()
    const item = selected?.getBoundingClientRect()
    if (item && item.bottom > bounds.bottom) {
      topics.scrollTop += item.top - bounds.top - bounds.height / 2
    }

    // Anchor jumps and upward scrolling can skip the heading itself.
    const sections = [...document.querySelectorAll('.outline-wide a')].map(link => ({
      link, heading: document.getElementById(link.hash.slice(1)),
    }))
    if (!sections.length) return
    let active
    const follow = () => {
      const bottom = scrollY > 0 && scrollY + innerHeight >= root.scrollHeight - 1
      const current = sections.findLast(section => bottom || section.heading.getBoundingClientRect().top <= innerHeight / 5)
      if (current === active) return
      active?.link.removeAttribute('aria-current')
      current?.link.setAttribute('aria-current', 'location')
      active = current
    }
    addEventListener('scroll', follow, { passive: true })
    addEventListener('resize', follow)
    document.fonts.ready.then(follow)
  })
})()
