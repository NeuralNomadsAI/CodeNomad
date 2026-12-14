const assert = require("node:assert/strict")
const { spawnSync } = require("node:child_process")
const { mkdtempSync, readFileSync, rmSync } = require("node:fs")
const { join } = require("node:path")
const test = require("node:test")
const { parse } = require("yaml")

const bash = process.platform === "win32" ? join(process.env.ProgramFiles, "Git/bin/bash.exe") : "bash"

for (const [workflow, job, output] of [
  ["restrict-non-dev-prs", "restrict-non-dev-prs", "authorized"],
  ["pr-build", "authorize", "allowed"],
]) {
  test(`${workflow}: non-dev PRs match exact authors after trimming list entries`, t => {
    const cwd = mkdtempSync(join(__dirname, "pr-actors-"))
    t.after(() => rmSync(cwd, { recursive: true, force: true }))
    const { jobs } = parse(readFileSync(join(__dirname, `../workflows/${workflow}.yml`), "utf8"))
    const auth = jobs[job].steps.find(step => step.id === "auth")
    for (const [actors, expected] of [
      ["maintainer, contributor", true],
      ["\tcontributor  , maintainer", true],
      ["maintainer, contri butor, contributor-other", false],
    ]) {
      const result = spawnSync(bash, ["-c", auth.run], {
        cwd, encoding: "utf8", windowsHide: true,
        env: {
          GITHUB_OUTPUT: "output", BASE_REF: "main", AUTHOR_ASSOCIATION: "CONTRIBUTOR",
          PR_AUTHOR: "contributor", ALLOWED_ACTORS: actors,
        },
      })
      assert.ifError(result.error)
      assert.equal(result.status, 0, result.stderr)
      assert.equal(readFileSync(join(cwd, "output"), "utf8").trim(), `${output}=${expected}`, actors)
      rmSync(join(cwd, "output"))
    }
  })
}
