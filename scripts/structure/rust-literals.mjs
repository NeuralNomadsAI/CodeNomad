import { isIdentCont } from "./rust-cfg.mjs"

/**
 * Strip Rust comments and string/raw-string/char literals (preserving lifetimes),
 * replacing string literals with `\x00<index>\x00` placeholders so downstream
 * attribute parsers can still recover `#[path = "..."]` values safely.
 */
export function stripRustLiterals(src) {
  let out = ""
  const strings = []
  let i = 0
  const n = src.length
  while (i < n) {
    const ch = src[i]
    const next = src[i + 1]

    if (ch === "/" && next === "/") {
      i += 2
      while (i < n && src[i] !== "\n") i++
      out += " "
      continue
    }
    if (ch === "/" && next === "*") {
      i += 2
      let depth = 1
      while (i < n && depth > 0) {
        if (src[i] === "/" && src[i + 1] === "*") {
          depth++
          i += 2
        } else if (src[i] === "*" && src[i + 1] === "/") {
          depth--
          i += 2
        } else {
          i++
        }
      }
      out += " "
      continue
    }
    const prev = i > 0 ? src[i - 1] : ""
    if (!isIdentCont(prev)) {
      let rPos = -1
      if (ch === "r") rPos = i
      else if ((ch === "b" || ch === "c") && next === "r") rPos = i + 1
      if (rPos !== -1) {
        let j = rPos + 1
        while (j < n && src[j] === "#") j++
        if (src[j] === '"') {
          const hashes = j - (rPos + 1)
          const closeSeq = `"${"#".repeat(hashes)}`
          const endIdx = src.indexOf(closeSeq, j + 1)
          const rawVal = endIdx === -1 ? src.slice(j + 1) : src.slice(j + 1, endIdx)
          i = endIdx === -1 ? n : endIdx + closeSeq.length
          if (ch === "r") {
            const idx = strings.push(rawVal) - 1
            out += ` \x00${idx}\x00 `
          } else {
            out += " 0 "
          }
          continue
        }
      }
      if ((ch === "b" || ch === "c") && next === '"') {
        i += 2
        while (i < n) {
          if (src[i] === "\\") i += 2
          else if (src[i] === '"') {
            i++
            break
          } else i++
        }
        out += " 0 "
        continue
      }
      if (ch === "b" && next === "'") {
        i += 2
        while (i < n) {
          if (src[i] === "\\") i += 2
          else if (src[i] === "'") {
            i++
            break
          } else i++
        }
        out += " 0 "
        continue
      }
    }
    if (ch === '"') {
      i++
      let val = ""
      while (i < n) {
        if (src[i] === "\\" && i + 1 < n) {
          val += src[i + 1]
          i += 2
        } else if (src[i] === '"') {
          i++
          break
        } else {
          val += src[i]
          i++
        }
      }
      const idx = strings.push(val) - 1
      out += ` \x00${idx}\x00 `
      continue
    }
    if (ch === "'") {
      if (next === "\\") {
        i += 3
        while (i < n && src[i] !== "'") i++
        if (i < n) i++
        out += " 0 "
        continue
      }
      if (i + 2 < n && src[i + 2] === "'") {
        i += 3
        out += " 0 "
        continue
      }
    }

    out += ch
    i++
  }

  return { out, strings }
}
