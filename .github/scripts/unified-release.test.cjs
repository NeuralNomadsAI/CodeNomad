const assert = require("node:assert/strict")
const { spawnSync } = require("node:child_process")
const fs = require("node:fs")
const path = require("node:path")
const test = require("node:test")
const yaml = require("yaml")

const jobs = (name) => yaml.parse(fs.readFileSync(path.join(__dirname, `../workflows/${name}.yml`), "utf8")).jobs
const wrapper = jobs("reusable-release")
const rune = jobs("reusable-rune-release")
const dev = jobs("dev-release")
const prepare = wrapper["prepare-release"]
const checkout = prepare.steps.find((step) => step.uses?.startsWith("actions/checkout@"))

test("the version checkout, release target and build use the event commit or pinned dev commit", () => {
  assert.equal(checkout.with.ref, "${{ inputs.ref || github.sha }}")
  assert.equal(dev.prerelease.with.ref, "${{ needs.gate.outputs.dev_sha }}")
  assert.equal(prepare.steps.find((step) => step.id === "release").env.TARGET, `\${{ steps.${checkout.id}.outputs.commit }}`)
  assert.equal(prepare.outputs.sha, `\${{ steps.${checkout.id}.outputs.commit }}`)
  assert.equal(wrapper["rune-release"].with.ref, "${{ needs.prepare-release.outputs.sha }}")
})

// Run the actual Ubuntu decisions with only fixture responses for gh and curl.
const bash = process.platform === "win32" ? "C:/Program Files/Git/bin/bash.exe" : "bash"
const skip = spawnSync("jq", ["--version"], { windowsHide: true }).status !== 0 ? "requires jq and Bash" : false
function simulate(script, env = {}) {
  const dir = fs.mkdtempSync(path.join(process.cwd(), ".release-fixture-"))
  try {
    const checks = ".github/scripts/rune-release-checks.sh"
    fs.mkdirSync(path.join(dir, path.dirname(checks)), { recursive: true })
    fs.copyFileSync(path.join(__dirname, path.basename(checks)), path.join(dir, checks))
    const result = spawnSync(bash, ["--noprofile", "--norc", "-s"], {
      cwd: dir, encoding: "utf8", windowsHide: true,
      env: {
        PATH: process.env.PATH, SystemRoot: process.env.SystemRoot, GH_TOKEN: "", GITHUB_REPOSITORY: "test/repo",
        GITHUB_RUN_ID: "123", GITHUB_RUN_NUMBER: "17", GITHUB_RUN_ATTEMPT: "2", GITHUB_EVENT_NAME: "workflow_dispatch",
        SHA: "a".repeat(40), REQUESTED_SHA: "", GITHUB_OUTPUT: "out", RELEASE_ID: "42", RUNNER_TEMP: ".", ...env,
      },
      input: `set -euo pipefail
        export PATH="/usr/bin:$PATH" TMPDIR=.
        ${process.platform === "win32" ? 'jq() { command jq -b "$@"; }' : ""}
        gh() { echo "unexpected gh call" >&2; exit 1; }
        curl() { echo "unexpected curl call" >&2; exit 1; }
        ${script}`,
    })
    assert.equal(result.status, 0, result.stderr || result.error?.message)
    return result.stdout.trim()
  } finally {
    fs.rmSync(dir, { recursive: true, force: true })
  }
}

function retryBeforePlan(channel, previous, shared = true) {
  const caller = channel === "stable" ? "release" : "prerelease"
  const job = (name, conclusion = "success") => ({ name: `${caller} / ${name}`, conclusion, run_attempt: 1 })
  const history = shared
    ? [job("prepare-release"), job("rune-release / gate", "failure"), job("rune-release / prepare-release", "skipped")]
    : []
  if (previous) history.push(job(previous, "failure"))
  return simulate(`
    INPUT_REF=$SHA WINDOWS_SIGNING_POLICY="" INCLUDE_ANDROID=false
    HAS_UPDATER_KEYS=true HAS_UPDATER_PUBKEY=false TAURI_UPDATER_PUBKEY=""
    gh() {
      case "\${!#}" in
        */releases\\?*) echo '[[]]' ;;
        */jobs\\?*) echo "$HISTORY" ;;
        *) exit 1 ;;
      esac
    }
    curl() {
      case "\${!#}" in
        */commits/*) jq -n --arg sha "$SHA" '{sha:$sha}' ;;
        */compare/*) echo '{"status":"ahead"}' ;;
        */contents/package.json*) echo '{"version":"2.0.0"}' > "$3"; echo 200 ;;
        */contents/packages/server-rs/*) echo macos_bundle_resources_dir > "$3"; echo 200 ;;
        */contents/scripts/rune/bundle-ios.sh*) echo 404 ;;
        *) exit 1 ;;
      esac
    }
    (${rune.gate.steps[0].run})
    grep '^new_plan=' out
  `, { CHANNEL: channel, SHARED_RELEASE_TAG: shared ? "v2.0.0" : "", HISTORY: JSON.stringify([{ jobs: history }]) })
}

