const assert = require("node:assert/strict")
const fs = require("node:fs")
const path = require("node:path")
const test = require("node:test")
const yaml = require("yaml")

const workflow = (name) => yaml.parse(fs.readFileSync(path.join(__dirname, "../workflows", name), "utf8"))
const SIGN_ACTION = "./.github/actions/signpath-sign"

test("only maintainer-controlled channels request SignPath signing", () => {
  for (const [id, job] of Object.entries(workflow("pr-build.yml").jobs)) {
    assert.equal(job.with?.windows_signing_policy, undefined, id)
    assert.equal(job.secrets, undefined, `PR job ${id} receives no SignPath token`)
  }
  assert.equal(
    workflow("release.yml").jobs.release.with.windows_signing_policy,
    "${{ vars.SIGNPATH_RELEASE_SIGNING == 'true' && 'release-signing' || '' }}",
  )
  assert.equal(
    workflow("dev-release.yml").jobs.prerelease.with.windows_signing_policy,
    "${{ inputs.signpath_test_signing && 'test-signing' || '' }}",
  )
})

test("every SignPath submission is gated, verified and limited to the Rune Windows job", () => {
  const runeJobs = workflow("reusable-rune-release.yml").jobs
  const runeSigning = Object.entries(runeJobs).filter(([, job]) => job.steps?.some((step) => step.uses === SIGN_ACTION))
  assert.deepEqual(runeSigning.map(([id]) => id), ["sign-rune-windows"])
  for (const [id, job] of runeSigning) {
    job.steps.forEach((step, index) => {
      if (step.uses !== SIGN_ACTION) return
      assert.equal(step.if, "${{ inputs.windows_signing_policy != '' }}", `${id}: ${step.name}`)
      const verify = job.steps[index + 1]
      assert.equal(verify.if, step.if, `${id}: ${step.name} is followed by its verification`)
      assert.match(verify.run, /verify-authenticode\.ps1 .*-ProductName "CodeNomad Rune" .*-Policy \$env:POLICY/, `${id}: ${step.name}`)
    })
  }
})

test("every signed binary of a build is restricted to the same product version", () => {
  const configurations = path.join(__dirname, "../../.signpath/artifact-configurations")
  for (const file of fs.readdirSync(configurations)) {
    const xml = fs.readFileSync(path.join(configurations, file), "utf8")
    assert.deepEqual([...xml.matchAll(/<parameter name="([^"]+)"/g)].map((m) => m[1]), ["version"], file)
    const restrictions = [...xml.matchAll(/<pe-file [^>]*>/g)].map(([element]) => element)
    assert.ok(restrictions.length > 0, file)
    const expectedProductName = file.startsWith("rune-") ? "CodeNomad Rune" : "CodeNomad"
    for (const element of restrictions) {
      assert.match(element, new RegExp(`product-name="${expectedProductName}"`), file)
      assert.match(element, /product-version="\$\{version\}"/, file)
    }
  }
})
