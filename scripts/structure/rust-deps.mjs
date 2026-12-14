import path from "node:path"
import {
  findMatchingGenericClose,
  isIdentCont,
  isIdentStart,
  isTestOnlyAttr,
  isTestOnlyCfgExpr,
  parsePathAttr,
  readBalancedAttr,
  readWord,
  skipBalanced,
} from "./rust-cfg.mjs"
import { stripRustLiterals } from "./rust-literals.mjs"

export { isTestOnlyCfgExpr }

function classifyItemKind(code, start) {
  let pos = start
  while (pos < code.length) {
    while (pos < code.length && /\s/.test(code[pos])) pos++
    if (code[pos] === "{") return { kind: "block", pos }
    if (code[pos] === ":" && code[pos + 1] === ":") {
      let pathPos = pos
      while (code[pathPos] === ":" && code[pathPos + 1] === ":") {
        pathPos += 2
        while (pathPos < code.length && /\s/.test(code[pathPos])) pathPos++
        const seg = readWord(code, pathPos)
        if (!seg.word) break
        pathPos = seg.end
        while (pathPos < code.length && /\s/.test(code[pathPos])) pathPos++
      }
      if (code[pathPos] === "!") return { kind: "macro", pos: pathPos + 1 }
    }
    if (code[pos] === "'" && isIdentStart(code[pos + 1] ?? "")) {
      // Labeled loop/block: `'label: loop { ... }`
      let k = pos + 2
      while (k < code.length && isIdentCont(code[k])) k++
      while (k < code.length && /\s/.test(code[k])) k++
      if (code[k] === ":") {
        pos = k + 1
        continue
      }
    }
    const { word, start: wordStart, end } = readWord(code, pos)
    if (!word) return { kind: "other", pos }
    pos = end
    while (pos < code.length && /\s/.test(code[pos])) pos++

    if (word === "pub") {
      if (code[pos] === "(") pos = skipBalanced(code, pos, "(", ")")
      continue
    }
    if (word === "async" || word === "unsafe") {
      if (code[pos] === "{") return { kind: "block", pos }
      if (word === "async" && readWord(code, pos).word === "move") {
        const afterMove = readWord(code, pos).end
        let k = afterMove
        while (k < code.length && /\s/.test(code[k])) k++
        if (code[k] === "{") return { kind: "block", pos: k }
      }
      continue
    }
    if (word === "if") return { kind: "if", pos: end }
    if (word === "loop") return { kind: "ctrl", pos: end, hasCondition: false }
    if (word === "while" || word === "for" || word === "match") {
      return { kind: "ctrl", pos: end, hasCondition: true }
    }
    if (word === "default") {
      const next = readWord(code, pos).word
      if (next && ["fn", "const", "type", "async", "unsafe", "extern", "impl"].includes(next)) {
        continue
      }
      return { kind: "other", pos: wordStart }
    }
    if (word === "const") {
      if (code[pos] === "{") return { kind: "block", pos }
      const next = readWord(code, pos).word
      if (next && ["fn", "unsafe", "extern"].includes(next)) continue
      return { kind: "semi", pos: wordStart }
    }
    if (word === "extern") {
      if (code[pos] === "\x00") {
        const endStr = code.indexOf("\x00", pos + 1)
        pos = endStr === -1 ? code.length : endStr + 1
        while (pos < code.length && /\s/.test(code[pos])) pos++
      }
      const next = readWord(code, pos).word
      if (next === "crate") return { kind: "semi", pos: wordStart }
      if (code[pos] === "{") return { kind: "decl", keyword: "extern", pos: wordStart }
      continue
    }
    if (word === "macro_rules" && code[pos] === "!") {
      return { kind: "macro", pos: pos + 1 }
    }
    if (code[pos] === "!") {
      return { kind: "macro", pos: pos + 1 }
    }
    if (code[pos] === ":" && code[pos + 1] === ":") {
      let pathPos = pos
      while (code[pathPos] === ":" && code[pathPos + 1] === ":") {
        pathPos += 2
        while (pathPos < code.length && /\s/.test(code[pathPos])) pathPos++
        const seg = readWord(code, pathPos)
        if (!seg.word) break
        pathPos = seg.end
        while (pathPos < code.length && /\s/.test(code[pathPos])) pathPos++
      }
      if (code[pathPos] === "!") {
        return { kind: "macro", pos: pathPos + 1 }
      }
    }
    if (word === "use" || word === "static" || word === "type" || word === "let") {
      return { kind: "semi", pos: wordStart }
    }
    if (word === "union") {
      const next = readWord(code, pos).word
      return next ? { kind: "decl", keyword: "union", pos: wordStart } : { kind: "other", pos: wordStart }
    }
    if (["fn", "impl", "trait", "mod", "struct", "enum"].includes(word)) {
      return { kind: "decl", keyword: word, pos: wordStart }
    }
    return { kind: "other", pos: wordStart }
  }
  return { kind: "other", pos }
}

