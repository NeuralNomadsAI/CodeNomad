#!/usr/bin/env bash
# Builds out/codenomad: the application, which holds its server (proved by one-linux.sh), and out/codenomad-dictation. Needs the Blood that workspace.blood names, on PATH or in /opt/blood-<version>, Clang 19+, wgpu-native in
# /usr/local and the development packages listed in D:\diskitude-blood's .github/workflows/build.yml.
# CN_PUBLIC is the built web interface (scripts/rune/bundle-web.mjs), which goes inside the program.
# Publishes nothing: a Blood build is never offered to users of the Rust application.
set -euo pipefail
public=$(realpath "${CN_PUBLIC:?the built web interface, which a phone opens from a pairing link}")
cd "$(dirname "$0")/.."
mkdir -p out
export PATH="/opt/blood-$(sed -n 's/.*toolchain: "\(.*\)".*/\1/p' workspace.blood):$PATH"
# Blood targets AVX2 machines by default; before `std`, which is compiled for it too.
export BLOOD_CPU="${BLOOD_CPU:-x86-64-v2}"
# In WSL, the fork commit package.lock pins, as tools/fork-env.ps1 serves it (FORK.md).
served="/mnt/r/cn-blood/blood-fork/served/$(sed -n '/commit: "/{s/.*"\(.*\)".*/\1/p;q;}' package.lock).git"
if [ -d "$served" ]; then
  export BLOOD_PKG_OFFICIAL_REPO="$served"
  tag=$(git -C "$served" tag)
  export BLOOD_STD_STORE="$HOME/.cache/cn-blood-std/$tag-$(git -C "$served" rev-parse "$tag:std")"
  if [ ! -e "$BLOOD_STD_STORE/sysroot.k2" ]; then
    src=$(mktemp -d)
    git -C "$served" archive "$tag" std | tar -x -C "$src"
    echo 'Workspace { members: ["std"] }' > "$src/workspace.blood"
    mkdir -p "$(dirname "$BLOOD_STD_STORE")"
    (cd "$src" && BLOOD_STD_STORE= blood --no-color build --std-store "$BLOOD_STD_STORE")
    rm -rf "$src"
  fi
fi
# A member only for the time of the build, as in desktop.ps1.
cp workspace.blood workspace.blood.before
trap 'mv workspace.blood.before workspace.blood' EXIT
sed -i 's|members: \["\*", |&"app/desktop", |' workspace.blood
blood --no-color build cn.desktop.main "$@" -o out/codenomad
strip out/codenomad
node tools/pack-ui.mjs out/codenomad "$public"
# See dictation/package.blood.
BLOOD_CPU=x86-64-v3 blood --no-color build cn.dictation.main --release -o out/codenomad-dictation
strip out/codenomad-dictation
cp dictation/NOTICE.txt out/codenomad-dictation.txt
cp dictation/silero_vad.onnx.gz out/codenomad-dictation.onnx.gz
