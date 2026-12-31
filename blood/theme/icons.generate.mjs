// Writes icon_data.blood from the SVG icons of the Rust sources. Not needed at build time:
//   node blood/theme/icons.generate.mjs
// Each icon becomes lines, curves and circles for `ui.canvas`, and triangles for its filled shapes,
// on a 24 x 24 box in hundredths.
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

// ---------------------------------------------------------------- filled shapes to triangles

const cross = (a, b, c) => (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
const area = (p) => p.reduce((s, a, i) => s + a[0] * p[(i + 1) % p.length][1] - p[(i + 1) % p.length][0] * a[1], 0) / 2

function flatten(sub, steps) {
  const pts = [sub.from]
  for (const s of sub.segs) {
    const p = pts.at(-1)
    if (s.length === 2) pts.push(s)
    else
      for (let i = 1; i <= steps; i++) {
        const t = i / steps
        const u = 1 - t
        pts.push([0, 1].map((k) => u ** 3 * p[k] + 3 * u * u * t * s[k] + 3 * u * t * t * s[2 + k] + t ** 3 * s[4 + k]))
      }
  }
  return pts.filter((p, i) => i === 0 || Math.hypot(p[0] - pts[i - 1][0], p[1] - pts[i - 1][1]) > 1e-4).filter((p, i, a) => i === 0 || i < a.length - 1 || Math.hypot(p[0] - a[0][0], p[1] - a[0][1]) > 1e-4)
}

const inside = (p, poly) => {
  let hit = false
  poly.forEach((a, i) => {
    const b = poly[(i + 1) % poly.length]
    if (a[1] > p[1] !== b[1] > p[1] && p[0] < ((b[0] - a[0]) * (p[1] - a[1])) / (b[1] - a[1]) + a[0]) hit = !hit
  })
  return hit
}

function triangulate(subs, steps) {
  const polys = subs.map((s) => flatten(s, steps)).filter((p) => p.length > 2)
  const depth = polys.map((p) => polys.filter((q) => q !== p && inside(p[0], q)).length)
  const tris = []
  polys.forEach((outer, i) => {
    if (depth[i] % 2) return
    let ring = area(outer) < 0 ? outer.toReversed() : outer
    const holes = polys.filter((h, j) => depth[j] === depth[i] + 1 && inside(h[0], outer)).map((h) => (area(h) > 0 ? h.toReversed() : h))
    holes.sort((a, b) => Math.max(...b.map((p) => p[0])) - Math.max(...a.map((p) => p[0])))
    for (const hole of holes) {
      // Bridge the hole's rightmost point to the nearest corner it can see.
      const h = hole.reduce((best, p, k) => (p[0] > hole[best][0] ? k : best), 0)
      const blocked = (a, b) => ring.some((p, k) => { const q = ring[(k + 1) % ring.length]; return cross(a, b, p) * cross(a, b, q) < -1e-9 && cross(p, q, a) * cross(p, q, b) < -1e-9 })
      const at = ring.map((p, k) => [Math.hypot(p[0] - hole[h][0], p[1] - hole[h][1]), k]).sort((a, b) => a[0] - b[0]).find(([, k]) => !blocked(hole[h], ring[k]))[1]
      ring = [...ring.slice(0, at + 1), ...hole.slice(h), ...hole.slice(0, h + 1), ...ring.slice(at)]
    }
    while (ring.length > 3) {
      const k = ring.findIndex((b, k) => {
        const a = ring[(k + ring.length - 1) % ring.length]
        const c = ring[(k + 1) % ring.length]
        if (cross(a, b, c) < 1e-9) return false
        return !ring.some((p) => p !== a && p !== b && p !== c && cross(a, b, p) > 1e-9 && cross(b, c, p) > 1e-9 && cross(c, a, p) > 1e-9)
      })
      if (k < 0) {
        const flat = ring.findIndex((b, k) => Math.abs(cross(ring[(k + ring.length - 1) % ring.length], b, ring[(k + 1) % ring.length])) < 1e-6)
        if (flat < 0) throw new Error("no ear")
        ring.splice(flat, 1)
        continue
      }
      tris.push([ring[(k + ring.length - 1) % ring.length], ring[k], ring[(k + 1) % ring.length]])
      ring.splice(k, 1)
    }
    if (cross(...ring) > 1e-9) tris.push(ring)
  })
  return tris
}

// ---------------------------------------------------------------- output

const LINE = 0, CURVE = 1, CIRCLE = 2, TRIANGLE = 3
const same = (a, b) => a[0] === b[0] && a[1] === b[1]
function encode({ body, view }) {
  const out = []
  const k = 2400 / view
  const q = (v) => Math.round(v * k)
  const stack = [{}]
  for (const [, close, tag, raw, self] of body.matchAll(/<(\/?)(\w+)((?:"[^"]*"|[^>"])*?)(\/?)>/g)) {
    if (close) { stack.pop(); continue }
    const a = { ...stack.at(-1), ...Object.fromEntries([...raw.matchAll(/([\w-]+)="([^"]*)"/g)].map((m) => [m[1], m[2]])) }
    if (!self) stack.push(a)
    if (tag === "g") continue
    const num = (n) => Number(a[n] ?? 0)
    const pairs = () => (a.points.match(/-?[\d.]+/g)).join(" ")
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
    subs = subs.map((s) => ({ ...s, from: move(...s.from), segs: s.segs.map((g) => Array.from({ length: g.length / 2 }, (_, i) => move(g[2 * i], g[2 * i + 1])).flat()) }))
    if (a.fill !== "none") {
      let tris
      for (const steps of [8, 6, 4, 3]) if ((tris = triangulate(subs, steps)).length <= 128) break
      const edges = {}
      const key = (p, r) => [p, r].map((c) => c.map(q).join()).sort().join(" ")
      for (const t of tris) for (let e = 0; e < 3; e++) edges[key(t[e], t[(e + 1) % 3])] = (edges[key(t[e], t[(e + 1) % 3])] ?? 0) + 1
      for (const t of tris) {
        // Edges two triangles share must not be softened, or the seam shows.
        const flags = [0, 1, 2].reduce((f, e) => f | (edges[key(t[e], t[(e + 1) % 3])] > 1 ? 1 << e : 0), 0)
        out.push(TRIANGLE, flags, ...t.flatMap((p) => p.map(q)))
      }
    }
    if ((a.stroke ?? "none") !== "none") {
      const width = Math.round(Number(a["stroke-width"] ?? 1) * k)
      if (tag === "circle") out.push(CIRCLE, width, q(num("cx")), q(num("cy")), q(num("r")))
      else
        for (const s of subs) {
          let p = s.from
          if (!s.segs.length) out.push(LINE, width, q(p[0]), q(p[1]), q(p[0]) + 1, q(p[1]))
          for (const g of s.segs) {
            const end = g.slice(-2)
            if (!same(p, end)) out.push(g.length === 2 ? LINE : CURVE, width, q(p[0]), q(p[1]), ...g.map(q))
            p = end
          }
        }
    }
  }
  return out
}

const names = [...icons.keys()].sort()
const data = []
const at = [0]
for (const n of names) {
  try { data.push(...encode(icons.get(n))) } catch (e) { throw new Error(`${n}: ${e.message}`, { cause: e }) }
  at.push(data.length)
}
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

/// Where each icon starts in \`ICON_DATA\`.
const ICON_AT: [u16; ${at.length}] = [
${wrap(at, 24)}
]

const ICON_DATA: [i16; ${data.length}] = [
${wrap(data, 32)}
]
`,
)
console.log(names.length, "icons,", data.length, "numbers")
