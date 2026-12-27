// Only ordinary links request a replacement of the current preview. Leave
// forms, named targets and empty windows to the browser with their opener.
(() => {
  // A sandboxed frame may open a child without being allowed to navigate the top.
  if (window !== top) return
  const link = url => {
    if (url instanceof URL) return /^https?:$/.test(url.protocol)
    if (typeof url !== "string" || !url.trim()) return false
    try { return /^https?:$/.test(new URL(url, document.baseURI).protocol) }
    catch { return false }
  }
  const follow = event => {
    // iOS before 16.4 has no `navigator.userActivation`.
    if (event.defaultPrevented || !event.cancelable || event.altKey ||
        !(navigator.userActivation?.isActive ?? event.isTrusted)) return
    const middle = event.type === "auxclick" && event.button === 1
    if (!middle && event.button !== 0) return
    const a = event.composedPath().find(node => node instanceof HTMLAnchorElement || node instanceof HTMLAreaElement)
    if (!a || a.hasAttribute("download") || /(^|\s)opener(\s|$)/i.test(a.rel) || !link(a.href)) return
    if (middle || event.ctrlKey || event.metaKey) {
      // These gestures override the target. Activate a detached copy so the
      // referrer policy survives and the site's click handlers run only once.
      event.preventDefault()
      const current = a.cloneNode(false)
      current.removeAttribute("onclick")
      current.target = "_self"
      current.click()
      return
    }
    const target = a.getAttribute("target")
    if ((target ?? document.querySelector("base[target]")?.target)?.toLowerCase() !== "_blank") return
    a.target = "_self"
    setTimeout(() => {
      if (a.target !== "_self") return
      if (target === null) a.removeAttribute("target")
      else a.target = target
    }, 0)
  }
  window.addEventListener("click", follow)
  window.addEventListener("auxclick", follow)
  // In an inline handler, open(url, name, features) can resolve to document.open.
  for (const owner of [window, Document.prototype]) owner.open = new Proxy(owner.open, {
    apply(open, receiver, args) {
      const [url, name, features] = args
      // The document overload stringifies null and undefined as names and features.
      if (owner !== window && (receiver !== document || typeof name !== "string" || typeof features !== "string"))
        return Reflect.apply(open, receiver, args)
      // Opener and referrer flags alone still request a tab.
      const tab = !features || (typeof features === "string" && features.split(/[,\s]+/)
        .every(flag => !flag || /^(noopener|noreferrer)(=(yes|true|1)?)?$/i.test(flag)))
      if (navigator.userActivation?.isActive && tab && link(url) &&
          (!name || (typeof name === "string" && name.toLowerCase() === "_blank"))) {
        args[1] = "_self"
      }
      return Reflect.apply(open, receiver, args)
    },
  })
})()