test("only the unified wrapper may have prepared a release before the first plan", { skip, timeout: 30000 }, () => {
  for (const channel of ["stable", "alpha"]) assert.equal(retryBeforePlan(channel), "new_plan=true")
  const refused = /original authenticated Rune release plan is required/
  assert.throws(() => retryBeforePlan("stable", "rune-release / prepare-release"), refused)
  assert.throws(() => retryBeforePlan("alpha", "rune-release / build-rune-web"), refused)
  assert.throws(() => retryBeforePlan("stable", "prepare-release", false), refused)
})

const fixtures = `
  TAG="v$VERSION"
  SHARED_RELEASE_TAG=$TAG
  IS_PRERELEASE=$PRERELEASE
  TARGET=$SHA
  PLAN_ARTIFACT_ID=99
  printf '%s\\n' run_id=123 channel="$CHANNEL" input_ref="$SHA" run=true sha="$SHA" base_version=2.0.0 \
    version="$VERSION" tag="$TAG" prerelease="$PRERELEASE" android_release="\${ANDROID_SIGNED:-false}" updater_pubkey_sha256="$(printf 'b%.0s' {1..64})" > plan
  read -r PLAN_SHA256 _ < <(sha256sum plan)
  PLAN_MARKER="<!-- rune-release-plan: run_id=123 plan_artifact_id=99 plan_sha256=$PLAN_SHA256 sha=$SHA tag=$TAG channel=$CHANNEL -->"
  jq -n --arg tag "$TAG" --arg sha "$SHA" --argjson pre "$PRERELEASE" --arg body "Notes
$PLAN_MARKER" '{id:42,draft:true,tag_name:$tag,target_commitish:$sha,prerelease:$pre,body:$body}' > release
  gh() {
    case "\${!#}" in
      */actions/artifacts/99) jq -n --arg digest "sha256:$PLAN_SHA256" \
        '{id:99,workflow_run:{id:123},expired:false,name:"rune-release-plan-a1",digest:$digest}' ;;
      */actions/artifacts/99/zip) cat plan ;;
      */releases/42) cat release ;;
      */releases/42/assets\\?*) jq -s '[.]' assets ;;
      */releases\\?*) jq -s 'map([.])' release other-channel ;;
      *)
        [[ "$*" == "api -X PATCH repos/test/repo/releases/42 "* ]] || exit 1
        if [[ -f published ]]; then echo "Unexpected PATCH after publication" >&2; exit 1; fi
        for field in "$@"; do
          case "$field" in
            draft=false) echo published >> writes; jq '.draft=false' release > next; mv next release ;;
            body=*) jq --arg body "\${field#body=}" '.body=$body' release > next; mv next release ;;
          esac
        done ;;
    esac
  }
  : > other-channel
`

