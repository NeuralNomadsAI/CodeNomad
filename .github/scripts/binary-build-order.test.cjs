const assert = require("node:assert/strict")
const fs = require("node:fs")
const path = require("node:path")
const test = require("node:test")
const yaml = require("yaml")

const workflow = (name) => yaml.parse(fs.readFileSync(path.join(__dirname, "../workflows", name), "utf8"))

test("release channels share reusable-release and publish Rune-only artifacts after verification", () => {
  const { jobs } = workflow("reusable-release.yml")
  assert.equal(workflow("dev-release.yml").jobs.prerelease.uses, "./.github/workflows/reusable-release.yml")
  assert.equal(workflow("release.yml").jobs.release.uses, "./.github/workflows/reusable-release.yml")
  assert.equal(jobs["rune-release"].uses, "./.github/workflows/reusable-rune-release.yml")
  assert.equal(jobs["rune-release"].needs, "prepare-release")
  assert.deepEqual(jobs["publish-release"].needs, ["prepare-release", "rune-release"])
  assert.deepEqual(jobs["update-winget-rune"].needs, ["prepare-release", "rune-release", "publish-release"])
  assert.doesNotMatch(jobs["update-winget-rune"].if, /win_release_signed/)
  assert.equal(
    jobs["update-winget-rune"].with.verify_signature,
    "${{ needs.rune-release.outputs.win_release_signed == 'true' }}",
  )
  const wingetJobs = workflow("update-winget.yml").jobs
  assert.match(wingetJobs["verify-rune-installer"].if, /inputs\.verify_signature == true \|\| vars\.SIGNPATH_RELEASE_SIGNING == 'true'/)
  assert.match(wingetJobs["update-winget"].if, /!\(inputs\.verify_signature == true \|\| vars\.SIGNPATH_RELEASE_SIGNING == 'true'\)/)
  assert.equal(jobs["build-and-upload"], undefined)
  assert.equal(jobs["publish-server"], undefined)
  assert.deepEqual(jobs["publish-google-play-rune"].needs, ["prepare-release", "rune-release", "publish-release"])
  assert.equal(jobs["publish-google-play-rune"].uses, "./.github/workflows/publish-google-play.yml")
  assert.equal(jobs["publish-google-play-rune"].permissions["id-token"], "write")
  assert.match(jobs["publish-google-play-rune"].if, /!inputs\.prerelease/)
  const playJobs = workflow("publish-google-play.yml").jobs
  assert.equal(playJobs["publish-google-play"].permissions["id-token"], "write")
  assert.notEqual(playJobs["publish-google-play"].permissions.contents, "write")
  const runeJobs = workflow("reusable-rune-release.yml").jobs
  assert.deepEqual(runeJobs["publish-google-play"].needs, [
    "gate",
    "prepare-release",
    "build-rune-android",
    "publish-rune-updater",
  ])
  assert.equal(runeJobs["publish-google-play"].uses, "./.github/workflows/publish-google-play.yml")
  assert.equal(runeJobs["publish-google-play"].permissions["id-token"], "write")
  assert.match(runeJobs["publish-google-play"].if, /inputs\.channel == 'stable'/)
  const prJobs = workflow("pr-build.yml").jobs
  assert.equal(prJobs.authorize.outputs.allowed, "${{ steps.auth.outputs.allowed }}")
  assert.equal(prJobs["tests-server-rs"].needs, "authorize")
  assert.equal(prJobs["tests-release-version"].needs, "authorize")
})

