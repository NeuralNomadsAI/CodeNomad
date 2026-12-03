#!/usr/bin/env bash
set -Eeuo pipefail
shopt -s inherit_errexit

release_step_error() {
  local c=${4//%/%25}
  c=${c//$'\r'/%0D}
  c=${c//$'\n'/%0A}
  printf '::error::exit %s at line %s: %s (pipeline statuses: %s)\n' "$1" "$2" "$c" "$3" >&2
}
trap 'release_step_error "$?" "$LINENO" "${PIPESTATUS[*]}" "$BASH_COMMAND"' ERR

[[ "${RELEASE_ID:-}" =~ ^[0-9]+$ ]]
[[ "${SHA:-}" =~ ^[0-9a-f]{40}$ ]]
[[ "${PLAN_ARTIFACT_ID:-}" =~ ^[0-9]+$ ]]
[[ "${PLAN_SHA256:-}" =~ ^[0-9a-f]{64}$ ]]
[[ "${GITHUB_RUN_ID:-}" =~ ^[0-9]+$ ]]
[[ -n "${TAG:-}" ]]
[[ -n "${CHANNEL:-}" ]]
[[ "${PRERELEASE:-}" == "true" || "${PRERELEASE:-}" == "false" ]]
[[ -n "${ASSET_SPECS:-}" ]]

SHARED_RELEASE_TAG="${SHARED_RELEASE_TAG:-}"
PLAN_MARKER="<!-- rune-release-plan: run_id=${GITHUB_RUN_ID} plan_artifact_id=${PLAN_ARTIFACT_ID} plan_sha256=${PLAN_SHA256} sha=${SHA} tag=${TAG} channel=${CHANNEL} -->"

ART_ROOT="${RUNNER_TEMP}/rune-progressive-upload"
rm -rf "$ART_ROOT"
mkdir -p "$ART_ROOT"
trap 'rm -rf "$ART_ROOT"' EXIT

list_release_assets() {
  gh api --paginate --slurp "repos/${GITHUB_REPOSITORY}/releases/${RELEASE_ID}/assets?per_page=100" | jq '[.[][]]'
}

verify_draft_release() {
  local rel
  rel=$(gh api "repos/${GITHUB_REPOSITORY}/releases/${RELEASE_ID}") || return 1
  jq -e --arg tag "$TAG" --arg sha "$SHA" --arg shared "$SHARED_RELEASE_TAG" --argjson pre "$PRERELEASE" --arg plan_marker "$PLAN_MARKER" '
    .draft == true and .tag_name == $tag and (($shared != "") or .target_commitish == $sha) and .prerelease == $pre
    and (([ (.body // "") | gsub("\r"; "") | split("\n")[] | select(. == $plan_marker) ] | length) == 1)
  ' <<< "$rel" >/dev/null || return 1
  printf '%s\n' "$rel"
}

delete_draft_assets_by_name() {
  local assets_json="$1" name="$2" old_asset
  while IFS= read -r old_asset; do
    [[ -n "$old_asset" ]] || continue
    [[ "$old_asset" =~ ^[0-9]+$ ]]
    gh api -X DELETE "repos/${GITHUB_REPOSITORY}/releases/assets/${old_asset}"
  done < <(jq -r --arg name "$name" '.[] | select(.name == $name) | .id' <<< "$assets_json")
}

extract_verified_zip() {
  local zip_path="$1" expected_file="$2" out_file="$3"
  python3 - "$zip_path" "$expected_file" "$out_file" <<'PY'
import shutil, stat, sys, zipfile
zip_path, expected, out_file = sys.argv[1:4]
with zipfile.ZipFile(zip_path) as zf:
    infos = zf.infolist()
    if len(infos) != 1 or infos[0].filename != expected:
        raise SystemExit(f"Unexpected zip entries: {[i.filename for i in infos]}")
    if stat.S_ISLNK(infos[0].external_attr >> 16):
        raise SystemExit(f"Refusing symlink entry: {expected}")
    with zf.open(infos[0], "r") as src, open(out_file, "wb") as dst:
        shutil.copyfileobj(src, dst)
PY
}

download_by_id() {
  local slot="$1" artifact_id="$2" name_regex="$3" expected_file="$4" expected_sha256="$5"
  [[ "$artifact_id" =~ ^[0-9]+$ ]]
  [[ "$expected_sha256" =~ ^[0-9a-f]{64}$ ]]
  local meta expected_digest zip_path zip_sha256 dest_dir out_file actual_sha256
  meta=$(gh api "repos/${GITHUB_REPOSITORY}/actions/artifacts/${artifact_id}")
  jq -e --argjson id "$artifact_id" --argjson run_id "$GITHUB_RUN_ID" --arg rx "$name_regex" \
    '.id == $id and .workflow_run.id == $run_id and .expired == false and (.name | test($rx)) and (.digest | type == "string" and test("^sha256:[0-9a-f]{64}$"))' \
    <<< "$meta" >/dev/null
  expected_digest=$(jq -r '.digest' <<< "$meta")
  zip_path=$(mktemp --suffix=.zip "${ART_ROOT}/artifact-${slot}-XXXXXX")
  gh api "repos/${GITHUB_REPOSITORY}/actions/artifacts/${artifact_id}/zip" > "$zip_path"
  read -r zip_sha256 _ < <(sha256sum "$zip_path")
  if [[ "sha256:${zip_sha256}" != "$expected_digest" ]]; then
    rm -f "$zip_path"
    echo "Artifact zip digest mismatch for ${slot} (${artifact_id}): got sha256:${zip_sha256}, expected ${expected_digest}" >&2
    exit 1
  fi
  dest_dir="${ART_ROOT}/${slot}"
  mkdir -p "$dest_dir"
  out_file="${dest_dir}/${expected_file}"
  extract_verified_zip "$zip_path" "$expected_file" "$out_file"
  rm -f "$zip_path"
  read -r actual_sha256 _ < <(sha256sum "$out_file")
  if [[ "$actual_sha256" != "$expected_sha256" ]]; then
    echo "Payload SHA-256 mismatch for ${slot} (${expected_file}): got ${actual_sha256}, expected ${expected_sha256}" >&2
    exit 1
  fi
}

INITIAL_REL=$(gh api "repos/${GITHUB_REPOSITORY}/releases/${RELEASE_ID}")
if [[ "$(jq -r '.draft' <<< "$INITIAL_REL")" != "true" ]]; then
  if jq -e --arg tag "$TAG" --arg sha "$SHA" --arg shared "$SHARED_RELEASE_TAG" --argjson pre "$PRERELEASE" --arg plan_marker "$PLAN_MARKER" --arg promo_prefix "<!-- rune-release-promotion: run_id=${GITHUB_RUN_ID} " '
    .draft == false and .tag_name == $tag and (($shared != "") or .target_commitish == $sha) and .prerelease == $pre
    and (([ (.body // "") | gsub("\r"; "") | split("\n")[] | select(. == $plan_marker) ] | length) == 1)
    and (($shared != "") or (([ (.body // "") | gsub("\r"; "") | split("\n")[] | select(startswith($promo_prefix)) ] | length) == 1))
  ' <<< "$INITIAL_REL" >/dev/null; then
    echo "Release ${RELEASE_ID} (${TAG}) was already promoted by run ${GITHUB_RUN_ID}; skipping draft asset upload."
    exit 0
  fi
  echo "Release ${RELEASE_ID} (${TAG}) is not a draft belonging to this run." >&2
  exit 1
fi

COUNT=$(jq 'length' <<< "$ASSET_SPECS")
if (( COUNT < 1 )); then
  echo "ASSET_SPECS must contain at least one asset" >&2
  exit 1
fi

VERIFY_SPECS=()
for (( i = 0; i < COUNT; i++ )); do
  spec=$(jq -c ".[$i]" <<< "$ASSET_SPECS")
  slot=$(jq -r '.slot' <<< "$spec")
  artifact_id=$(jq -r '.artifact_id' <<< "$spec")
  name_regex=$(jq -r '.name_regex' <<< "$spec")
  file_name=$(jq -r '.file_name' <<< "$spec")
  expected_sha256=$(jq -r '.sha256' <<< "$spec")
  content_type=$(jq -r '.content_type // "application/octet-stream"' <<< "$spec")
  label=$(jq -r '.label // ""' <<< "$spec")
  android_version_code=$(jq -r '.android_version_code // 0' <<< "$spec")

  download_by_id "$slot" "$artifact_id" "$name_regex" "$file_name" "$expected_sha256"
  file_path="${ART_ROOT}/${slot}/${file_name}"
  file_size=$(stat -c '%s' "$file_path")

  verify_draft_release >/dev/null
  ASSETS_JSON=$(list_release_assets)

  NEED_UPLOAD=true
  if (( android_version_code > 0 )); then
    EXISTING=$(jq -r --arg name "$file_name" '
      [.[] | select(.name == $name and .state == "uploaded")
        | (.label // "") | capture(" \\(versionCode (?<code>[1-9][0-9]{0,9})\\)$").code | tonumber] | max // 0
    ' <<< "$ASSETS_JSON")
    if (( EXISTING == android_version_code )); then
      if jq -e --arg name "$file_name" --arg digest "sha256:${expected_sha256}" --arg label "$label" \
        'any(.[]; .name == $name and .state == "uploaded" and .digest == $digest and (.label // "") == $label)' <<< "$ASSETS_JSON" >/dev/null; then
        NEED_UPLOAD=false
      fi
    elif (( EXISTING > android_version_code )); then
      echo "The draft already has an APK with versionCode ${EXISTING}. Re-run all jobs to build a newer APK." >&2
      exit 1
    fi
  else
    if jq -e --arg name "$file_name" --arg digest "sha256:${expected_sha256}" --arg label "$label" \
      'any(.[]; .name == $name and .state == "uploaded" and .digest == $digest and (.label // "") == $label)' <<< "$ASSETS_JSON" >/dev/null; then
      NEED_UPLOAD=false
    fi
  fi

  if [[ "$NEED_UPLOAD" == true ]]; then
    delete_draft_assets_by_name "$ASSETS_JSON" "$file_name"
    verify_draft_release >/dev/null
    if [[ -n "$label" ]]; then
      QUERY=$(jq -rn --arg name "$file_name" --arg label "$label" '"name=\($name | @uri)&label=\($label | @uri)"')
    else
      QUERY=$(jq -rn --arg name "$file_name" '"name=\($name | @uri)"')
    fi
    curl --fail-with-body --silent --show-error -X POST \
      -H "Authorization: Bearer ${GH_TOKEN}" \
      -H "Accept: application/vnd.github+json" \
      -H "X-GitHub-Api-Version: 2022-11-28" \
      -H "Content-Type: ${content_type}" \
      --data-binary "@${file_path}" \
      "https://uploads.github.com/repos/${GITHUB_REPOSITORY}/releases/${RELEASE_ID}/assets?${QUERY}" >/dev/null
    echo "Uploaded ${file_name} to draft release ${TAG} (${RELEASE_ID})."
  else
    echo "Draft release ${TAG} (${RELEASE_ID}) already has verified ${file_name}; skipping re-upload."
  fi

  while IFS= read -r cleanup_name; do
    [[ -n "$cleanup_name" ]] || continue
    [[ "$cleanup_name" != "$file_name" ]] || continue
    verify_draft_release >/dev/null
    ASSETS_JSON=$(list_release_assets)
    delete_draft_assets_by_name "$ASSETS_JSON" "$cleanup_name"
  done < <(jq -r '(.cleanup_names // [])[]' <<< "$spec")

  VERIFY_SPECS+=("$(jq -cn --arg name "$file_name" --argjson size "$file_size" --arg digest "sha256:${expected_sha256}" --arg label "$label" '{name: $name, size: $size, digest: $digest, label: $label}')")
done

ASSETS_JSON=$(list_release_assets)
for verify_item in "${VERIFY_SPECS[@]}"; do
  jq -e --argjson e "$verify_item" '
    ([ .[] | select(.name == $e.name and .state == "uploaded" and .size == $e.size and .digest == $e.digest and (.label // "") == $e.label) ] | length) == 1
  ' <<< "$ASSETS_JSON" >/dev/null
done
