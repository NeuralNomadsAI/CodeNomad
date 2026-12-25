// Copies the page's Markdown alternate, to hand to an agent. The button stays hidden without JS.
(() => {
  const host = document.querySelector('.page-actions')
  if (!host) return
  const status = host.querySelector('[role=status]')
  const source = document.querySelector('link[type="text/markdown"]').href
  const markdown = () => fetch(source).then((response) => {
    if (!response.ok) throw new Error('page unavailable')
    return response.text()
  })
  host.querySelector('button').addEventListener('click', async () => {
    status.textContent = ''
    try {
      // Safari only accepts a write started by the click itself, so it receives the pending text.
      if (window.ClipboardItem) await navigator.clipboard.write([new ClipboardItem({ 'text/plain': markdown().then((text) => new Blob([text], { type: 'text/plain' })) })])
      else await navigator.clipboard.writeText(await markdown())
      status.textContent = host.dataset.copied
    } catch {
      status.textContent = host.dataset.failure
    }
  })
  host.hidden = false
})()
