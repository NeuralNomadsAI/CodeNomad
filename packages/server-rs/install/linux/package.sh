#!/usr/bin/env bash
# package.sh <version> <codenomad-rs binary> <output parent> <cnrs-release> <release.key> <serial> [next release.pub]
# Builds <output parent>/codenomad-rs-<version>/: the binary (its --version must
# be <version>), VERSION,
# MANIFEST (serial, announced next key), SHA256SUMS and SHA256SUMS.minisig.
source "$(dirname "$0")/common.sh"
[ $# -eq 6 ] || [ $# -eq 7 ] || die "usage: package.sh <version> <binary> <output-parent> <cnrs-release> <release.key> <serial> [next.pub]"
version=$1 binary=$2 parent=$3 tool=$4 key=$5 serial=$6 next=${7:-}
built=$("$binary" --version) || die "binary does not report a version"
[ "$built" = "$version" ] || die "binary version $built differs from release version $version"
out=$parent/codenomad-rs-$version
rm -rf "$out.tmp"
mkdir -p "$out.tmp"
install -m 0755 "$binary" "$out.tmp/codenomad-rs"
printf '%s\n' "$version" > "$out.tmp/VERSION"
"$tool" manifest "$out.tmp" "$serial" ${next:+"$next"} >/dev/null || die "invalid serial or next key"
chmod 0644 "$out.tmp/MANIFEST"
(cd "$out.tmp" && find . -type f ! -name SHA256SUMS -printf '%P\n' | LC_ALL=C sort | xargs sha256sum > SHA256SUMS)
"$tool" sign "$out.tmp" "$key" >/dev/null || die "signing failed"
if [ -d "$out" ]; then
  cmp -s "$out.tmp/SHA256SUMS" "$out/SHA256SUMS" || die "$out exists with other contents"
  rm -rf "$out.tmp"
else
  mv -T "$out.tmp" "$out"
fi
printf '%s\n' "$out"