for (const channel of ["stable", "alpha"]) {
  const version = channel === "stable" ? "2.0.0" : "2.0.0-dev-20260101-120000-aaaaaaaa"
  const env = { VERSION: version, PRERELEASE: String(channel === "alpha"), CHANNEL: channel, IOS_ENABLED: String(channel === "stable"),
    WIN_RELEASE_SIGNED: String(channel === "stable"), ANDROID_SIGNED: String(channel === "stable"), ANDROID_VERSION_CODE: "42" }
  test(`${channel}: promotion rechecks the APK and tag; published retries retain the proof without writing`, { skip, timeout: 30000 }, () => {
    const verify = rune["publish-rune-updater"].steps.at(-1).run
    const publish = wrapper["publish-release"].steps.at(-1).run
    const output = simulate(`${fixtures}
      PUBLISH_RELEASE=false INCLUDE_ANDROID=true ANDROID_ENABLED=true VERIFIED_MANIFEST=true
      for platform in windows-x64 macos-arm64 macos-x64 linux-x64 linux-arm64; do
        case "$platform" in
          windows-*) ext=-setup.exe; server=.zip ;;
          macos-*) ext=.app.tar.gz; server=.tar.gz ;;
          linux-*) ext=.AppImage; server=.tar.gz ;;
        esac
        mkdir -p rune-release-artifacts/{"$platform","server-$platform"}
        touch "rune-release-artifacts/$platform/CodeNomad-$platform-$VERSION$ext"
        touch "rune-release-artifacts/server-$platform/CodeNomad-Server-$platform-$VERSION$server"
      done
      apk="CodeNomad-android-arm64-$VERSION"
      if [[ $ANDROID_SIGNED == false ]]; then apk+="-debug"; fi
      mkdir rune-release-artifacts/android-arm64
      touch "rune-release-artifacts/android-arm64/$apk.apk" latest-rune.json.sig
      if [[ "$IOS_ENABLED" == true ]]; then
        mkdir rune-release-artifacts/ios-arm64
        touch "rune-release-artifacts/ios-arm64/CodeNomad-ios-$VERSION-unsigned.ipa"
      fi
      echo '{"platforms":{"android-arm64":{}}}' > latest-rune.json
      printf '%s\\n' rune-release-artifacts/*/* latest-rune.json* | jq -R --arg digest "sha256:$(sha256sum latest-rune.json | cut -d' ' -f1)" \
        --argjson size "$(stat -c %s latest-rune.json)" --arg empty "sha256:$(sha256sum latest-rune.json.sig | cut -d' ' -f1)" '
          split("/")[-1] as $name | {name:$name, size:0, digest:$empty, label:null, state:"uploaded"}
          | if $name == "latest-rune.json" then .size=$size | .digest=$digest
            elif $name | endswith(".apk") then .label=($name+" (versionCode 42)") else . end' > assets
      curl() { [[ "\${!#}" == */git/ref/tags/* ]] || exit 1; echo 404; }
      verify_draft() (
        jq --slurpfile assets assets '.assets=$assets' release > next; mv next release
        ${verify}
      )
      if [[ "$IOS_ENABLED" == true ]]; then
        # All website downloads and the signed manifest are present, but the IPA upload is missing.
        mv assets complete
        jq 'select(.name | endswith(".ipa") | not)' complete > assets
        set +e
        verify_draft >log 2>&1
        status=$?
        set -e
        [[ $status != 0 && ! -f writes ]] && grep -q 'failed pre-promotion verification' log || { cat log >&2; exit 1; }
        jq -e '.draft and (.body | contains("rune-release-promotion:") | not)' release >/dev/null
        mv complete assets
      fi
      verify_draft >&2
      jq -e '.draft' release >/dev/null
      cp release verified
      for invalid in "<!-- rune-release-plan: run_id=123 " "\${PLAN_MARKER/plan_artifact_id=99/plan_artifact_id=98}"; do
        jq --arg bad "$invalid" '.body |= (split("\\n") | .[1]=$bad | join("\\n"))' verified > release
        set +e
        (${publish}) >&2
        status=$?
        set -e
        [[ $status != 0 && ! -f writes ]] || { echo "Accepted invalid plan: $invalid" >&2; exit 1; }
      done
      mv verified release
      # Only the outer publish job is retried, after another channel or a tag change.
      other_release() {
        jq -n --arg code "$1" --argjson pre "$PRERELEASE" '{id:43,draft:false,prerelease:($pre|not),assets:[
          {state:"uploaded",name:"CodeNomad-Rune-android-arm64-other.apk",label:("other (versionCode "+$code+")")}
        ]}' > other-channel
      }
      refuse_publish() {
        set +e
        (${publish}) >log 2>&1
        status=$?
        set -e
        [[ $status != 0 && ! -f writes ]] && grep -q "$1" log || { cat log >&2; echo "Expected refusal: $1" >&2; exit 1; }
      }
      if [[ "$CHANNEL" == stable ]]; then
        other_release 43
        refuse_publish versionCode
        other_release 42
        refuse_publish versionCode
        other_release 41
      else
        curl() {
          case "\${!#}" in
            */git/ref/tags/*) jq -n --arg tag "$TAG" '{ref:("refs/tags/"+$tag),object:{type:"tag",sha:("c"*40)}}' > "$3" ;;
            */git/tags/*) jq -n --arg sha "$commit" '{object:{type:"commit",sha:$sha}}' > "$3" ;;
            *) exit 1 ;;
          esac
          echo 200
        }
        commit=$(printf 'd%.0s' {1..40})
        refuse_publish "expected commit"
        commit=$SHA
      fi
      (${publish}) >&2
      mv writes published
      other_release 43
      # Retry only publish-release: the full gate hasn't rechecked the published tag.
      if [[ "$CHANNEL" == stable ]]; then
        refuse_publish "tag ref"
        curl() { echo '[]' > "$3"; echo 200; }
        refuse_publish "tag ref"
      else
        commit=$(printf 'd%.0s' {1..40})
        refuse_publish "expected commit"
        commit=$SHA
        (${publish}) >&2
      fi
      # Replay the full gate against the published release. Stand in for ZIP transport only.
      unzip() { if [[ $1 == -Z1 ]]; then echo rune-release-plan.txt; else cat "$2"; fi; }
      curl() {
        case "\${!#}" in
          */compare/*) echo '{"status":"ahead"}' ;;
          */git/ref/tags/*) jq -n --arg sha "$SHA" --arg tag "$TAG" \
            '{ref:("refs/tags/"+$tag),object:{type:"commit",sha:$sha}}' > "$3"; echo 200 ;;
          */contents/package.json*) echo '{"version":"2.0.0"}' > "$3"; echo 200 ;;
          */contents/scripts/rune/bundle-android.mjs*) echo 'assembleRelease release: --version-code' > "$3"; echo 200 ;;
          */contents/packages/server-rs/*) echo macos_bundle_resources_dir > "$3"; echo 200 ;;
          *"/contents/scripts/rune/bundle-ios.sh?ref=$SHA")
            if [[ "$IOS_ENABLED" == true ]]; then echo 200; else echo 404; fi ;;
          *) exit 1 ;;
        esac
      }
      INPUT_REF=$SHA WINDOWS_SIGNING_POLICY=""
      (${prepare.steps.find((step) => step.id === "release").run}) >&2
      (${rune.gate.steps[0].run}) >&2
      (${publish}) >&2
      cat published
      jq -r '.body | split("\\n")[0]' release
      grep -E '^(release_id|ios_release|already_published|published_release_id|published_win_release_signed)=' out
    `, env)
    assert.deepEqual(output.split(/\r?\n/), [
      "published", "Notes", "release_id=42", `ios_release=${env.IOS_ENABLED}`, "already_published=true", "published_release_id=42",
      `published_win_release_signed=${env.WIN_RELEASE_SIGNED}`,
    ])
  })
}

