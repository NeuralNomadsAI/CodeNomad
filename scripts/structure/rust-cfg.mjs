export const isIdentStart = (ch) =>
  (ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z") || ch === "_"
export const isIdentCont = (ch) => isIdentStart(ch) || (ch >= "0" && ch <= "9")

function tokenizeCfg(expr) {
  const tokens = []
  let i = 0
  const n = expr.length
  while (i < n) {
    const ch = expr[i]
    if (/\s/.test(ch)) {
      i++
      continue
    }
    if (ch === "\x00") {
      const end = expr.indexOf("\x00", i + 1)
      const stop = end === -1 ? n : end + 1
      tokens.push({ kind: "str", value: expr.slice(i, stop) })
      i = stop
      continue
    }
    if (isIdentStart(ch)) {
      const start = i
      i++
      while (i < n && isIdentCont(expr[i])) i++
      tokens.push({ kind: "id", value: expr.slice(start, i) })
      continue
    }
    if (ch === ":" && expr[i + 1] === ":") {
      tokens.push({ kind: "punc", value: "::" })
      i += 2
      continue
    }
    tokens.push({ kind: "punc", value: ch })
    i++
  }
  return tokens
}

/**
 * Three-valued evaluation of a Rust `cfg(...)` predicate under `test = false`
 * (production build) and unknown values for all non-`test` predicates.
 */
function evalCfgWhenTestFalse(expr) {
  const tokens = tokenizeCfg(expr)
  let pos = 0

  function parseOne() {
    const tok = tokens[pos]
    if (!tok || tok.kind !== "id") return "unknown"
    const name = tok.value
    pos++

    if (tokens[pos]?.value === "::") {
      while (tokens[pos]?.value === "::") {
        pos++
        if (tokens[pos]?.kind === "id") pos++
      }
      if (tokens[pos]?.value === "(") skipParens()
      else if (tokens[pos]?.value === "=") {
        pos++
        if (tokens[pos]) pos++
      }
      return "unknown"
    }

    if (tokens[pos]?.value === "=") {
      pos++
      if (tokens[pos]) pos++
      return "unknown"
    }

    if (tokens[pos]?.value === "(") {
      pos++
      const args = []
      while (pos < tokens.length && tokens[pos].value !== ")") {
        if (tokens[pos].value === ",") {
          pos++
          continue
        }
        const before = pos
        args.push(parseOne())
        if (pos === before) pos++
        if (tokens[pos]?.value === ",") pos++
      }
      if (tokens[pos]?.value === ")") pos++

      if (name === "not") {
        if (args.length !== 1) return "unknown"
        if (args[0] === "false") return "true"
        if (args[0] === "true") return "false"
        return "unknown"
      }
      if (name === "all") {
        if (args.includes("false")) return "false"
        if (args.every((a) => a === "true")) return "true"
        return "unknown"
      }
      if (name === "any") {
        if (args.includes("true")) return "true"
        if (args.every((a) => a === "false")) return "false"
        return "unknown"
      }
      return "unknown"
    }

    return name === "test" ? "false" : "unknown"
  }

  function skipParens() {
    let depth = 0
    while (pos < tokens.length) {
      if (tokens[pos].value === "(") depth++
      else if (tokens[pos].value === ")") {
        depth--
        pos++
        if (depth <= 0) return
        continue
      }
      pos++
    }
  }

  return parseOne()
}

export function isTestOnlyCfgExpr(expr) {
  return evalCfgWhenTestFalse(expr) === "false"
}

export function isTestOnlyAttr(inner) {
  const trimmed = inner.trim()
  const cfgMatch = trimmed.match(/^cfg\s*\(([\s\S]*)\)$/)
  if (cfgMatch) return isTestOnlyCfgExpr(cfgMatch[1])
  return /^(?:[a-zA-Z_][a-zA-Z0-9_]*\s*::\s*)*test(?:\s*\([\s\S]*\))?$/.test(trimmed)
}

export function parsePathAttr(inner, strings) {
  const m = inner.trim().match(/^path\s*=\s*\x00(\d+)\x00$/)
  return m ? (strings[Number(m[1])] ?? null) : null
}

export function readBalancedAttr(code, start) {
  let j = start + 1
  while (j < code.length && /\s/.test(code[j])) j++
  if (code[j] !== "[") return null
  const innerStart = j + 1
  let depth = 1
  j++
  while (j < code.length && depth > 0) {
    if (code[j] === "[") depth++
    else if (code[j] === "]") depth--
    j++
  }
  return { inner: code.slice(innerStart, j - 1), end: j }
}

export function readWord(code, pos) {
  while (pos < code.length && /\s/.test(code[pos])) pos++
  if (pos >= code.length || !isIdentStart(code[pos])) return { word: null, start: pos, end: pos }
  const start = pos
  pos++
  while (pos < code.length && isIdentCont(code[pos])) pos++
  return { word: code.slice(start, pos), start, end: pos }
}

export function skipBalanced(code, pos, open, close) {
  if (code[pos] !== open) return pos
  let depth = 1
  pos++
  while (pos < code.length && depth > 0) {
    if (code[pos] === open) depth++
    else if (code[pos] === close) depth--
    pos++
  }
  return pos
}

export function findMatchingGenericClose(code, ltPos) {
  if (code[ltPos] !== "<") return -1
  if (code[ltPos + 1] === "=" || code[ltPos + 1] === "<") return -1
  let depth = 1
  let parens = 0
  let brackets = 0
  let braces = 0
  let prevNonWs = "<"
  let j = ltPos + 1
  while (j < code.length && depth > 0) {
    const c = code[j]
    if (c === "(") parens++
    else if (c === ")") {
      if (parens === 0) return -1
      parens--
    } else if (c === "[") brackets++
    else if (c === "]") {
      if (brackets === 0) return -1
      brackets--
    } else if (c === "{") {
      if (braces === 0 && parens === 0 && brackets === 0 && !"<,=".includes(prevNonWs)) {
        return -1
      }
      braces++
    } else if (c === "}") {
      if (braces === 0) return -1
      braces--
    } else if (parens === 0 && brackets === 0 && braces === 0) {
      if (c === ";") return -1
      if (c === "<") depth++
      else if (c === ">") {
        if (code[j - 1] !== "-" && code[j - 1] !== "=") {
          depth--
          if (depth === 0) return j
        }
      } else if (c === "=" && code[j + 1] === ">") {
        return -1
      }
    }
    if (!/\s/.test(c)) prevNonWs = c
    j++
  }
  return -1
}