/**
 * Scan the body of a test-only inline `mod` block for external `mod <name>;`
 * declarations (with optional `#[path = "..."]`), recording nested module prefixes.
 */
function collectExternalModsInTestBlock(body, strings, modStack, testMods) {
  if (!testMods) return
  let i = 0
  const n = body.length
  while (i < n) {
    let pathOverride = null
    if (body[i] === "#") {
      const first = readBalancedAttr(body, i)
      if (first) {
        const attrs = [first]
        i = first.end
        while (i < n) {
          let ws = i
          while (ws < n && /\s/.test(body[ws])) ws++
          if (body[ws] !== "#") {
            i = ws
            break
          }
          const next = readBalancedAttr(body, ws)
          if (!next) {
            i = ws
            break
          }
          attrs.push(next)
          i = next.end
        }
        while (i < n && /\s/.test(body[i])) i++
        for (const a of attrs) {
          const p = parsePathAttr(a.inner, strings)
          if (p !== null) pathOverride = p
        }
      }
    }
    const slice = body.slice(i)
    const extMatch = slice.match(/^(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+(?:r#)?([a-zA-Z_][a-zA-Z0-9_]*)\s*;/)
    if (extMatch) {
      testMods.push({ name: extMatch[1], path: pathOverride, inlineStack: modStack })
      i += extMatch[0].length
      continue
    }
    const inlineMatch = slice.match(/^(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+(?:r#)?([a-zA-Z_][a-zA-Z0-9_]*)\s*\{/)
    if (inlineMatch) {
      const openIdx = i + inlineMatch[0].length - 1
      const closeIdx = skipBalanced(body, openIdx, "{", "}")
      const innerBody = body.slice(openIdx + 1, closeIdx - 1)
      const nextStack = [...modStack, { name: inlineMatch[1], explicitPath: pathOverride }]
      collectExternalModsInTestBlock(innerBody, strings, nextStack, testMods)
      i = closeIdx
      continue
    }
    if (body[i] === "{") {
      i = skipBalanced(body, i, "{", "}")
      continue
    }
    i++
  }
}

function skipControlBlock(code, start, hasCondition = true) {
  const n = code.length
  let i = start
  let parens = 0
  let brackets = 0
  let sawHeaderTokens = !hasCondition
  while (i < n) {
    const c = code[i]
    if (c === "(") {
      parens++
      sawHeaderTokens = true
    } else if (c === ")") {
      if (parens === 0 && brackets === 0) break
      parens--
    } else if (c === "[") {
      brackets++
      sawHeaderTokens = true
    } else if (c === "]") {
      if (parens === 0 && brackets === 0) break
      brackets--
    } else if (parens === 0 && brackets === 0) {
      if (c === "{") {
        const afterBlock = skipBalanced(code, i, "{", "}")
        if (!sawHeaderTokens) {
          // Block expression in condition position, e.g. `if { flag } { body }`.
          sawHeaderTokens = true
          i = afterBlock
          continue
        }
        let ws = afterBlock
        while (ws < n && /\s/.test(code[ws])) ws++
        const nextCh = code[ws]
        const nextWord = readWord(code, ws).word
        const isPatternTail =
          (nextCh === "=" && code[ws + 1] !== "=" && code[ws + 1] !== ">") ||
          nextCh === "|" ||
          (nextCh === "&" && code[ws + 1] === "&") ||
          nextCh === "@" ||
          nextWord === "in"
        i = afterBlock
        if (isPatternTail) {
          sawHeaderTokens = false
          continue
        }
        break
      }
      if (c === ";" || c === "}") break
      if (c === "<") {
        const gt = findMatchingGenericClose(code, i)
        if (gt !== -1) {
          sawHeaderTokens = true
          i = gt + 1
          continue
        }
      }
      if (
        (c === "&" && code[i + 1] === "&") ||
        (c === "|" && code[i + 1] === "|") ||
        (c === "=" && code[i + 1] !== ">") ||
        (c === "!" && code[i + 1] === "=") ||
        (c === "<" && code[i + 1] === "=") ||
        (c === ">" && code[i + 1] === "=")
      ) {
        sawHeaderTokens = false
        i += c === "=" && code[i + 1] !== "=" ? 1 : 2
        continue
      }
      if ("!+-*/%&|^<>~".includes(c)) {
        sawHeaderTokens = false
        i++
        continue
      }
      if (isIdentStart(c)) {
        const w = readWord(code, i)
        if (w.word === "in") sawHeaderTokens = false
        else sawHeaderTokens = true
        i = w.end
        continue
      }
      if (!/\s/.test(c)) sawHeaderTokens = true
    }
    i++
  }
  return i
}

function skipRustItem(code, itemStart, pathOverride, strings, inlineStack, testMods) {
  const n = code.length
  const info = classifyItemKind(code, itemStart)
  let i = itemStart

  if (info.kind === "block") {
    i = skipBalanced(code, info.pos, "{", "}")
    while (i < n && /\s/.test(code[i])) i++
    if (code[i] === ";" || code[i] === ",") i++
    return i
  }

  if (info.kind === "if") {
    i = skipControlBlock(code, info.pos)
    for (;;) {
      let ws = i
      while (ws < n && /\s/.test(code[ws])) ws++
      const { word, end } = readWord(code, ws)
      if (word !== "else") break
      let afterElse = end
      while (afterElse < n && /\s/.test(code[afterElse])) afterElse++
      const nextWord = readWord(code, afterElse)
      if (nextWord.word === "if") {
        i = skipControlBlock(code, nextWord.end, true)
      } else if (code[afterElse] === "{") {
        i = skipBalanced(code, afterElse, "{", "}")
        break
      } else {
        break
      }
    }
    while (i < n && /\s/.test(code[i])) i++
    if (code[i] === ";" || code[i] === ",") i++
    return i
  }

  if (info.kind === "ctrl") {
    i = skipControlBlock(code, info.pos, info.hasCondition)
    while (i < n && /\s/.test(code[i])) i++
    if (code[i] === ";" || code[i] === ",") i++
    return i
  }

  if (info.kind === "macro") {
    i = info.pos
    while (i < n && /\s/.test(code[i])) i++
    if (isIdentStart(code[i] ?? "")) {
      i = readWord(code, i).end
      while (i < n && /\s/.test(code[i])) i++
    }
    const ch = code[i]
    if (ch === "(") i = skipBalanced(code, i, "(", ")")
    else if (ch === "[") i = skipBalanced(code, i, "[", "]")
    else if (ch === "{") i = skipBalanced(code, i, "{", "}")
    while (i < n && /\s/.test(code[i])) i++
    if (code[i] === ";" || code[i] === ",") i++
    return i
  }

  if (info.kind === "semi") {
    let parens = 0
    let brackets = 0
    let braces = 0
    while (i < n) {
      const c = code[i]
      if (c === "(") parens++
      else if (c === ")") {
        if (parens === 0 && brackets === 0 && braces === 0) break
        parens--
      } else if (c === "[") brackets++
      else if (c === "]") {
        if (parens === 0 && brackets === 0 && braces === 0) break
        brackets--
      } else if (c === "{") braces++
      else if (c === "}") {
        if (parens === 0 && brackets === 0 && braces === 0) break
        braces--
      } else if (c === ";" && parens === 0 && brackets === 0 && braces === 0) {
        i++
        break
      }
      i++
    }
    return i
  }

  if (info.kind === "decl") {
    let parens = 0
    let brackets = 0
    while (i < n) {
      const c = code[i]
      if (c === "(") parens++
      else if (c === ")") {
        if (parens === 0 && brackets === 0) break
        parens--
      } else if (c === "[") brackets++
      else if (c === "]") {
        if (parens === 0 && brackets === 0) break
        brackets--
      } else if (parens === 0 && brackets === 0) {
        if (c === "<") {
          const gt = findMatchingGenericClose(code, i)
          if (gt !== -1) {
            i = gt + 1
            continue
          }
        }
        if (c === ";") {
          if (info.keyword === "mod" && testMods) {
            const decl = code.slice(itemStart, i).trim()
            const modMatch = decl.match(/^(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+(?:r#)?([a-zA-Z_][a-zA-Z0-9_]*)$/)
            if (modMatch) testMods.push({ name: modMatch[1], path: pathOverride, inlineStack })
          }
          i++
          break
        }
        if (c === "{") {
          const closeIdx = skipBalanced(code, i, "{", "}")
          if (info.keyword === "mod" && testMods) {
            const decl = code.slice(itemStart, i).trim()
            const modMatch = decl.match(/^(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+(?:r#)?([a-zA-Z_][a-zA-Z0-9_]*)$/)
            if (modMatch) {
              const nextStack = [...inlineStack, { name: modMatch[1], explicitPath: pathOverride }]
              collectExternalModsInTestBlock(code.slice(i + 1, closeIdx - 1), strings, nextStack, testMods)
            }
          }
          i = closeIdx
          break
        }
        if (c === "}") break
      }
      i++
    }
    return i
  }

  // Field, enum variant, parameter, match arm, or expression.
  let parens = 0
  let brackets = 0
  let braces = 0
  let sawFatArrow = false
  while (i < n) {
    const c = code[i]
    if (c === "(") parens++
    else if (c === ")") {
      if (parens === 0 && brackets === 0 && braces === 0) break
      parens--
    } else if (c === "[") brackets++
    else if (c === "]") {
      if (parens === 0 && brackets === 0 && braces === 0) break
      brackets--
    } else if (c === "{") braces++
    else if (c === "}") {
      if (parens === 0 && brackets === 0 && braces === 0) break
      braces--
      if (parens === 0 && brackets === 0 && braces === 0 && sawFatArrow) {
        i++
        let ws = i
        while (ws < n && /\s/.test(code[ws])) ws++
        if (readWord(code, ws).word === "else") {
          continue
        }
        i = ws
        if (code[i] === ",") i++
        break
      }
    } else if (parens === 0 && brackets === 0 && braces === 0) {
      if (c === "<") {
        const gt = findMatchingGenericClose(code, i)
        if (gt !== -1) {
          i = gt + 1
          continue
        }
      }
      if (c === "=" && code[i + 1] === ">") {
        sawFatArrow = true
        i += 2
        let afterArrow = i
        while (afterArrow < n && /\s/.test(code[afterArrow])) afterArrow++
        const armKind = classifyItemKind(code, afterArrow).kind
        if (armKind === "if" || armKind === "ctrl" || armKind === "block") {
          return skipRustItem(code, afterArrow, null, strings, inlineStack, testMods)
        }
        continue
      }
      if (c === "," || c === ";") {
        i++
        break
      }
    }
    i++
  }
  return i
}

function stripRustCfgTestBlocks(code, strings, externalMods, inlineStack = []) {
  let out = ""
  let i = 0
  const n = code.length
  const braceStack = [] // entries: { modName: string | null }
  let prevNonWs = ""
  let pendingInlineModPath = null

  while (i < n) {
    if (code[i] === "{") {
      const before = out.slice(-120)
      const modMatch = before.match(/(?:^|[;{}\]])\s*(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+(?:r#)?([a-zA-Z_][a-zA-Z0-9_]*)\s*$/)
      braceStack.push({
        modEntry: modMatch ? { name: modMatch[1], explicitPath: pendingInlineModPath } : null,
      })
      pendingInlineModPath = null
      out += "{"
      prevNonWs = "{"
      i++
      continue
    }
    if (code[i] === "}") {
      if (braceStack.length > 0) braceStack.pop()
      pendingInlineModPath = null
      out += "}"
      prevNonWs = "}"
      i++
      continue
    }

    if (code[i] === "#") {
      let j = i + 1
      while (j < n && /\s/.test(code[j])) j++
      if (code[j] === "!") {
        const innerAttr = readBalancedAttr(code, j)
        if (innerAttr) {
          const cfgMatch = innerAttr.inner.trim().match(/^cfg\s*\(([\s\S]*)\)$/)
          if (cfgMatch && isTestOnlyCfgExpr(cfgMatch[1])) {
            if (braceStack.length === 0) {
              if (externalMods) externalMods.innerTestOnly = true
              collectExternalModsInTestBlock(code.slice(innerAttr.end), strings, inlineStack, externalMods?.test)
              return ""
            }
            const blockStart = innerAttr.end
            let depth = 1
            let k = blockStart
            while (k < n && depth > 0) {
              if (code[k] === "{") depth++
              else if (code[k] === "}") depth--
              k++
            }
            const innerModStack = [
              ...inlineStack,
              ...braceStack.map((b) => b.modEntry).filter(Boolean),
            ]
            collectExternalModsInTestBlock(
              code.slice(blockStart, depth === 0 ? k - 1 : k),
              strings,
              innerModStack,
              externalMods?.test,
            )
            i = depth === 0 ? k - 1 : n
            out += " "
            continue
          }
          out += code.slice(i, innerAttr.end)
          prevNonWs = "]"
          i = innerAttr.end
          continue
        }
      }

      const firstAttr = readBalancedAttr(code, i)
      if (firstAttr) {
        const groupStart = i
        const attrs = [firstAttr]
        i = firstAttr.end
        while (i < n) {
          let ws = i
          while (ws < n && /\s/.test(code[ws])) ws++
          if (code[ws] !== "#") {
            i = ws
            break
          }
          const nextAttr = readBalancedAttr(code, ws)
          if (!nextAttr) {
            i = ws
            break
          }
          attrs.push(nextAttr)
          i = nextAttr.end
        }
        while (i < n && /\s/.test(code[i])) i++

        let pathOverride = null
        let testOnly = false
        for (const attr of attrs) {
          if (isTestOnlyAttr(attr.inner)) testOnly = true
          const p = parsePathAttr(attr.inner, strings)
          if (p !== null) pathOverride = p
        }

        const currentInlineStack = [
          ...inlineStack,
          ...braceStack.map((b) => b.modEntry).filter(Boolean),
        ]

        if (testOnly) {
          pendingInlineModPath = null
          i = skipRustItem(code, i, pathOverride, strings, currentInlineStack, externalMods?.test)
          out += " "
          continue
        }

        const modSlice = code.slice(i)
        const extMatch = modSlice.match(/^(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+(?:r#)?([a-zA-Z_][a-zA-Z0-9_]*)\s*;/)
        if (extMatch) {
          pendingInlineModPath = null
          if (externalMods?.prod) {
            externalMods.prod.push({ name: extMatch[1], path: pathOverride, inlineStack: currentInlineStack })
          }
          out += code.slice(groupStart, i + extMatch[0].length)
          prevNonWs = ";"
          i += extMatch[0].length
          continue
        }
        pendingInlineModPath = pathOverride
        out += code.slice(groupStart, i)
        prevNonWs = "]"
        continue
      }
    }

    if (
      externalMods?.prod &&
      (prevNonWs === "" || prevNonWs === ";" || prevNonWs === "{" || prevNonWs === "}" || prevNonWs === "]") &&
      (code[i] === "m" || code[i] === "p")
    ) {
      const extMatch = code
        .slice(i)
        .match(/^(?:pub(?:\s*\([^)]*\))?\s+)?mod\s+(?:r#)?([a-zA-Z_][a-zA-Z0-9_]*)\s*;/)
      if (extMatch) {
        pendingInlineModPath = null
        const currentInlineStack = [
          ...inlineStack,
          ...braceStack.map((b) => b.modEntry).filter(Boolean),
        ]
        externalMods.prod.push({ name: extMatch[1], path: null, inlineStack: currentInlineStack })
        out += extMatch[0]
        prevNonWs = ";"
        i += extMatch[0].length
        continue
      }
    }

    const ch = code[i]
    if (!/\s/.test(ch)) {
      prevNonWs = ch
      if (ch === ";") pendingInlineModPath = null
    }
    out += ch
    i++
  }

  return out
}

/**
 * Strip Rust comments, string/raw-string/char literals (preserving lifetimes),
 * and test-only items (`#[cfg(...test...)]`, `#[test]`, `#[*::test]`).
 */
export function stripRustNonCode(src, externalMods) {
  const { out, strings } = stripRustLiterals(src)
  return stripRustCfgTestBlocks(out, strings, externalMods)
}

function collectGroupedCrateRoots(body, validDomains, found) {
  let i = 0
  const n = body.length
  let token = ""
  while (i < n) {
    const ch = body[i]
    if (ch === "{") {
      const head = token.trim().match(/^(?:r#)?([a-zA-Z_][a-zA-Z0-9_]*)/)?.[1]
      let depth = 1
      const start = i + 1
      i++
      while (i < n && depth > 0) {
        if (body[i] === "{") depth++
        else if (body[i] === "}") depth--
        i++
      }
      const inner = body.slice(start, i - 1)
      if (head) {
        if (validDomains.has(head)) found.add(head)
      } else {
        collectGroupedCrateRoots(inner, validDomains, found)
      }
      token = ""
      continue
    }
    if (ch === ",") {
      const head = token.trim().match(/^(?:r#)?([a-zA-Z_][a-zA-Z0-9_]*)/)?.[1]
      if (head && validDomains.has(head)) found.add(head)
      token = ""
      i++
      continue
    }
    token += ch
    i++
  }
  const head = token.trim().match(/^(?:r#)?([a-zA-Z_][a-zA-Z0-9_]*)/)?.[1]
  if (head && validDomains.has(head)) found.add(head)
}

export function extractRustCrateDomains(src, validDomains, externalMods) {
  const code = stripRustNonCode(src, externalMods)
  const found = new Set()

  for (const match of code.matchAll(/\bcrate\s*::\s*(?:r#)?([a-zA-Z_][a-zA-Z0-9_]*)\b/g)) {
    if (validDomains.has(match[1])) found.add(match[1])
  }

  const groupRe = /\bcrate\s*::\s*\{/g
  let m
  while ((m = groupRe.exec(code)) !== null) {
    let depth = 1
    const start = m.index + m[0].length
    let i = start
    while (i < code.length && depth > 0) {
      if (code[i] === "{") depth++
      else if (code[i] === "}") depth--
      i++
    }
    collectGroupedCrateRoots(code.slice(start, i - 1), validDomains, found)
  }

  return found
}

export function resolveChildModulePaths(parentRel, modDecl, parentFromExplicitPath = false) {
  const dir = path.posix.dirname(parentRel)
  const base = path.posix.basename(parentRel)
  const stem = base.slice(0, -3)
  const isDirModule =
    base === "mod.rs" || base === "lib.rs" || base === "main.rs" || parentFromExplicitPath
  const stack = modDecl.inlineStack ?? []

  let curDir = isDirModule ? dir : path.posix.join(dir, stem)
  for (let idx = 0; idx < stack.length; idx++) {
    const entry = stack[idx]
    if (entry.explicitPath) {
      const anchor = idx === 0 ? dir : curDir
      curDir = path.posix.normalize(path.posix.join(anchor, entry.explicitPath.replace(/\\/g, "/")))
    } else {
      curDir = path.posix.join(curDir, entry.name)
    }
  }

  if (modDecl.path) {
    const baseDir = stack.length > 0 ? curDir : dir
    const normalized = path.posix.normalize(path.posix.join(baseDir, modDecl.path.replace(/\\/g, "/")))
    if (normalized.endsWith("/mod.rs")) {
      const modDir = normalized.slice(0, -"/mod.rs".length)
      return { files: [normalized], dirPrefix: `${modDir}/` }
    }
    if (normalized.endsWith(".rs")) {
      return { files: [normalized], dirPrefix: `${normalized.slice(0, -3)}/` }
    }
    const clean = normalized.replace(/\/+$/, "")
    return { files: [clean, path.posix.join(clean, "mod.rs")], dirPrefix: `${clean}/` }
  }

  const childBase = path.posix.join(curDir, modDecl.name)
  return {
    files: [`${childBase}.rs`, path.posix.join(childBase, "mod.rs")],
    dirPrefix: `${childBase}/`,
  }
}