function preview(env) {
  return simulate(`${fixtures}
    curl() {
      case "\${!#}" in
        */compare/*) echo '{"status":"ahead"}' ;;
        */git/ref/heads/dev) echo '{"object":{"sha":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}}' ;;
        */commits/aaaaaaaa*) echo '{"commit":{"committer":{"date":"2026-01-01T12:00:00Z"}}}' ;;
        */commits/*) echo '{"commit":{"committer":{"date":"2026-02-01T10:00:00Z"}}}' ;;
        */contents/package.json*) echo '{"content":"eyJ2ZXJzaW9uIjoiMi4wLjAifQ=="}' ;;
        */releases/tags/*) echo "\${STATUS:-200}" ;;
        */releases\\?per_page=100) jq -n --arg tag "$LAST_TAG" '[{draft:false,tag_name:"v2.0.0"},{draft:false,tag_name:$tag}]' ;;
        *) exit 1 ;;
      esac
    }
    (${dev.gate.steps[0].run})
    cat out
  `, { CHANNEL: "alpha", PRERELEASE: "true", VERSION: "2.0.0-dev-20260101-120000-aaaaaaaa", ...env })
}

test("a full dev retry uses its previous tag even after dev advances", { skip }, () => {
  for (const suffix of ["", "-000000017"]) {
    const output = preview({ VERSION: `2.0.0-dev-20260101-120000-aaaaaaaa${suffix}` })
    assert.equal(output, `run=true\ndev_sha=${"a".repeat(40)}\nversion_suffix=-dev-20260101-120000-aaaaaaaa${suffix}`)
  }
})

test("only a fresh manual run repeats a published preview; drafts remain resumable", { skip }, () => {
  const scheduled = { GITHUB_RUN_ATTEMPT: "1", GITHUB_EVENT_NAME: "schedule" }
  const expected = `dev_sha=${"b".repeat(40)}\nversion_suffix=-dev-20260201-100000-bbbbbbbb`
  assert.equal(preview(scheduled), `run=false\n${expected}`)
  assert.equal(preview({ ...scheduled, STATUS: "404" }), `run=true\n${expected}`)
  assert.equal(preview({ GITHUB_RUN_ATTEMPT: "1" }), `run=true\n${expected}-000000017`)
})

test("a manual run publishes the chosen dev commit unless a newer preview is out", { skip }, () => {
  const chosen = { GITHUB_RUN_ATTEMPT: "1", STATUS: "404", REQUESTED_SHA: "a".repeat(40) }
  assert.equal(
    preview({ ...chosen, LAST_TAG: "v2.0.0-dev-20260101-110000-cccccccc" }),
    `run=true\ndev_sha=${"a".repeat(40)}\nversion_suffix=-dev-20260101-120000-aaaaaaaa`,
  )
  assert.throws(
    () => preview({ ...chosen, LAST_TAG: "v2.0.0-dev-20260101-130000-cccccccc" }),
    /older than the last published preview/,
  )
})
