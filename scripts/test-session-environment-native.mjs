import assert from "node:assert/strict"
import { access, mkdir, readFile, writeFile } from "node:fs/promises"
import path from "node:path"
import { until } from "../packages/rune-app/fixtures/fixture-host.mjs"
import { withCodenomadRs } from "./codenomad-rs-native.mjs"
import { request } from "./fixtures/workspaces-native.mjs"

const variable = "CN_MIGRATION_TEST"
await withCodenomadRs({ cli: process.argv[2] }, async ({ client, root, env, fetch, openWorkspace, signal }) => {
  const project = path.join(root, "project")
  await mkdir(project)
  await writeFile(path.join(project, "probe.cjs"), `
    require("node:fs").writeFileSync(process.argv[2], JSON.stringify({
      value: process.env.${variable} ?? null,
      tmpdir: require("node:os").tmpdir(),
      path: Boolean(process.env.PATH),
    }))
  `)
  const workspace = await openWorkspace(project)
  const { pid } = await client.server.info({ signal })
  const update = value => request(fetch, "/api/storage/config/server", {
    method: "PATCH", body: { environmentVariables: { [variable]: value } },
  })
  // The fixture owns TEMP/TMP/TMPDIR and admits this profile variable for replacement checks.
  await update("first")
  const create = async () => (await request(fetch, `${workspace.proxyPath}/api/session`, {
    method: "POST", body: { location: workspace.location },
  })).data
  const a = await create()
  const b = await create()
  const view = session => request(fetch, `${workspace.proxyPath}/api/session/${session.id}`)
  const probe = async (session, label, expected, proxy, command = `node probe.cjs ${label}.json`) => {
    if (proxy) {
      await request(fetch, `${workspace.proxyPath}/api/session/${session.id}/shell`, {
        method: "POST", body: { command }, status: 204,
      })
    } else {
      await client.session.shell({ sessionID: session.id, command }, { signal })
    }
    const output = await until(async () => {
      try { return JSON.parse(await readFile(path.join(project, `${label}.json`), "utf8")) }
      catch (error) {
        if (error.code !== "ENOENT" && !(error instanceof SyntaxError)) throw error
      }
    }, label, 15_000, signal)
    await client.session.wait({ sessionID: session.id }, { signal })
    assert.deepEqual(output, { value: expected, tmpdir: env.TEMP, path: true }, label)
  }
  await probe(b, "new-session-baseline", null, false)
  await view(a)
  await probe(a, "read-only-baseline", null, false)
  await probe(a, "first-a", "first", true)
  await probe(b, "first-b", "first", true)
  await update("changed")
  await view(a)
  await probe(a, "edit-without-send", "first", false)
  await probe(a, "changed-a", "changed", true)
  await probe(b, "b-before-send", "first", false)
  await probe(b, "changed-b", "changed", true)
  if (process.platform === "win32") {
    for (const dir of env.PATH.split(path.delimiter)) {
      const bash = path.resolve(dir, "..", "bin", "bash.exe")
      if (!await access(path.join(dir, "git.exe")).then(() => true, () => false) ||
          !await access(bash).then(() => true, () => false)) continue
      await probe(a, "bash-a", "changed", true, `& '${bash.replaceAll("'", "''")}' -c 'node probe.cjs bash-a.json'`)
      break
    }
  }
  await update(null)
  await probe(a, "cleared", null, true)
  assert.equal((await client.server.info({ signal })).pid, pid)
})

console.log("PASS native shell baseline, per-session next-send updates, inherited PATH and override removal")
