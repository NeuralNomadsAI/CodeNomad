const assert = require("node:assert/strict")
const fs = require("node:fs")
const path = require("node:path")
const test = require("node:test")
const yaml = require("yaml")

const workflow = (name) => yaml.parse(fs.readFileSync(path.join(__dirname, "../workflows", name), "utf8"))

test("Tauri Windows is the first binary build and gates every other platform", () => {
  const { jobs } = workflow("build-and-upload.yml")
  const first = jobs["build-tauri-windows"]
  assert.match(first["runs-on"], /^windows-/)
  assert.equal(first.needs, undefined)
  assert.equal(first.if, undefined)
  assert.equal(first["continue-on-error"], undefined)
  for (const [id, job] of Object.entries(jobs)) {
    if (!id.startsWith("build-") || id === "build-tauri-windows") continue
    assert.equal(job.needs, "build-tauri-windows", id)
    assert.equal(job["continue-on-error"], undefined, id)
  }
  assert.deepEqual(jobs["publish-tauri-updater"].needs, [
    "build-tauri-windows", "build-tauri-macos", "build-tauri-macos-arm64", "build-tauri-linux",
  ])
})

test("release channels share reusable-release and publish Rune-only artifacts after verification", () => {
  const { jobs } = workflow("reusable-release.yml")
  assert.equal(workflow("dev-release.yml").jobs.prerelease.uses, "./.github/workflows/reusable-release.yml")
  assert.equal(workflow("release.yml").jobs.release.uses, "./.github/workflows/reusable-release.yml")
  assert.equal(jobs["rune-release"].uses, "./.github/workflows/reusable-rune-release.yml")
  assert.equal(jobs["rune-release"].needs, "prepare-release")
  assert.deepEqual(jobs["publish-release"].needs, ["prepare-release", "rune-release"])
  assert.deepEqual(jobs["update-winget-rune"].needs, ["prepare-release", "rune-release", "publish-release"])
  assert.equal(jobs["build-and-upload"], undefined)
  assert.equal(jobs["publish-server"], undefined)
  const prJobs = workflow("pr-build.yml").jobs
  assert.equal(prJobs.authorize.outputs.allowed, "${{ steps.auth.outputs.allowed }}")
  assert.equal(prJobs["tests-server-rs"].needs, "authorize")
  assert.equal(prJobs["tests-release-version"].needs, "authorize")
})

test("Rune release prioritizes Windows and Android and uploads every platform progressively", () => {
  const { jobs } = workflow("reusable-rune-release.yml")
  const priorityBuilds = ["build-rune-web", "build-rune-windows", "build-rune-android"]
  for (const id of priorityBuilds) {
    assert.ok(jobs[id], id)
    assert.ok(!jobs[id].needs.includes("upload-rune-windows"), id)
    assert.ok(!jobs[id].needs.includes("upload-rune-android"), id)
  }
  assert.deepEqual(jobs["upload-rune-windows"].needs, ["gate", "prepare-release", "build-rune-windows", "sign-rune-windows"])
  assert.deepEqual(jobs["upload-rune-android"].needs, ["gate", "prepare-release", "sign-rune-android"])

  const deferredBuilds = [
    "build-rune-linux-x64",
    "build-rune-linux-arm64",
    "build-rune-macos-x64",
    "build-rune-macos-arm64",
    "build-rune-ios",
  ]
  for (const id of deferredBuilds) {
    assert.deepEqual(jobs[id].needs, ["gate", "prepare-release", "build-rune-web", "upload-rune-windows", "upload-rune-android"], id)
    assert.match(jobs[id].if, /needs\.upload-rune-windows\.result == 'success'/, id)
    assert.match(jobs[id].if, /needs\.upload-rune-android\.result == 'success'/, id)
    assert.match(jobs[id].if, /inputs\.include_android == false && needs\.upload-rune-android\.result == 'skipped'/, id)
  }

  assert.deepEqual(jobs["sign-rune-macos-x64"].needs, ["gate", "prepare-release", "build-rune-macos-x64"])
  assert.deepEqual(jobs["sign-rune-macos-arm64"].needs, ["gate", "prepare-release", "build-rune-macos-arm64"])

  const uploadJobs = [
    ["upload-rune-windows", "sign-rune-windows"],
    ["upload-rune-android", "sign-rune-android"],
    ["upload-rune-linux-x64", "build-rune-linux-x64"],
    ["upload-rune-linux-arm64", "build-rune-linux-arm64"],
    ["upload-rune-macos-x64", "sign-rune-macos-x64"],
    ["upload-rune-macos-arm64", "sign-rune-macos-arm64"],
    ["upload-rune-ios", "build-rune-ios"],
  ]
  for (const [uploadId, producerId] of uploadJobs) {
    const job = jobs[uploadId]
    assert.ok(job, uploadId)
    assert.ok(job.needs.includes(producerId), `${uploadId} needs ${producerId}`)
    assert.equal(job.permissions?.contents, "write", uploadId)
    assert.equal(job.steps[0].with.ref, "${{ github.sha }}", `${uploadId} checks out trusted workflow commit`)
    assert.ok(jobs["publish-rune-updater"].needs.includes(uploadId), `publish-rune-updater needs ${uploadId}`)
  }

  for (const [id, job] of Object.entries(jobs)) {
    if (!id.startsWith("build-rune-")) continue
    assert.notEqual(job.permissions?.contents, "write", `${id} must not hold contents:write`)
  }

  for (const rel of ["upload-rune-draft-assets.sh", "sign-rune-macos.sh"]) {
    const scriptPath = path.join(__dirname, rel)
    const raw = fs.readFileSync(scriptPath)
    assert.equal(raw.includes(13), false, `${rel} must use LF line endings`)
  }
})

test("npm server publication installs the locked optional dependencies once before building", () => {
  const { steps } = workflow("manual-npm-publish.yml").jobs.publish
  const installs = steps.filter(step => /^node "\$PINNED_NPM_CLI" (?:ci|install)\b/.test(step.run ?? ""))
  assert.deepEqual(installs.map(step => step.run), ['node "$PINNED_NPM_CLI" ci --include=optional'])
  const build = steps.findIndex(step => step.run === 'node "$PINNED_NPM_CLI" run build --workspace packages/server')
  assert.ok(build > steps.indexOf(installs[0]), "build follows the frozen installation")
})
