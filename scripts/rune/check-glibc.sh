#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C

limit=$1
shift
for elf in "$@"; do
  # Capture readelf's status separately so a malformed/missing ELF fails the build.
  versions=$(readelf --version-info --wide "$elf")
  newest=$(sed -nE 's/.*Name: GLIBC_([0-9]+(\.[0-9]+)+) .*/\1/p' <<< "$versions" | sort -V | tail -n 1)
  if [[ -z "$newest" ]]; then
    echo "$elf: no GLIBC version requirements found" >&2
    exit 1
  fi
  echo "$elf: requires GLIBC_$newest (maximum GLIBC_$limit)"
  if [[ $(printf '%s\n' "$newest" "$limit" | sort -V | tail -n 1) != "$limit" ]]; then
    exit 1
  fi
done
