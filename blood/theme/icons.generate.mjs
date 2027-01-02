// Writes icon_data.blood from the SVG icons of the Rust sources. Not needed at build time:
//   node blood/theme/icons.generate.mjs
// Each icon becomes the path of a `ui` path icon: absolute M, L, C and Z on a 24 x 24 box, with its
// stroke width and whether it is filled.
import fs from "node:fs"
import path from "node:path"

const here = import.meta.dirname
const roots = ["../../crates/rune-theme-codenomad/src", "../../packages/rune-app/src"].map((r) => path.join(here, r))
// Images rather than line icons.
const skip = /LOGO/

const files = []
const walk = (dir) => {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name)
    if (e.isDirectory()) walk(p)
    else if (p.endsWith(".rs")) files.push(p)
  }
}
roots.forEach(walk)
// Several files redraw the same icon: the shared catalogue wins, then the first file by name.
files.sort((a, b) => (path.basename(b) === "icons.rs" && path.dirname(b) === roots[0]) - (path.basename(a) === "icons.rs" && path.dirname(a) === roots[0]) || (a < b ? -1 : 1))

const text = files.map((f) => fs.readFileSync(f, "utf8"))
const shared = {}
for (const s of text) for (const m of s.matchAll(/const ([A-Z_0-9]+): &str\s*=\s*r#"([\s\S]*?)"#/g)) shared[m[1]] ??= m[2]
const icons = new Map()
for (const s of text) {
  for (const m of s.matchAll(/(?:static|const) ([A-Z_0-9]+): (?:rune::)?Icon\s*=\s*([\s\S]*?);\r?\n/g)) {
    if (skip.test(m[1]) || icons.has(m[1])) continue
    const body = m[2].match(/r#"([\s\S]*?)"#/)?.[1] ?? shared[m[2].match(/svg::(\w+)/)?.[1]]
    if (!body) continue
    icons.set(m[1], { body, view: Number(m[2].match(/view:\s*([\d.]+)/)?.[1] ?? 24) })
  }
}

// ---------------------------------------------------------------- SVG to segments

function arcToCubics(x1, y1, rx, ry, rot, large, sweep, x2, y2) {
  const phi = (rot * Math.PI) / 180
  const dx = (x1 - x2) / 2
  const dy = (y1 - y2) / 2
  const x = Math.cos(phi) * dx + Math.sin(phi) * dy
  const y = -Math.sin(phi) * dx + Math.cos(phi) * dy
  const fit = (x * x) / (rx * rx) + (y * y) / (ry * ry)
  if (fit > 1) [rx, ry] = [rx * Math.sqrt(fit), ry * Math.sqrt(fit)]
  const k = Math.sqrt(Math.max(0, (rx * rx * ry * ry - rx * rx * y * y - ry * ry * x * x) / (rx * rx * y * y + ry * ry * x * x))) * (large === sweep ? -1 : 1)
  const cx = (k * rx * y) / ry
  const cy = (-k * ry * x) / rx
  const mx = Math.cos(phi) * cx - Math.sin(phi) * cy + (x1 + x2) / 2
  const my = Math.sin(phi) * cx + Math.cos(phi) * cy + (y1 + y2) / 2
  const a0 = Math.atan2((y - cy) / ry, (x - cx) / rx)
  let turn = Math.atan2((-y - cy) / ry, (-x - cx) / rx) - a0
  if (sweep && turn < 0) turn += 2 * Math.PI
  if (!sweep && turn > 0) turn -= 2 * Math.PI
  const n = Math.ceil(Math.abs(turn) / (Math.PI / 2) - 1e-9)
  const step = turn / n
  const h = (4 / 3) * Math.tan(step / 4)
  const at = (c, s) => [mx + rx * c * Math.cos(phi) - ry * s * Math.sin(phi), my + rx * c * Math.sin(phi) + ry * s * Math.cos(phi)]
  return Array.from({ length: n }, (_, i) => {
    const [a, b] = [a0 + i * step, a0 + (i + 1) * step]
    return [at(Math.cos(a) - h * Math.sin(a), Math.sin(a) + h * Math.cos(a)), at(Math.cos(b) + h * Math.sin(b), Math.sin(b) - h * Math.cos(b)), at(Math.cos(b), Math.sin(b))].flat()
  })
}

/** An arc's two flags are one digit each and may touch the number after them. */
function numbers(s, arc) {
  const out = []
  for (let i = 0; ; ) {
    i += s.slice(i).match(/^[\s,]*/)[0].length
    if (i >= s.length) return out
    const flag = arc && [3, 4].includes(out.length % 7)
    const m = s.slice(i).match(flag ? /^[01]/ : /^[-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?/i)
    if (!m) throw new Error(`number at ${s.slice(i)}`)
    out.push(Number(m[0]))
    i += m[0].length
  }
}

/** Subpaths, each a start point and segments of 2 (line) or 6 (curve) numbers. */
function parsePath(d) {
  const out = []
  let [x, y, sx, sy, cx, cy, last] = [0, 0, 0, 0, 0, 0, ""]
  let sub
  for (const [, cmd, rest] of d.matchAll(/([a-zA-Z])([^a-zA-Z]*)/g)) {
    const low = cmd.toLowerCase()
    const rel = cmd === low
    const n = numbers(rest, low === "a")
    const size = { m: 2, l: 2, h: 1, v: 1, c: 6, s: 4, q: 4, a: 7, z: 0 }[low]
    if (size === undefined || (size ? n.length % size : n.length)) throw new Error(`path ${cmd}${rest}`)
    if (low === "z") {
      if (x !== sx || y !== sy) sub.segs.push([sx, sy])
      ;[x, y] = [sx, sy]
      sub.closed = true
      last = "z"
      continue
    }
    for (let i = 0; i < n.length; i += size) {
      const a = n.slice(i, i + size)
      if (rel) for (let j = 0; j < size; j++) if (low !== "a" || j > 4) a[j] += low === "v" || (low !== "h" && (low === "a" ? j === 6 : j % 2)) ? y : x
      if (low === "m" && i === 0) {
        ;[x, y] = [sx, sy] = a
        out.push((sub = { from: [x, y], segs: [], closed: false }))
        last = "m"
        continue
      }
      if (last === "z") out.push((sub = { from: [x, y], segs: [], closed: false }))
      let segs
      if (low === "h") segs = [[a[0], y]]
      else if (low === "v") segs = [[x, a[0]]]
      else if (low === "c") segs = [a]
      else if (low === "s") segs = [[...("cs".includes(last) && last ? [2 * x - cx, 2 * y - cy] : [x, y]), ...a]]
      else if (low === "q") segs = [[x + (2 / 3) * (a[0] - x), y + (2 / 3) * (a[1] - y), a[2] + (2 / 3) * (a[0] - a[2]), a[3] + (2 / 3) * (a[1] - a[3]), a[2], a[3]]]
      else if (low === "a") segs = arcToCubics(x, y, Math.abs(a[0]), Math.abs(a[1]), a[2], a[3], a[4], a[5], a[6])
      else segs = [a]
      sub.segs.push(...segs)
      const end = segs.at(-1)
      if (end.length === 6) [cx, cy] = [end[2], end[3]]
      ;[x, y] = end.slice(-2)
      last = low
    }
  }
  return out
}

function roundedRect(x, y, w, h, r) {
  if (!r) return parsePath(`M${x} ${y}h${w}v${h}h${-w}z`)
  return parsePath(`M${x + r} ${y}h${w - 2 * r}a${r} ${r} 0 0 1 ${r} ${r}v${h - 2 * r}a${r} ${r} 0 0 1 ${-r} ${r}h${2 * r - w}a${r} ${r} 0 0 1 ${-r} ${-r}v${2 * r - h}a${r} ${r} 0 0 1 ${r} ${-r}z`)
}

// ---------------------------------------------------------------- output

function encode({ body, view }) {
  const k = 24 / view
  const n = (v) => String(Math.round(v * k * 100) / 100)
  const stack = [{}]
  let d = ""
  let line = 0
  const filled = []
  for (const [, close, tag, raw, self] of body.matchAll(/<(\/?)(\w+)((?:"[^"]*"|[^>"])*?)(\/?)>/g)) {
    if (close) { stack.pop(); continue }
    const a = { ...stack.at(-1), ...Object.fromEntries([...raw.matchAll(/([\w-]+)="([^"]*)"/g)].map((m) => [m[1], m[2]])) }
    if (!self) stack.push(a)
    if (tag === "g") continue
    const num = (name) => Number(a[name] ?? 0)
    const pairs = () => a.points.match(/-?[\d.]+/g).join(" ")
    let subs
    if (tag === "path") subs = parsePath(a.d)
    else if (tag === "line") subs = parsePath(`M${num("x1")} ${num("y1")}L${num("x2")} ${num("y2")}`)
    else if (tag === "polyline") subs = parsePath(`M${pairs()}`)
    else if (tag === "polygon") subs = parsePath(`M${pairs()}z`)
    else if (tag === "rect") subs = roundedRect(num("x"), num("y"), num("width"), num("height"), num("rx"))
    else if (tag === "circle") subs = parsePath(`M${num("cx") - num("r")} ${num("cy")}a${num("r")} ${num("r")} 0 1 1 ${2 * num("r")} 0a${num("r")} ${num("r")} 0 1 1 ${-2 * num("r")} 0z`)
    else throw new Error(tag)
    const turned = a.transform?.match(/^rotate\((-?[\d.]+)[ ,]+([\d.]+)[ ,]+([\d.]+)\)$/)?.slice(1).map(Number)
    const shift = a.transform?.match(/^translate\((-?[\d.]+)[ ,]+(-?[\d.]+)\)$/)?.slice(1).map(Number)
    if (a.transform && !turned && !shift) throw new Error(a.transform)
    const move = (x, y) => {
      if (shift) return [x + shift[0], y + shift[1]]
      if (!turned) return [x, y]
      const r = (turned[0] * Math.PI) / 180
      return [turned[1] + (x - turned[1]) * Math.cos(r) - (y - turned[2]) * Math.sin(r), turned[2] + (x - turned[1]) * Math.sin(r) + (y - turned[2]) * Math.cos(r)]
    }
    const point = (x, y) => move(x, y).map(n).join(" ")
    const fill = a.fill !== "none"
    const stroke = (a.stroke ?? "none") !== "none"
    if (!fill && !stroke) continue
    // One icon, one stroke width, and it is filled whole or not at all.
    filled.push(fill)
    if (stroke) {
      const width = Math.round(Number(a["stroke-width"] ?? 1) * k * 100) / 100
      if (line && line !== width) throw new Error(`two stroke widths: ${line} and ${width}`)
      line = width
    }
    for (const s of subs) {
      d += `M${point(...s.from)}`
      // A lone point still shows as a dot of the stroke's width.
      if (!s.segs.length) d += `L${point(...s.from)}`
      for (const g of s.segs) d += (g.length === 2 ? "L" : "C") + Array.from({ length: g.length / 2 }, (_, i) => point(g[2 * i], g[2 * i + 1])).join(" ")
      if (s.closed) d += "Z"
    }
  }
  if (filled.some((f) => f !== filled[0])) throw new Error("filled and unfilled shapes in one icon")
  return { d, line, fill: filled[0] ?? false }
}

const names = [...icons.keys()].sort()
const drawn = names.map((name) => {
  try { return encode(icons.get(name)) } catch (e) { throw new Error(`${name}: ${e.message}`, { cause: e }) }
})
const variant = (n) => n.toLowerCase().replace(/(^|_)([a-z0-9])/g, (_, __, c) => c.toUpperCase())
const wrap = (xs, n) => Array.from({ length: Math.ceil(xs.length / n) }, (_, i) => "    " + xs.slice(i * n, (i + 1) * n).join(", ")).join(",\n")
fs.writeFileSync(
  path.join(here, "icon_data.blood"),
  `// Generated by icons.generate.mjs from the Rust sources. Do not edit.
namespace cn.theme

/// The line icons, named as in Lucide.
@derive(Copy, Eq, Show)
pub enum Icon {
${wrap(names.map(variant), 8)}
}

/// Every icon, in the order of the enum.
pub const ICONS: [Icon; ${names.length}] = [
${wrap(names.map((n) => "." + variant(n)), 8)}
]

/// Each icon's path, on a 24 by 24 box.
const ICON_PATHS: [str; ${names.length}] = [
${wrap(drawn.map((x) => JSON.stringify(x.d)), 1)}
]

/// Each icon's stroke width on that box; 0 for a filled shape without an outline.
const ICON_LINES: [f32; ${names.length}] = [
${wrap(drawn.map((x) => (Number.isInteger(x.line) ? x.line + ".0" : String(x.line))), 16)}
]

const ICON_FILLS: [bool; ${names.length}] = [
${wrap(drawn.map((x) => String(x.fill)), 16)}
]
`,
)
console.log(names.length, "icons,", drawn.reduce((n, x) => n + x.d.length, 0), "bytes of paths")
