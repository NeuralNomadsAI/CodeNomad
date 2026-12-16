const isIdentStart = (ch) =>
  (ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z") || ch === "_"
const isIdentCont = (ch) => isIdentStart(ch) || (ch >= "0" && ch <= "9")

const REGEX_PREV_KEYWORDS = new Set([
  "return",
  "case",
  "throw",
  "typeof",
  "void",
  "delete",
  "in",
  "of",
  "new",
  "await",
  "yield",
  "else",
  "do",
])

function canStartRegex(prevToken, isJsx = false) {
  if (!prevToken) return true
  if (prevToken.kind === "tpl_open") return true
  if (prevToken.kind === "id") return REGEX_PREV_KEYWORDS.has(prevToken.value)
  if (prevToken.kind === "punc") {
    if (isJsx && prevToken.value === "<") return false
    return !")]}".includes(prevToken.value)
  }
  return false
}

function tokenizeTs(src, isJsx = false) {
  const tokens = []
  let i = 0
  const n = src.length
  const templateBraceDepths = []

  while (i < n) {
    const ch = src[i]
    const next = src[i + 1]
    if (/\s/.test(ch)) {
      i++
      continue
    }
    if (ch === "/" && next === "/") {
      i += 2
      while (i < n && src[i] !== "\n") i++
      continue
    }
    if (ch === "/" && next === "*") {
      i += 2
      while (i < n && !(src[i] === "*" && src[i + 1] === "/")) i++
      i += 2
      continue
    }
    if (ch === "/" && canStartRegex(tokens[tokens.length - 1], isJsx)) {
      i++
      let inClass = false
      while (i < n) {
        if (src[i] === "\\") {
          i += 2
          continue
        }
        if (src[i] === "[") inClass = true
        else if (src[i] === "]") inClass = false
        else if (src[i] === "/" && !inClass) {
          i++
          while (i < n && isIdentStart(src[i])) i++
          break
        } else if (src[i] === "\n") {
          break
        }
        i++
      }
      tokens.push({ kind: "regex", value: "" })
      continue
    }
    if (ch === '"' || ch === "'") {
      const quote = ch
      i++
      let val = ""
      while (i < n) {
        if (src[i] === "\\" && i + 1 < n) {
          val += src[i + 1]
          i += 2
        } else if (src[i] === quote) {
          i++
          break
        } else {
          val += src[i]
          i++
        }
      }
      tokens.push({ kind: "str", value: val })
      continue
    }
    if (ch === "`") {
      i++
      let val = ""
      let hasExpr = false
      while (i < n) {
        if (src[i] === "\\" && i + 1 < n) {
          val += src[i + 1]
          i += 2
        } else if (src[i] === "$" && src[i + 1] === "{") {
          hasExpr = true
          i += 2
          templateBraceDepths.push(0)
          tokens.push({ kind: "tpl_open", value: val })
          break
        } else if (src[i] === "`") {
          i++
          tokens.push({ kind: hasExpr ? "tpl_close" : "str", value: val })
          break
        } else {
          val += src[i]
          i++
        }
      }
      continue
    }
    if (templateBraceDepths.length > 0) {
      if (ch === "{") {
        templateBraceDepths[templateBraceDepths.length - 1]++
      } else if (ch === "}") {
        if (templateBraceDepths[templateBraceDepths.length - 1] === 0) {
          templateBraceDepths.pop()
          i++
          let val = ""
          while (i < n) {
            if (src[i] === "\\" && i + 1 < n) {
              val += src[i + 1]
              i += 2
            } else if (src[i] === "$" && src[i + 1] === "{") {
              i += 2
              templateBraceDepths.push(0)
              tokens.push({ kind: "tpl_open", value: val })
              break
            } else if (src[i] === "`") {
              i++
              tokens.push({ kind: "tpl_close", value: val })
              break
            } else {
              val += src[i]
              i++
            }
          }
          continue
        }
        templateBraceDepths[templateBraceDepths.length - 1]--
      }
    }
    if (isIdentStart(ch)) {
      const start = i
      i++
      while (i < n && isIdentCont(src[i])) i++
      tokens.push({ kind: "id", value: src.slice(start, i) })
      continue
    }
    if (ch >= "0" && ch <= "9") {
      const start = i
      i++
      while (i < n && (isIdentCont(src[i]) || src[i] === ".")) i++
      tokens.push({ kind: "num", value: src.slice(start, i) })
      continue
    }
    tokens.push({ kind: "punc", value: ch })
    i++
  }
  return tokens
}

function parseSlotKeysObject(tokens, openBraceIdx, relName, found) {
  let depth = 1
  let parens = 0
  let brackets = 0
  let entry = []
  let entries = 0

  const flush = () => {
    if (entry.length === 0) return
    entries++
    if (entry[0]?.value === "." && entry[1]?.value === "." && entry[2]?.value === ".") {
      const expr = entry
        .slice(3)
        .map((x) => x.value)
        .join("")
      found.add(`${relName}:SLOT_KEYS...${expr}`)
      entry = []
      return
    }
    let eBraces = 0
    let eParens = 0
    let eBrackets = 0
    let colonIdx = -1
    for (let idx = 0; idx < entry.length; idx++) {
      const v = entry[idx].value
      if (v === "{") eBraces++
      else if (v === "}") eBraces--
      else if (v === "(") eParens++
      else if (v === ")") eParens--
      else if (v === "[") eBrackets++
      else if (v === "]") eBrackets--
      else if (v === ":" && eBraces === 0 && eParens === 0 && eBrackets === 0) {
        colonIdx = idx
        break
      }
    }
    if (colonIdx !== -1) {
      const key = entry
        .slice(0, colonIdx)
        .map((x) => x.value)
        .join("")
      const val = entry.slice(colonIdx + 1)
      if (val.length === 1 && val[0].kind === "str") {
        found.add(`${relName}:${val[0].value}`)
      } else {
        found.add(`${relName}:SLOT_KEYS.${key}`)
      }
    } else {
      const key = entry.map((x) => x.value).join("")
      found.add(`${relName}:SLOT_KEYS.${key}`)
    }
    entry = []
  }

  let k = openBraceIdx + 1
  while (k < tokens.length && depth > 0) {
    const tok = tokens[k]
    if (tok.value === "{") {
      depth++
      entry.push(tok)
    } else if (tok.value === "}") {
      depth--
      if (depth === 0) {
        flush()
        break
      }
      entry.push(tok)
    } else if (depth === 1 && parens === 0 && brackets === 0 && tok.value === ",") {
      flush()
    } else {
      if (tok.value === "(") parens++
      else if (tok.value === ")") parens--
      else if (tok.value === "[") brackets++
      else if (tok.value === "]") brackets--
      entry.push(tok)
    }
    k++
  }

  return entries > 0
}

function extractSlotKeysRegistry(tokens, relName, found) {
  for (let t = 0; t < tokens.length; t++) {
    const prev = tokens[t - 1]
    if (
      tokens[t].kind === "id" &&
      tokens[t].value === "SLOT_KEYS" &&
      prev?.kind === "id" &&
      (prev.value === "const" || prev.value === "let" || prev.value === "var")
    ) {
      let k = t + 1
      let parens = 0
      let brackets = 0
      let braces = 0
      let angles = 0
      while (k < tokens.length) {
        const v = tokens[k].value
        if (v === "(") parens++
        else if (v === ")") parens = Math.max(0, parens - 1)
        else if (v === "[") brackets++
        else if (v === "]") brackets = Math.max(0, brackets - 1)
        else if (v === "{") braces++
        else if (v === "}") braces = Math.max(0, braces - 1)
        else if (v === "<") angles++
        else if (v === ">" && tokens[k - 1]?.value !== "=") angles = Math.max(0, angles - 1)
        else if (
          v === "=" &&
          tokens[k + 1]?.value !== ">" &&
          parens === 0 &&
          brackets === 0 &&
          braces === 0 &&
          angles === 0
        ) {
          if (tokens[k + 1]?.value === "{") {
            return parseSlotKeysObject(tokens, k + 1, relName, found)
          }
          return false
        } else if (v === ";" && parens === 0 && brackets === 0 && braces === 0 && angles === 0) {
          return false
        }
        k++
      }
    }
  }
  return false
}

export function extractMissionsGlobals(relName, src) {
  const found = new Set()
  const isJsx = relName.endsWith(".tsx") || relName.endsWith(".jsx")
  let source = src
  if (isJsx && typeof Bun !== "undefined") {
    try {
      const transpiler = new Bun.Transpiler({ loader: relName.endsWith(".jsx") ? "jsx" : "tsx" })
      source = transpiler.transformSync(src)
    } catch {
      source = src
    }
  }
  const tokens = tokenizeTs(source, isJsx && source === src)
  const parsedSlotKeys =
    relName === "runtime-hub.ts" ? extractSlotKeysRegistry(tokens, relName, found) : false

  for (let t = 0; t < tokens.length; t++) {
    if (
      tokens[t].kind === "id" &&
      tokens[t].value === "Symbol" &&
      tokens[t + 1]?.value === "." &&
      tokens[t + 2]?.kind === "id" &&
      tokens[t + 2]?.value === "for" &&
      tokens[t + 3]?.value === "("
    ) {
      const arg = tokens[t + 4]
      if (arg?.kind === "str" && tokens[t + 5]?.value === ")") {
        found.add(`${relName}:${arg.value}`)
      } else if (arg) {
        let depth = 1
        let k = t + 4
        const parts = []
        while (k < tokens.length && depth > 0) {
          if (tokens[k].value === "(") depth++
          else if (tokens[k].value === ")") {
            depth--
            if (depth === 0) break
          }
          parts.push(tokens[k].value)
          k++
        }
        const expr = parts.join("")
        if (!(relName === "runtime-hub.ts" && parsedSlotKeys && expr === "SLOT_KEYS[slot]")) {
          found.add(`${relName}:${expr}`)
        }
      }
    }
  }

  return found
}
