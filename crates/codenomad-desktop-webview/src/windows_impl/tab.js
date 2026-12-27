// Only ordinary links request a replacement of the current preview. Leave
// forms, named targets and empty windows to the browser with their opener.
(() => {
  const link = url => {
    if (url instanceof URL) return /^https?:$/.test(url.protocol)
    if (typeof url !== "string" || !url.trim()) return false
    try { return /^https?:$/.test(new URL(url, document.baseURI).protocol) }
    catch { return false }
  }
  window.addEventListener("click", event => {
    if (event.defaultPrevented || event.button !== 0 || !navigator.userActivation.isActive) return
    const a = event.composedPath().find(node => node instanceof HTMLAnchorElement || node instanceof HTMLAreaElement)
    if (!a || a.hasAttribute("download") || !link(a.href)) return
    const target = a.getAttribute("target")
    if ((target ?? document.querySelector("base[target]")?.target)?.toLowerCase() !== "_blank") return
    a.target = "_top"
    setTimeout(() => {
      if (a.target !== "_top") return
      if (target === null) a.removeAttribute("target")
      else a.target = target
    }, 0)
  })
  window.open = new Proxy(window.open, {
    apply(open, receiver, args) {
      const [url, name, features] = args
      // Opener and referrer flags alone still request a tab.
      const tab = !features || (typeof features === "string" && features.split(/[,\s]+/)
        .every(flag => !flag || /^(noopener|noreferrer)(=.+)?$/i.test(flag)))
      if (navigator.userActivation.isActive && tab && link(url) &&
          (!name || (typeof name === "string" && name.toLowerCase() === "_blank"))) {
        args[1] = "_top"
      }
      return Reflect.apply(open, receiver, args)
    },
  })
})()
