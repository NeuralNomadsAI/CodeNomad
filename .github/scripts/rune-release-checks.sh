#!/usr/bin/env bash
# Shared by the Rune draft verifier and the unified publisher, including job-only retries.
check_tag_binding() {
  local require_exists="${1:-false}" encoded_tag body_file status curl_rc=0 exact obj_type obj_sha hops=0
  encoded_tag=$(jq -rn --arg tag "$TAG" '$tag | @uri')
  body_file=$(mktemp)
  status=$(curl -sSL -o "$body_file" -w '%{http_code}' \
    -H "Authorization: Bearer ${GH_TOKEN}" \
    -H "Accept: application/vnd.github+json" \
    -H "X-GitHub-Api-Version: 2022-11-28" \
    "https://api.github.com/repos/${GITHUB_REPOSITORY}/git/ref/tags/${encoded_tag}") || curl_rc=$?
  if (( curl_rc != 0 )); then
    echo "Failed to query tag ref ${TAG} (curl exit ${curl_rc})" >&2
    rm -f "$body_file"
    exit 1
  fi
  if [[ "$status" == 404 && "$require_exists" != true ]]; then
    rm -f "$body_file"
    return 0
  fi
  if [[ "$status" != 200 ]]; then
    echo "GitHub API error (HTTP ${status}) checking tag ref ${TAG}" >&2
    rm -f "$body_file"
    exit 1
  fi
  exact=$(jq -c --arg ref "refs/tags/${TAG}" '
    if type == "object" then
      if .ref == $ref then . else empty end
    elif type == "array" then
      ([.[] | select(.ref == $ref)] | if length <= 1 then .[0] // empty else error("Ambiguous tag ref") end)
    else
      error("Unexpected tag ref response")
    end
  ' "$body_file")
  rm -f "$body_file"
  if [[ -z "$exact" ]]; then
    if [[ "$require_exists" == true ]]; then
      echo "Exact tag ref refs/tags/${TAG} was not found" >&2
      exit 1
    fi
    return 0
  fi
  obj_type=$(jq -r '.object.type // empty' <<< "$exact")
  obj_sha=$(jq -r '.object.sha // empty' <<< "$exact")
  while [[ "$obj_type" == tag ]]; do
    hops=$((hops + 1))
    if (( hops > 5 )); then
      echo "Annotated tag ${TAG} exceeded dereference depth" >&2
      exit 1
    fi
    if ! [[ "$obj_sha" =~ ^[0-9a-f]{40}$ ]]; then
      echo "Invalid tag object SHA for ${TAG}" >&2
      exit 1
    fi
    body_file=$(mktemp)
    curl_rc=0
    status=$(curl -sSL -o "$body_file" -w '%{http_code}' \
      -H "Authorization: Bearer ${GH_TOKEN}" \
      -H "Accept: application/vnd.github+json" \
      -H "X-GitHub-Api-Version: 2022-11-28" \
      "https://api.github.com/repos/${GITHUB_REPOSITORY}/git/tags/${obj_sha}") || curl_rc=$?
    if (( curl_rc != 0 )) || [[ "$status" != 200 ]]; then
      echo "Failed to dereference annotated tag ${TAG} (${obj_sha}, HTTP ${status}, curl ${curl_rc})" >&2
      rm -f "$body_file"
      exit 1
    fi
    obj_type=$(jq -r '.object.type // empty' "$body_file")
    obj_sha=$(jq -r '.object.sha // empty' "$body_file")
    rm -f "$body_file"
  done
  if [[ "$obj_type" != commit || "$obj_sha" != "$SHA" ]]; then
    echo "Tag ${TAG} points to ${obj_type}:${obj_sha}, expected commit:${SHA}" >&2
    exit 1
  fi
}

check_android_progression() {
  local codes draft_all_apks draft_apks draft_code published_code
  codes=$(gh api --paginate --slurp "repos/${GITHUB_REPOSITORY}/releases?per_page=100" | jq -r \
    --argjson release "$RELEASE_ID" --arg apk "$APK_NAME" '
      [ .[][] | . as $r | .assets[]
        | select(.state == "uploaded" and ((.name | startswith("CodeNomad-android-arm64-")) or (.name | startswith("CodeNomad-Rune-android-arm64-"))))
        | {draft: $r.draft, id: $r.id, name, code: ([(.label // "") | capture(" \\(versionCode (?<code>[1-9][0-9]{0,9})\\)$").code | tonumber][0] // 0)} ]
      | (map(select(.draft and .id == $release))) as $draft_all
      | (map(select(.draft and .id == $release and .name == $apk))) as $matching
      | [($draft_all | length), ($matching | length), ($matching[0].code // 0), (map(select(.draft == false) | .code) | max // 0)] | @tsv
    ')
  read -r draft_all_apks draft_apks draft_code published_code <<< "$codes"
  if [[ "$ANDROID_ENABLED" == true ]]; then
    if ! [[ "$ANDROID_VERSION_CODE" =~ ^[1-9][0-9]{0,9}$ ]] ||
        (( draft_all_apks != 1 || draft_apks != 1 || draft_code != ANDROID_VERSION_CODE || draft_code <= published_code )); then
      echo "The draft needs the APK from this run with a newer versionCode. Re-run all jobs." >&2
      exit 1
    fi
  elif (( draft_all_apks > 0 )); then
    echo "The draft contains an Android APK. Start the release with Android enabled to replace it." >&2
    exit 1
  fi
}
