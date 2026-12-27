// WKWindowFeatures and older WebKitGTK expose toolbar visibility but not
// WindowFeatures::wantsPopup(). Mirror that decision in the public flag.
for (const owner of [window, Document.prototype]) owner.open = new Proxy(owner.open, {
  apply(open, receiver, args) {
    const raw = args[2]
    if ((owner === window || receiver === document) && typeof raw === "string" && raw) {
      const flags = new Map()
      for (const [, key, value] of raw.toLowerCase().matchAll(/([^,\s=]+)(?:\s*=\s*([^,\s=]*))?/g)) {
        if (key === "noopener" || key === "noreferrer") continue
        flags.set(key, !value || value === "yes" || value === "true" || !!parseInt(value, 10))
      }
      if (flags.size) {
        const popup = flags.get("popup") ?? (
          (!flags.get("location") && !flags.get("toolbar")) || !flags.get("menubar") ||
          flags.get("resizable") === false || !flags.get("scrollbars") || !flags.get("status")
        )
        args[2] = `${raw},toolbar=${popup ? "no" : "yes"}`
      }
    }
    return Reflect.apply(open, receiver, args)
  },
})
