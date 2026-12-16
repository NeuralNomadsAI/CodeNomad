import assert from "node:assert/strict"
import { mkdtemp, writeFile, rm, symlink } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { test } from "node:test"
import { Context, Effect } from "effect"
import { readPluginPackageVersions } from "./plugin-package-versions"
import { gitPluginRevision, isGitPluginTarget } from "./plugin-package-versions-contract"

test("Git display versions come from the installed manifest, keeping the native revision", async () => {
  const directory = await mkdtemp(path.join(os.tmpdir(), "plugin-versions-"))
  const target = "git+https://github.com/acme/plugin.git", revision = "a".repeat(40)
  const source = { type: "package", target, version: revision }
  let resolves = 0
  const run = (installedRevision = revision) => Effect.runPromise(readPluginPackageVersions({
    list: () => Effect.succeed({ data: [
      { source }, { source },
      { source: { type: "package", target: "npm-plugin", version: "4.13.0" } },
      { source: { type: "local", path: directory } },
    ] }),
  } as any).pipe(Effect.provideService(Context.Service<never, unknown>("@opencode/Npm"), {
    resolve: (spec: string) => { resolves++; assert.equal(spec, target); return Effect.succeed({ directory, version: installedRevision }) },
  })))
  try {
    await writeFile(path.join(directory, "package.json"), JSON.stringify({ version: "1.2.3" }))
    assert.deepEqual(await run(), [{ target, revision, version: "1.2.3" }])
    assert.equal(resolves, 1, "one read per native Git target; npm and local plugins are untouched")
    assert.deepEqual(await run("b".repeat(40)), [], "a newer cache generation cannot label an older runtime")
    for (const manifest of ['{}', '{"version":42}', '{"version":"bad\\nvalue"}', "{", JSON.stringify({ version: "x".repeat(65_536) })]) {
      await writeFile(path.join(directory, "package.json"), manifest)
      assert.deepEqual(await run(), [], manifest.slice(0, 40))
    }
    await rm(path.join(directory, "package.json"))
    await writeFile(path.join(directory, "other.json"), '{"version":"9.0.0"}')
    await symlink(path.join(directory, "other.json"), path.join(directory, "package.json"))
    assert.deepEqual(await run(), [], "manifest links are refused")
  } finally { await rm(directory, { recursive: true, force: true }) }
})

test("missing native cache capability fails closed", async () => {
  assert.deepEqual(await Effect.runPromise(readPluginPackageVersions({ list: () => Effect.die("must not list") } as any)), [])
})

test("cache reads are bounded by Git target count and the native read deadline", async () => {
  const service = Context.Service<never, unknown>("@opencode/Npm")
  let resolves = 0
  const resolver = { resolve: () => { resolves++; return Effect.never } }
  const source = { type: "package", target: "github:acme/plugin", version: "a".repeat(40) }
  const inventory = (count: number) => ({ list: () => Effect.succeed({ data: Array.from({ length: count }, (_, index) => ({
    source: { ...source, target: `${source.target}${index}` },
  })) }) }) as any
  assert.deepEqual(await Effect.runPromise(readPluginPackageVersions(inventory(65)).pipe(Effect.provideService(service, resolver))), [])
  assert.equal(resolves, 0, "oversized inventory performs no cache IO")
  assert.deepEqual(await Effect.runPromise(readPluginPackageVersions(inventory(1)).pipe(Effect.provideService(service, resolver))), [])
  assert.equal(resolves, 1, "a stalled resolver is interrupted by the deadline")
})