test("Rune release builds platforms in parallel while serializing iOS after macOS arm64 and uploading progressively", () => {
  const { jobs } = workflow("reusable-rune-release.yml")
  assert.deepEqual(jobs["build-rune-web"].needs, ["gate", "prepare-release"])
  assert.deepEqual(jobs["build-rune-android"].needs, ["gate", "prepare-release"])
  assert.deepEqual(jobs["upload-rune-windows"].needs, ["gate", "prepare-release", "build-rune-windows", "sign-rune-windows"])
  assert.deepEqual(jobs["upload-rune-android"].needs, ["gate", "prepare-release", "sign-rune-android"])

  const desktopBuilds = [
    "build-rune-windows",
    "build-rune-linux-x64",
    "build-rune-linux-arm64",
    "build-rune-macos-x64",
    "build-rune-macos-arm64",
  ]
  for (const id of desktopBuilds) {
    assert.deepEqual(jobs[id].needs, ["gate", "prepare-release", "build-rune-web"], id)
    assert.ok(!jobs[id].needs.includes("upload-rune-windows"), id)
    assert.ok(!jobs[id].needs.includes("upload-rune-android"), id)
  }

  assert.deepEqual(
    jobs["build-rune-ios"].needs,
    ["gate", "prepare-release", "build-rune-macos-arm64"],
    "build-rune-ios serializes after build-rune-macos-arm64 to avoid competing for macos-15 runners",
  )
  assert.match(jobs["build-rune-ios"].if, /needs\.build-rune-macos-arm64\.result == 'success'/)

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

test("manual prereleases default to fast builds while scheduled nightlies and stable releases keep full dist profiles", () => {
  const devRelease = workflow("dev-release.yml")
  assert.equal(devRelease.on.workflow_dispatch.inputs.fast_build.default, true)
  assert.equal(devRelease.on.workflow_dispatch.inputs.fast_build.type, "boolean")
  assert.equal(
    devRelease.jobs.prerelease.with.fast_build,
    "${{ github.event_name == 'workflow_dispatch' && inputs.fast_build == true }}",
  )

  const reusable = workflow("reusable-release.yml")
  assert.equal(reusable.on.workflow_call.inputs.fast_build.default, false)
  assert.equal(
    reusable.jobs["rune-release"].with.fast_build,
    "${{ inputs.prerelease && inputs.fast_build }}",
  )

  const runeRelease = workflow("reusable-rune-release.yml")
  assert.equal(runeRelease.on.workflow_call.inputs.fast_build.default, false)
  const expectedExpr = "${{ inputs.channel != 'stable' && inputs.fast_build == true }}"

  const webStep = runeRelease.jobs["build-rune-web"].steps.find((s) => s.id === "bundle")
  assert.equal(webStep.env.FAST_BUILD, expectedExpr)
  assert.match(webStep.run, /CARGO_PROFILE_WASM_DIST_LTO=off/)
  assert.match(webStep.run, /CARGO_PROFILE_WASM_DIST_CODEGEN_UNITS=16/)

  const winJob = runeRelease.jobs["build-rune-windows"]
  assert.equal(winJob.env.FAST_BUILD, expectedExpr)
  const winBuild = winJob.steps.find((s) => /Build codenomad-rs and codenomad-rune/.test(s.name))
  assert.match(winBuild.run, /\$env:FAST_BUILD -eq 'true'/)
  assert.match(winBuild.run, /\$env:CARGO_PROFILE_DIST_LTO = "off"/)
  assert.match(winBuild.run, /\$env:CARGO_PROFILE_DIST_CODEGEN_UNITS = "16"/)
  assert.match(winBuild.run, /\$env:FAST_BUILD -ne 'true'.*windows-dist\.toml/)
  const winPkg = winJob.steps.find((s) => s.id === "package")
  assert.match(winPkg.run, /\$env:CARGO_PROFILE_DIST_LTO = "off"/)
  assert.match(winPkg.run, /\$env:CARGO_PROFILE_DIST_CODEGEN_UNITS = "16"/)

  for (const id of [
    "build-rune-macos-arm64",
    "build-rune-macos-x64",
    "build-rune-linux-x64",
    "build-rune-linux-arm64",
    "build-rune-ios",
    "build-rune-android",
  ]) {
    const step = runeRelease.jobs[id].steps.find((s) => s.run && s.run.includes("--profile dist"))
    assert.ok(step, id)
    assert.equal(step.env.FAST_BUILD, expectedExpr, id)
    assert.match(step.run, /if \[\[ "\$FAST_BUILD" == true \]\]; then/, id)
    assert.match(step.run, /CARGO_PROFILE_DIST_LTO=off/, id)
    assert.match(step.run, /CARGO_PROFILE_DIST_CODEGEN_UNITS=16/, id)
  }
})
