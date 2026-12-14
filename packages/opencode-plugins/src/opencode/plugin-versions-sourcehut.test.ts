import assert from "node:assert/strict"
import { mkdtemp, rm, writeFile } from "node:fs/promises"
import os from "node:os"
import path from "node:path"
import { test } from "node:test"
import { Context, Effect } from "effect"
import { readPluginPackageVersions } from "./plugin-package-versions"

test("Git display versions include the SourceHut targets recognized by plugin controls", async t => {
  const directory = await mkdtemp(path.join(os.tmpdir(), "codenomad-git-manifest-"))
  t.after(() => rm(directory, { recursive: true, force: true }))
  const version = "1.2.3", revision = "a".repeat(40)
  await writeFile(path.join(directory, "package.json"), JSON.stringify({ version }))
  const targets = ["github:alice/plugin", "sourcehut:~alice/plugin", "https://git.sr.ht/~alice/plugin",
    "https://git.sr.ht/%7Ealice/plugin.git", "https://git.sr.ht/%7ealice/plugin", "sourcehut:%7Ealice/plugin",
    "pkg@sourcehut:~alice/plugin#main", "https://git.sr.ht/~alice/plugin/tree/main", "git+ssh://git@git.sr.ht/~alice/plugin"]
  const rejected = ["sourcehut:~alice", "https://git.sr.ht/~alice/plugin/archive/main.tar.gz",
    "http://git.sr.ht/~alice/plugin", "ssh://git@git.sr.ht/~alice/plugin", "ssh://git@git.sr.ht/~alice/plugin.git",
    "ssh://git@git.sr.ht:~alice/plugin.git", "https://git.sr.ht/%7Xalice/plugin.git", "https://git.sr.ht/~alice/a%2Fb"]
  const data = [...targets, ...rejected].map(target => ({ source: { type: "package", target, version: revision } }))
  const versions = await Effect.runPromise(readPluginPackageVersions({ list: () => Effect.succeed({ data }) } as never)
    .pipe(Effect.provideService(Context.Service<never, unknown>("@opencode/Npm"), {
      resolve: () => Effect.succeed({ directory, version: revision }),
    })))
  assert.deepEqual(versions, targets.map(target => ({ target, revision, version })))
})
