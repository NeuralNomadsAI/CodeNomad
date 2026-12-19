import { describe, expect, test } from "bun:test"
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"
import {
  MAX_SOURCE_LINES,
  MAX_TEST_LINES,
  collectMetrics,
  compareAgainstBaseline,
  countLines,
  extractMissionsGlobals,
  extractRustCrateDomains,
  isTestOnlyCfgExpr,
  isTestPath,
} from "./check-structure.mjs"

function write(root, rel, content) {
  const full = path.join(root, rel)
  mkdirSync(path.dirname(full), { recursive: true })
  writeFileSync(full, content, "utf8")
  return rel
}

describe("check-structure ratchet", () => {
  test("classifies test paths accurately and counts newline-terminated lines without off-by-one", () => {
    expect(isTestPath("crates/codenomad-client/src/http/attestation.rs")).toBe(false)
    expect(isTestPath("packages/server-rs/src/opencode/proxy/shell_proxy_tests/mod.rs")).toBe(true)
    expect(isTestPath("packages/server-rs/src/git/tests_regressions.rs")).toBe(true)
    expect(isTestPath("packages/server-rs/src/files/tests_http.rs")).toBe(true)
    expect(isTestPath("packages/opencode-plugins/src/workspaces/__tests__/probe.ts")).toBe(true)
    expect(isTestPath("packages/rune-app/src/chat/tests/mod.rs")).toBe(true)
    expect(isTestPath("packages/opencode-plugins/src/missions-v3/autonomy.test.ts")).toBe(true)
    expect(countLines(Buffer.from(""))).toBe(0)
    expect(countLines(Buffer.from("a\nb\n"))).toBe(2)
    expect(countLines(Buffer.from("a\nb"))).toBe(2)
    expect(countLines(Buffer.from("fn f() {}\n".repeat(MAX_SOURCE_LINES)))).toBe(MAX_SOURCE_LINES)
  })

  test("evaluates Rust cfg predicates accurately for mixed, negated, and empty expressions", () => {
    expect(isTestOnlyCfgExpr("test")).toBe(true)
    expect(isTestOnlyCfgExpr("any()")).toBe(true)
    expect(isTestOnlyCfgExpr("any(test, any())")).toBe(true)
    expect(isTestOnlyCfgExpr('all(test, target_arch = "wasm32")')).toBe(true)
    expect(isTestOnlyCfgExpr("any(test, all(test, windows))")).toBe(true)
    expect(isTestOnlyCfgExpr("not(not(test))")).toBe(true)
    expect(isTestOnlyCfgExpr("all()")).toBe(false)
    expect(isTestOnlyCfgExpr("not(test)")).toBe(false)
    expect(isTestOnlyCfgExpr("not(all(test, windows))")).toBe(false)
    expect(isTestOnlyCfgExpr("any(not(mobile), test)")).toBe(false)
    expect(isTestOnlyCfgExpr('any(target_arch = "wasm32", test)')).toBe(false)
  })

  test("handles Rust control-flow cfg(test), generic fields, consecutive mods, inner #![cfg(test)], and #[path]", () => {
    const domains = new Set(["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta"])
    const src = `
      #![deny(unsafe_code)]
      mod first; mod second;
      mod outer { mod shared; }
      #[cfg(unix)]
      mod platform {
        #[cfg(test)]
        mod audit;
      }
      const LABEL: &str = "server";
      const RAW: &str = r#"crate::epsilon::in_raw_string "quote""#;
      const CHARS: [char; 2] = ['\\'', '\\"'];
      fn borrow<'a>(s: &'a str, #[cfg(test)] _t: crate::epsilon::E) -> &'a str { s }
      use crate:: /* comment */ alpha::A;
      use crate::{{beta::B, gamma}, delta as d};
      #[cfg(test)]
      const SMALL: bool = 1 < 2;
      #[cfg(test)]
      tokio::task_local! {
        static TEST_HOOK: crate::epsilon::E;
      }
      fn control_flow_after_cfg_if(flag: bool, event: Event) {
        #[cfg(test)]
        if flag {
          crate::epsilon::test_branch();
        }
        #[cfg(test)]
        'outer: loop {
          crate::epsilon::labeled();
          break 'outer;
        }
        #[cfg(test)]
        if !{ flag } {
          crate::epsilon::block_cond();
        }
        #[cfg(test)]
        if c == 'x' {
          crate::epsilon::char_cmp();
        }
        #[cfg(test)]
        if x == None::<Buffer<{ 2 * 4 }>> {
          crate::epsilon::turbofish();
        }
        #[cfg(test)]
        for v in { vec![1, 2] } {
          crate::epsilon::iter_block(v);
        }
        #[cfg(test)]
        if let Event::Ready { id } = event {
          crate::epsilon::probe(id);
        }
        match flag {
          #[cfg(test)]
          true => if { flag } { crate::epsilon::a(); } else { crate::epsilon::b(); }
          _ => crate::eta::keep(),
        }
      }
      #[test]
      fn bare_test<T>() where T: Copy, T: Clone {
        crate::epsilon::should_skip();
      }
      #[tokio::test(flavor = "current_thread")]
      async fn async_test() {
        crate::epsilon::also_skip();
      }
      #[cfg(any(not(mobile), test))]
      fn hybrid_prod() {
        crate::zeta::Z();
      }
      #[cfg(test)]
      fn const_generic_ret() -> Buffer<{ 2 * 4 }> {
        crate::epsilon::build()
      }
      struct Holder {
        #[cfg(test)]
        test_map: HashMap<[u8; 32], crate::epsilon::E>,
        prod: crate::theta::T,
      }
      mod inner_test {
        #![cfg(test)]
        use crate::epsilon::InnerOnly;
        mod inner_helper;
      }
      #[cfg(test)]
      mod harness {
        mod harness_helper;
      }
      #[cfg(test)]
      #[path = "sibling_test.rs"]
      mod sibling;
      #[path = "before_cfg.rs"]
      #[cfg(all(test, unix))]
      mod before_cfg;
    `
    const extMods = { test: [], prod: [] }
    expect([...extractRustCrateDomains(src, domains, extMods)].sort()).toEqual([
      "alpha",
      "beta",
      "delta",
      "eta",
      "gamma",
      "theta",
      "zeta",
    ])
    expect(extMods.prod).toEqual([
      { name: "first", path: null, inlineStack: [] },
      { name: "second", path: null, inlineStack: [] },
      { name: "shared", path: null, inlineStack: [{ name: "outer", explicitPath: null }] },
    ])
    expect(extMods.test).toEqual([
      { name: "audit", path: null, inlineStack: [{ name: "platform", explicitPath: null }] },
      { name: "inner_helper", path: null, inlineStack: [{ name: "inner_test", explicitPath: null }] },
      { name: "harness_helper", path: null, inlineStack: [{ name: "harness", explicitPath: null }] },
      { name: "sibling", path: "sibling_test.rs", inlineStack: [] },
      { name: "before_cfg", path: "before_cfg.rs", inlineStack: [] },
    ])
  })

  test("extracts TS Symbol.for globals across template regexes and typed/shorthand/spread SLOT_KEYS", () => {
    const ts = `
      const re = /^["'\`]+|["'\`]+$/g
      const tplRe = \`\${/'/.test(x)}\`
      const tpl = \`prefix \${Symbol.for("codenomad.missions.in_tpl.v1")}\`
      // Symbol.for("codenomad.missions.commented.v1")
      const doc = 'Symbol.for("codenomad.missions.in_string.v1")'
      const a = Symbol.for ("codenomad.missions.spaced.v1")
      const b = Symbol.for(\`codenomad.missions.tpl.v1\`)
    `
    expect([...extractMissionsGlobals("store.ts", ts)].sort()).toEqual([
      "store.ts:codenomad.missions.in_tpl.v1",
      "store.ts:codenomad.missions.spaced.v1",
      "store.ts:codenomad.missions.tpl.v1",
    ])

    const hub = `
      const NOTE = "codenomad.missions.unrelated.v1"
      const EXTRA = "codenomad.missions.extra.v1"
      const SLOT_KEYS: Record<string, string> = {
        "a": "codenomad.missions.slot-a.v1",
        "b": EXTRA,
        EXTRA,
        ...MORE,
      } as const
      export const key = (slot: keyof typeof SLOT_KEYS) => Symbol.for(SLOT_KEYS[slot])
    `
    expect([...extractMissionsGlobals("runtime-hub.ts", hub)].sort()).toEqual([
      "runtime-hub.ts:SLOT_KEYS...MORE",
      "runtime-hub.ts:SLOT_KEYS.EXTRA",
      "runtime-hub.ts:SLOT_KEYS.b",
      "runtime-hub.ts:codenomad.missions.slot-a.v1",
    ])

    const brokenHub = `
      const SLOT_KEYS = makeSlots()
      export const key = (slot: string) => Symbol.for(SLOT_KEYS[slot])
    `
    expect([...extractMissionsGlobals("runtime-hub.ts", brokenHub)]).toEqual([
      "runtime-hub.ts:SLOT_KEYS[slot]",
    ])

    const tsx = `export const View = () => <><span>Don't {Symbol.for("codenomad.missions.in_tsx.v1").description}</span><div>Symbol.for("codenomad.missions.doc.v1")</div></>`
    expect([...extractMissionsGlobals("view.tsx", tsx)]).toEqual([
      "view.tsx:codenomad.missions.in_tsx.v1",
    ])
  })

  test("reports a directed triangle once with source paths, outside the bidirectional baseline", () => {
    const dir = mkdtempSync(path.join(tmpdir(), "cn-structure-"))
    const root = "packages/server-rs/src"
    try {
      const files = [
        write(dir, `${root}/c.rs`, "use crate::a::x;\n#[cfg(test)] mod helper;\n"),
        write(dir, `${root}/c/helper.rs`, "use crate::d::x;\n"),
        write(dir, `${root}/d.rs`, "use crate::b::x;\n"),
        write(dir, `${root}/b.rs`, "use crate::c::x;\n"),
        write(dir, `${root}/a/z.rs`, "use crate::b::x;\n"),
        write(dir, `${root}/a/mod.rs`, "use crate::b::y;\n#[cfg(test)] use crate::c::y;\n"),
        write(dir, `${root}/b/extra.rs`, "use crate::a::x;\n"),
      ]
      const triangles = []
      const metrics = collectMetrics(dir, files, triangles)
      expect(metrics.cycles[root]).toEqual(["a <-> b"])
      expect(triangles).toEqual([`${root}: a -> b -> c -> a\n  ${root}/a/mod.rs\n  ${root}/b.rs\n  ${root}/c.rs`])
      expect(metrics).toEqual(collectMetrics(dir, files))
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  })

  test("excludes external cfg(test), #[path], inline-mod, and crate-root test submodules while protecting dual-included prod mods", () => {
    const dir = mkdtempSync(path.join(tmpdir(), "cn-structure-"))
    try {
      const files = [
        write(dir, "packages/rune-app/src/main.rs", "mod alpha; mod beta; mod gamma;\n#[cfg(test)]\nmod root_harness;\n"),
        write(dir, "packages/rune-app/src/root_harness.rs", "use crate::alpha::y;\n"),
        write(
          dir,
          "packages/rune-app/src/alpha/a.rs",
          [
            "use crate::beta::x;",
            "mod harness;",
            "#[cfg(any(not(mobile), test))]",
            "fn touch_root() { crate::root_harness::h(); }",
            "#[cfg(test)]",
            "mod audit;",
            "#[cfg(test)]",
            '#[path = "sibling_audit.rs"]',
            "mod sibling;",
            "#[cfg(test)]",
            "mod inline_suite { mod suite_helper; }",
            "#[cfg(test)]",
            '#[path = "../gamma/mod.rs"]',
            "mod dup_gamma;",
          ].join("\n") + "\n",
        ),
        write(
          dir,
          "packages/rune-app/src/alpha/a/harness.rs",
          "#![cfg(test)]\nuse crate::screen::s;\n" + "fn h() {}\n".repeat(MAX_SOURCE_LINES + 50),
        ),
        write(
          dir,
          "crates/demo/src/hit_test/mod.rs",
          "pub fn hit() {}\n".repeat(MAX_SOURCE_LINES + 15),
        ),
        write(
          dir,
          "crates/demo/src/windows_impl.rs",
          "#[cfg(test)]\nmod reparent_test;\n",
        ),
        write(
          dir,
          "crates/demo/src/windows_impl/reparent_test.rs",
          "fn t() {}\n".repeat(MAX_SOURCE_LINES + 60),
        ),
        write(
          dir,
          "packages/rune-app/src/type.rs",
          "use crate::alpha::y;\npub struct Foo;\n",
        ),
        write(dir, "packages/rune-app/src/alpha/a/audit.rs", "use crate::screen::s;\n"),
        write(dir, "packages/rune-app/src/alpha/sibling_audit.rs", "#[cfg(test)]\nmod sibling_helper;\nuse crate::screen::s;\n"),
        write(dir, "packages/rune-app/src/alpha/sibling_helper.rs", "use crate::screen::s;\n"),
        write(dir, "packages/rune-app/src/alpha/a/inline_suite/suite_helper.rs", "use crate::screen::s;\n"),
        write(dir, "packages/rune-app/src/beta/b.rs", "use crate::alpha::y;\nuse crate::gamma::g;\n"),
        write(dir, "packages/rune-app/src/gamma/mod.rs", "use crate::beta::x;\n"),
        write(dir, "packages/rune-app/src/screen.rs", "use crate::alpha::y;\npub fn s() {}\n"),
        write(dir, "packages/rune-app/src/big.rs", "fn f() {}\n".repeat(MAX_SOURCE_LINES + 10)),
        write(dir, "scripts/profile.mts", "export const x = 1\n".repeat(MAX_SOURCE_LINES + 3)),
        write(
          dir,
          "packages/opencode-plugins/src/missions-v3/store.ts",
          'const k = Symbol.for("codenomad.missions.existing.v1")\n',
        ),
      ]

      const baseline = collectMetrics(dir, files)
      expect(compareAgainstBaseline(baseline, baseline)).toEqual([])
      expect(baseline.cycles["packages/rune-app/src"]).toEqual(["alpha <-> beta", "beta <-> gamma"])
      expect(baseline.oversizedFiles["scripts/profile.mts"]).toBe(MAX_SOURCE_LINES + 3)
      expect(baseline.oversizedFiles["packages/rune-app/src/alpha/a/harness.rs"]).toBeUndefined()
      expect(baseline.oversizedFiles["crates/demo/src/hit_test/mod.rs"]).toBe(MAX_SOURCE_LINES + 15)
      expect(baseline.oversizedFiles["crates/demo/src/windows_impl/reparent_test.rs"]).toBeUndefined()

      write(dir, "packages/rune-app/src/big.rs", "fn f() {}\n".repeat(MAX_SOURCE_LINES + 5))
      write(dir, "packages/rune-app/src/beta/b.rs", "use crate::gamma::g;\npub fn y() {}\n")
      expect(compareAgainstBaseline(collectMetrics(dir, files), baseline)).toEqual([])

      write(dir, "packages/rune-app/src/big.rs", "fn f() {}\n".repeat(MAX_SOURCE_LINES + 12))
      const extra = write(
        dir,
        "packages/rune-app/src/new_big.rs",
        "fn g() {}\n".repeat(MAX_SOURCE_LINES + 2),
      )
      const extraInnerTest = write(
        dir,
        "crates/demo/src/extra_harness.rs",
        "#![cfg(test)]\n" + "fn h() {}\n".repeat(MAX_TEST_LINES + 4),
      )
      const extraMts = write(
        dir,
        "packages/opencode-plugins/src/missions-v3/extra.mts",
        'const k2 = Symbol.for(`codenomad.missions.extra.v1`)\n',
      )
      write(dir, "packages/rune-app/src/alpha/a.rs", "use crate::{beta::x, screen, r#type::Foo};\n")

      const violations = compareAgainstBaseline(
        collectMetrics(dir, [...files, extra, extraInnerTest, extraMts]),
        baseline,
      )
      expect(violations).toEqual([
        `New oversized file: crates/demo/src/extra_harness.rs (${MAX_TEST_LINES + 5} lines > ${MAX_TEST_LINES})`,
        `Oversized file grew: packages/rune-app/src/big.rs (${MAX_SOURCE_LINES + 12} lines > baseline ${MAX_SOURCE_LINES + 10})`,
        `New oversized file: packages/rune-app/src/new_big.rs (${MAX_SOURCE_LINES + 2} lines > ${MAX_SOURCE_LINES})`,
        "New bidirectional cycle in packages/rune-app/src: alpha <-> screen",
        "New bidirectional cycle in packages/rune-app/src: alpha <-> type",
        "New missions-v3 globalThis singleton: extra.mts:codenomad.missions.extra.v1",
      ])
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  })
})
