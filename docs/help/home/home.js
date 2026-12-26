// Product previews and connections between Mission tasks.
(() => {
  const EDGES = 't1-t2 t1-t3 t1-t4 t1-t5 t2-t6 t3-t6 t5-t6 t4-t7 t6-t8 t7-t8 t6-t9 t7-t9 t8-t10 t10-t11 t9-t11'.split(' ')
  const ADDED = new Set(['t8-t10', 't10-t11'])
  const canvas = document.getElementById('graph-canvas')
  const svg = document.getElementById('graph-edges'), layer = document.getElementById('edge-layer')
  const box = (id) => {
    const area = canvas.getBoundingClientRect(), node = canvas.querySelector(`[data-node="${id}"]`).getBoundingClientRect()
    return { left: node.left - area.left, right: node.right - area.left, middle: node.left - area.left + node.width / 2, top: node.top - area.top, bottom: node.bottom - area.top, width: node.width }
  }
  const draw = () => {
    layer.replaceChildren()
    if (!canvas.clientWidth || getComputedStyle(svg).display === 'none') return
    svg.setAttribute('viewBox', `0 0 ${canvas.clientWidth} ${canvas.clientHeight}`)
    const rtl = document.documentElement.dir === 'rtl'
    for (const edge of EDGES) {
      const [from, to] = edge.split('-').map(box)
      const end = to.top - 2, half = (from.bottom + end) / 2
      let path = `M ${from.middle} ${from.bottom} C ${from.middle} ${half}, ${to.middle} ${half}, ${to.middle} ${end}`
      if (edge === 't9-t11') {
        // Goes around the task that was added in between.
        const added = box('t10'), lane = rtl ? added.left - 34 : added.right + 34, x = to.left + to.width * (rtl ? 0.28 : 0.72)
        path = `M ${from.middle} ${from.bottom} C ${from.middle} ${from.bottom + 32}, ${lane} ${from.bottom + 14}, ${lane} ${half} C ${lane} ${end - 18}, ${x} ${end - 26}, ${x} ${end}`
      }
      const line = document.createElementNS('http://www.w3.org/2000/svg', 'path')
      line.setAttribute('d', path)
      line.setAttribute('class', ADDED.has(edge) ? 'edge-path is-highlight' : 'edge-path')
      line.setAttribute('marker-end', `url(#edge-arrow${ADDED.has(edge) ? '-accent' : ''})`)
      layer.append(line)
    }
  }

  const tabs = [...document.querySelectorAll('.cap-tab')]
  const select = (tab) => {
    for (const other of tabs) {
      other.setAttribute('aria-selected', String(other === tab))
      other.tabIndex = other === tab ? 0 : -1
      document.getElementById(other.getAttribute('aria-controls')).hidden = other !== tab
    }
    draw()
  }
  tabs.forEach((tab, index) => {
    tab.addEventListener('click', () => select(tab))
    tab.addEventListener('keydown', (event) => {
      const forward = document.documentElement.dir === 'rtl' ? 'ArrowLeft' : 'ArrowRight'
      if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return
      event.preventDefault()
      const next = tabs[(index + (event.key === forward ? 1 : -1) + tabs.length) % tabs.length]
      next.focus()
      select(next)
    })
  })
  select(tabs[0])
  document.querySelector('.cap-tabs').hidden = false
  addEventListener('resize', draw)
  document.fonts.ready.then(draw)
})()
