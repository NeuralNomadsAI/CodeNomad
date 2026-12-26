// The first screenshot is also the static preview.
(() => {
  const workspace = document.querySelector('.capture picture img')
  const matchImage = () => { workspace.closest('a').href = workspace.currentSrc || workspace.src }
  workspace.addEventListener('load', matchImage)
  matchImage()

  const tabs = [...document.querySelectorAll('.cap-tab')]
  const forward = document.documentElement.dir === 'rtl' ? 'ArrowLeft' : 'ArrowRight'
  function select(tab) {
    for (const other of tabs) {
      other.setAttribute('aria-selected', String(other === tab))
      other.tabIndex = other === tab ? 0 : -1
      document.getElementById(other.getAttribute('aria-controls')).hidden = other !== tab
    }
  }
  tabs.forEach((tab, index) => {
    tab.addEventListener('click', () => select(tab))
    tab.addEventListener('keydown', event => {
      const { key } = event
      if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(key)) return
      event.preventDefault()
      const step = key === forward ? 1 : -1
      const next = key === 'Home' ? tabs[0] : key === 'End' ? tabs.at(-1) : tabs[(index + step + tabs.length) % tabs.length]
      next.focus()
      select(next)
    })
  })
  select(tabs[0])
  document.querySelector('.cap-tabs').hidden = false
})()
