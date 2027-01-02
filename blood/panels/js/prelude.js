// What a panel script sees: `require`, `@rune/ui`, `@rune/signal` and the `@codenomad` its permissions allow.
// One message in (`enter`), one out (`flush`). The host checks every call again: nothing here is a barrier.
(function (compile, runeSource) {
"use strict";
const { stringify, parse } = JSON;
const { isArray } = Array;
const rt = {};
let now = 0, nextId = 1, dirty = false, answer, failure = null;
let drawn, calls = [], logs = [], handlers = [], held = [];
const sched = new Map(), pending = new Map();

// ---- What rune.js asks its host: 0 defer, 1 delay, 2 wait, 3 cancel, 4 report, 5 console ----
const show = (v) => typeof v === "string" ? v : v instanceof Error ? `${v.name}: ${v.message}` : typeof v === "object" && v !== null ? (() => { try { return stringify(v); } catch { return String(v); } })() : String(v);
function host(op, a, b) {
  if (op === 3) { sched.delete(a); return; }
  if (op === 4) { logs.push(["error", String(a)]); failure ??= String(a); return; }
  if (op === 5) { logs.push([["info", "warn", "error"][a], b.map(show).join(" ")]); return; }
  const id = nextId++, wait = op === 0 ? 0 : a * 1000, fn = op === 0 ? a : b;
  sched.set(id, { at: now + wait, from: now, fn, wait: op === 2 });
  return id;
}
Object.assign(rt, compile("rune.js", runeSource)().__rune_prelude_init(host));

// As in PsychoScript, no text becomes code: `eval` and every function constructor refuse.
const refuse = function Function() { throw new TypeError("code from text is not available"); };
refuse.prototype = Function.prototype;
for (const f of [function () {}, async function () {}, function* () {}, async function* () {}]) {
  Object.defineProperty(Object.getPrototypeOf(f), "constructor", { value: refuse, writable: false, configurable: false });
}
Object.defineProperty(globalThis, "Function", { value: refuse, writable: false, configurable: false });
delete globalThis.eval;

// ---- @rune/ui: nodes are plain records, written out after the render ----
class Node { constructor(k, p, c, t) { this.k = k; this.p = p; this.c = c; this.t = t; } }
const props = (v) => v !== null && typeof v === "object" && !isArray(v) && !(v instanceof Node);
const ui = Object.create(null);
// (props?, own props?, children?)
const container = (k) => (...a) => {
  const p = {}; let i = 0;
  while (i < a.length && (props(a[i]) || (a[i] == null && i + 1 < a.length))) Object.assign(p, a[i++]);
  return new Node(k, p, a[i]);
};
// (text?, props?, own props?, children?)
const host_node = (k) => (...a) => {
  const t = typeof a[0] === "string" || typeof a[0] === "number" ? String(a.shift()) : undefined;
  const n = container(k)(...a); n.t = t; return n;
};
for (const k of ["row", "col", "box", "spacer"]) ui[k] = container(k);
ui.text = (content, ...a) => {
  const p = {}; let i = 0;
  while (i < a.length && (props(a[i]) || (a[i] == null && i === 0))) Object.assign(p, a[i++]);
  const fill = a.slice(i);
  let t = content == null ? "" : String(content);
  if (fill.length) t = t.replace(/\{(\d+)\}/g, (m, n) => n >= 1 && n <= fill.length ? String(fill[n - 1]) : m);
  return new Node("text", p, undefined, t);
};
ui.rich = (runs, p) => {
  if (!isArray(runs)) throw new Error("ui.rich needs an array");
  return new Node("rich", { ...p, runs: runs.filter((r) => r != null && r !== false).map((r) => props(r) ? { ...r, text: String(r.text ?? "") } : { text: String(r) }) });
};
ui.hex = (s) => { if (!/^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/i.test(s)) throw new Error(`ui.hex: bad colour ${s}`); return s; };

let memo = new Map(), kept = new Map(), eachSeq = 0, look = "", ranges = {};
function remember(key, version, build) {
  const v = stringify([version, look]);
  let hit = memo.get(key);
  if (!hit || hit.v !== v) hit = { v, node: build() };
  kept.set(key, hit);
  return hit.node;
}
const pick = (by, item, i) => typeof by === "function" ? by(item, i) : item?.[by];
const keyed = (node, key) => {
  const list = flat(node, []);
  const n = list.length === 1 && list[0] instanceof Node ? list[0] : new Node("col", {}, list);
  return n.p.key === undefined ? new Node(n.k, { ...n.p, key }, n.c, n.t) : n;
};
ui.each = (items, key, version, build) => {
  if (!isArray(items) || typeof build !== "function") throw new Error("ui.each needs items (array), a key and a version (field names or functions) and a build function");
  if (items.length > 100000) throw new Error(`ui.each: too many items (${items.length}; max 100000)`);
  const seq = eachSeq++;
  return items.map((item, i) => {
    const k = pick(key, item, i);
    if (typeof k !== "string" && typeof k !== "number") throw new Error(`ui.each: item ${i}'s key must be a string or a number`);
    return keyed(remember(`each:${seq}:${k}`, pick(version, item, i), () => build(item, i)), `each:${seq}:${k}`);
  });
};
let lists = 0;
ui.virtualList = (p) => {
  if (!props(p)) throw new Error("ui.virtualList needs a props object");
  const { renderRow, rowKey, rowVersions, version, ...rest } = p;
  const count = Number(p.count);
  if (!(count >= 0 && count <= 1e6)) throw new Error("ui.virtualList count must be 0..1000000");
  if (typeof renderRow !== "function") throw new Error("ui.virtualList needs renderRow");
  const key = String(p.key ?? `list:${lists++}`), [a, b] = ranges[key] ?? [0, 40], rows = [];
  for (let i = Math.max(0, Math.min(a, count - 1)); i < Math.min(b, count); i++) {
    const id = String(rowKey ? rowKey(i) : i);
    rows.push(new Node("item", { key: id, index: i }, rowVersions
      ? remember(`list:${key}:${id}`, [version ?? null, rowVersions[i] ?? null], () => renderRow(i)) : renderRow(i)));
  }
  return new Node("list", { ...rest, key, count: Math.floor(count) }, rows);
};
const view = {
  get dark() { return look[0] === "1"; }, get reducedMotion() { return look[1] === "1"; },
  Memo(key, version, build) {
    if (typeof key !== "string" && typeof key !== "number") throw new Error("view.Memo key must be a string or number");
    return keyed(remember(`memo:${key}`, version, build), String(key));
  },
  Handler: (fn) => fn,
};

function flat(x, out) {
  if (x == null || x === false || x === true) return out;
  if (isArray(x)) { for (const y of x) flat(y, out); return out; }
  if (!(x instanceof Node) && typeof x !== "string" && typeof x !== "number") throw new Error(`a child must be a ui node or text, got ${typeof x}`);
  out.push(x);
  return out;
}
function write(x) {
  if (!(x instanceof Node)) return { k: "text", p: {}, t: String(x) };
  const p = {};
  for (const k of Object.keys(x.p)) {
    const v = x.p[k];
    if (typeof v === "function") { p[k] = { $: handlers.length }; handlers.push(v); } else if (v != null) p[k] = v;
  }
  return { k: x.k, p, t: x.t, c: flat(x.c, []).map(write) };
}
function render(name, m) {
  look = `${m.dark ? 1 : 0}${m.reduced ? 1 : 0}`; eachSeq = 0; lists = 0; kept = new Map();
  const fn = exported(name), made = fn ? fn.call(rt.exports, view) : null;
  // The tree on screen may still send an event while its successor is drawn.
  held = handlers; handlers = []; gen++;
  const tree = flat(made, []).map(write);
  memo = kept;
  return { gen, tree };
}
let gen = 0;

// ---- Modules ----
const modules = new Map(), builtin = new Map(), loaded = new Map(), loading = [];
const EXT = [".js", ".ts", ".tsx", ".jsx", ".json"];
function resolve(from, spec) {
  const self = spec.startsWith("@self/");
  if (!self && !/^\.\.?\//.test(spec)) throw new Error(`module not found: ${stringify(spec)}`);
  const parts = self ? [] : from.split("/").slice(0, -1);
  for (const s of (self ? spec.slice(6) : spec).split("/")) {
    if (s === "" || s === ".") continue;
    if (s === "..") { if (!parts.length) throw new Error(`require path escapes script folder: ${stringify(spec)}`); parts.pop(); } else parts.push(s);
  }
  const base = parts.join("/"), stem = base.replace(/\.jsx?$/, "");
  for (const p of [base, ...(stem !== base ? EXT.map((e) => stem + e) : EXT.map((e) => base + e))]) if (modules.has(p)) return p;
  throw new Error(`module not found: ${stringify(spec)}`);
}
function load(path) {
  const seen = loaded.get(path);
  if (seen) { if (seen.error) throw seen.error; return seen.value; }
  if (loading.includes(path)) throw new Error(`require cycle: ${[...loading, path].join(" -> ")}`);
  loading.push(path);
  const slot = {};
  try {
    const source = modules.get(path);
    if (path.endsWith(".json")) slot.value = parse(source);
    else {
      const module = { exports: {} };
      const jsx = rt.makeJsx(ui, null, true);
      const returned = compile(path, source)((spec) => builtin.get(spec) ?? load(resolve(path, String(spec))), module, module.exports, jsx.h, jsx.Fragment);
      slot.value = returned !== undefined ? returned : module.exports;
    }
  } catch (e) { slot.error = e; throw e; } finally { loading.pop(); loaded.set(path, slot); }
  return slot.value;
}
const exported = (name) => { const f = rt.exports?.[name]; return typeof f === "function" ? f : null; };

// ---- @codenomad ----
const signals = new Map();
const signal = (name) => { const s = rt.signal(); signals.set(name, s); return s.signal; };
let context = {}, words = {};
const two = (n) => String(n).padStart(2, "0");
function formatTime(ms, style = "medium") {
  if (typeof ms !== "number") throw new TypeError("formatTime expects a numeric timestamp");
  if (!Number.isFinite(ms) || (style === "relative" && ms < 1)) return "";
  ms = Math.trunc(ms);
  if (style === "relative") {
    const m = Math.floor(Math.max(0, Date.now() - ms) / 60000), h = Math.floor(m / 60), d = Math.floor(h / 24);
    return d ? words.days.replace("{count}", d) : h ? words.hours.replace("{count}", h) : m ? words.minutes.replace("{count}", m) : words.now;
  }
  const t = new Date(ms);
  if (Number.isNaN(t.getTime())) return "";
  const Y = String(t.getFullYear()).padStart(4, "0"), M = two(t.getMonth() + 1), D = two(t.getDate()), h = t.getHours(), m = two(t.getMinutes()), hm = `${two(h)}:${m}`;
  if (style === "time") return hm;
  if (style === "date") return `${D}/${M}/${Y}`;
  if (ms === 0) return "";
  switch (context.locale) {
    case "en": return `${M}/${D}/${Y}, ${two((h + 11) % 12 + 1)}:${m} ${h < 12 ? "AM" : "PM"}`;
    case "es": case "pt-BR": return `${D}/${M}/${Y}, ${hm}`;
    case "ru": case "he": case "de": return `${D}.${M}.${Y}, ${hm}`;
    case "tr": return `${D}.${M}.${Y} ${hm}`;
    case "ja": case "zh-Hans": return `${Y}/${M}/${D} ${hm}`;
    case "ne": return `${Y}-${M}-${D}, ${hm}`.replace(/\d/g, (c) => String.fromCharCode(0x966 + Number(c)));
    default: return `${D}/${M}/${Y} ${hm}`;
  }
}
function boot(m) {
  context = m.context; words = m.words;
  for (const [path, source] of m.modules) modules.set(path, source);
  for (const k of m.nodes) ui[k] = host_node(k);
  const { field } = ui;
  ui.field = (...a) => { const n = field(...a); if (typeof n.p.key !== "string") throw new Error("ui.field needs a key"); return n; };
  const api = { context: () => ({ ...context }), contextChanged: signal("context"), formatTime };
  for (const [space, name] of m.methods) {
    (api[space] ??= {})[name] = rt.asyncFn((settle, input) => {
      const id = nextId++;
      pending.set(id, settle);
      calls.push({ id, method: `${space}.${name}`, input: input === undefined || typeof input === "function" ? null : input });
    });
  }
  for (const space of m.signals) if (api[space]) api[space].changed = signal(space);
  builtin.set("@codenomad", api); builtin.set("@rune/ui", ui); builtin.set("@rune/signal", { new: rt.scriptSignal });
  for (const k of ["task", "console", "setTimeout", "clearTimeout", "setInterval", "clearInterval", "AbortController", "AbortSignal"]) globalThis[k] = rt[k];
  const jsx = rt.makeJsx(ui, null, true); ui.h = jsx.h; ui.Fragment = jsx.Fragment;
  rt.exports = load(m.entry);
}

const ops = {
  boot,
  render(m) { drawn = render(m.name, m); },
  event(m) {
    const fn = (m.gen === gen ? handlers : m.gen === gen - 1 ? held : [])[m.id];
    if (fn) { dirty = true; rt.runTask(fn, m.event); }
  },
  call(m) { const f = exported(m.name); if (!f) throw new Error(`no function ${m.name}`); dirty = true; rt.runTask((...a) => f.apply(rt.exports, a), ...m.args); },
  query(m) { const f = exported(m.name); return f ? { value: f.apply(rt.exports, m.args) ?? null } : { missing: true }; },
  settle(m) { const f = pending.get(m.id); if (f) { pending.delete(m.id); dirty = true; f(m.ok, m.ok ? m.value : new Error(m.value)); } },
  context(m) { context = m.value; dirty = true; signals.get("context").fire({ ...context }); },
  // The rows a list shows, by list key: { key: [first, end] }.
  ranges(m) { Object.assign(ranges, m.value); dirty = true; },
  signal(m) { const s = signals.get(m.name); if (s) { dirty = true; s.fire(...m.args); } },
  tick() {
    for (const [id, t] of [...sched].sort((a, b) => a[1].at - b[1].at)) if (t.at <= now && sched.delete(id)) { dirty = true; t.wait ? t.fn((now - t.from) / 1000) : t.fn(); }
  },
};
return {
  enter(text) { const m = parse(text); now = m.now; answer = undefined; answer = ops[m.op](m); },
  flush(error) {
    // The input a call sends is written here, once: a getter or a proxy cannot answer twice.
    const sent = [];
    for (const c of calls) { let input = null; try { input = parse(stringify(c.input) ?? "null"); } catch (e) { pending.get(c.id)?.(false, e); pending.delete(c.id); continue; } sent.push({ ...c, input }); }
    let wake = null;
    for (const t of sched.values()) if (wake === null || t.at < wake) wake = t.at;
    const out = stringify({ answer: error === undefined ? answer : undefined, drawn: error === undefined ? drawn : undefined, error: error ?? undefined, task: failure ?? undefined, calls: sent, logs, wake, dirty });
    calls = []; logs = []; dirty = false; failure = null; answer = drawn = undefined;
    return out;
  },
};
})
