#!/usr/bin/env bash
# Builds out/codenomad (application) and out/codenomad-rs (server). Needs `blood`, Clang 19+, wgpu-native in
# /usr/local and the development packages listed in D:\diskitude-blood's .github/workflows/build.yml.
# Publishes nothing: a Blood build is never offered to users of the Rust application.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p out
# Blood targets AVX2 machines by default.
export BLOOD_CPU="${BLOOD_CPU:-x86-64-v2}"
for target in cn.app.main.main:codenomad cn.server.main:codenomad-rs; do
  blood --no-color build "${target%:*}" -o "out/${target#*:}"
  strip "out/${target#*:}"
done