test("gitPluginRevision classifies Git specifiers and rejects non-Git and malformed targets", () => {
  const sha1 = "a".repeat(40), sha256 = "0123456789abcdef".repeat(4)
  const accepted = [
    "git://github.com/acme/plugin.git",
    "git+http://git.example.com/acme/plugin.git#main",
    "git+https://github.com/acme/plugin.git#semver:^1.2.0",
    "git+ssh://git@github.com:acme/plugin.git",
    "git+ssh://git@github.com/acme/plugin.git#v1.0.0",
    "git+file:///srv/repos/plugin",
    "git+file:/srv/repos/plugin",
    "git+file:../local-repo",
    "git+ftp://git.example.com/acme/plugin.git",
    "git+rsync://git.example.com/acme/plugin.git",
    "ssh://git@github.com:acme/plugin.git",
    "ssh://git@github.com/acme/plugin.git",
    "ssh://git@github.com/acme/plugin",
    "github:acme/plugin",
    "github:acme/plugin#v2.0.0",
    "github:acme/plugin/tree/main",
    "github:archive/plugin",
    "gitlab:group/subgroup/plugin#main",
    "gitlab:group/plugin/-/tree/main",
    "bitbucket:team/plugin",
    "gist:1234567890abcdef",
    "gist:alice/1234567890abcdef#main",
    "git@github.com:acme/plugin.git",
    "git@github.com:archive/plugin.git",
    "git@gitlab.example.com:group/sub/plugin#main",
    "user@host.internal:team/plugin.git",
    "https://example.com/team/plugin.git",
    "https://example.com/archive/plugin.git",
    "https://example.com/team/plugin.git#semver:^1.0.0",
    "https://github.com/acme/plugin",
    "https://github.com/acme/plugin/tree/main",
    "https://github.com/archive/plugin",
    "https://github.com/acme/plugin.git",
    "https://github.com/acme/plugin#main",
    "https://gitlab.com/group/sub/plugin",
    "https://gitlab.com/org/archive/plugin",
    "https://gitlab.com/group/plugin/-/tree/main",
    "https://bitbucket.org/team/plugin",
    "https://gist.github.com/1234567890abcdef",
    "acme/plugin",
    "archive/plugin",
    "tarball/plugin",
    "acme/plugin#v1.2.3",
    "acme/plugin#semver:^1.0.0",
    "my-plugin@git+https://github.com/acme/plugin.git",
    "MyPkg@github:acme/plugin",
    "@scope/plugin@github:acme/plugin",
  ]
  for (const target of accepted) {
    assert.equal(isGitPluginTarget(target), true, `expected Git target: ${target}`)
    assert.equal(gitPluginRevision(target, sha1), sha1, target)
    assert.equal(gitPluginRevision(target, sha256), sha256, target)
  }

  const rejected = [
    "",
    "npm-plugin",
    "npm-plugin@4.13.0",
    "@scope/plugin",
    "@scope/plugin@1.2.3",
    "file:../local-plugin",
    "pkg@file:../repo.git",
    "pkg@file:./repo.git",
    "pkg@npm:other.git",
    "pkg@link:../foo.git",
    "pkg@workspace:foo.git",
    "@scope/pkg@file:../repo.git",
    "link:../local-plugin",
    "workspace:*",
    "npm:other@1.0.0",
    "jsr:@std/path",
    "./relative/plugin",
    "../relative/plugin",
    "/abs/plugin",
    "~/home/plugin",
    "C:/win/plugin",
    "a/b/c",
    "acme/plugin.tgz",
    "acme/plugin.tar.gz",
    "https://github.com/acme/plugin/archive/main.tar.gz",
    "https://github.com/acme/plugin/tarball/main",
    "https://gitlab.com/group/plugin/-/archive/main/plugin-main.tar.gz",
    "https://gitlab.com/group/plugin/-/blob/main/index.ts",
    "https://example.com/team/plugin.tgz",
    "https://example.com/team/plugin.tar.gz",
    "https://example.com/team/plugin",
    "https://example.com/.git",
    "git://",
    "git+https://",
    "git+ssh://",
    "git+file://",
    "git+file:",
    "github:",
    "github:onlyowner",
    "github:acme/.git",
    "gitlab:onlyowner",
    "gitlab:group/.git",
    "gitlab:group/plugin/-/blob/main/index.ts",
    "bitbucket:a/b/c",
    "gist:",
    "git@host:22",
    "user@gitbox:repo.git",
    "user@localhost:owner/repo",
    "github:acme/plugin ",
    "acme/plugin\n",
    "git+https://github.com/acme/plugin\t",
    `github:acme/${"p".repeat(4100)}`,
  ]
  for (const target of rejected) {
    assert.equal(isGitPluginTarget(target), false, `expected non-Git target: ${JSON.stringify(target)}`)
    assert.equal(gitPluginRevision(target, sha1), undefined, JSON.stringify(target))
  }

  assert.equal(gitPluginRevision("github:acme/plugin", "1.2.3"), undefined)
  assert.equal(gitPluginRevision("github:acme/plugin", "g".repeat(40)), undefined)
  assert.equal(gitPluginRevision(42, sha1), undefined)
})
