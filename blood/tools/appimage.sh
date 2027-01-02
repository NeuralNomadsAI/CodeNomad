#!/usr/bin/env bash
# Packs out/codenomad as one file a Linux user keeps and opens, with its name and icon: tools/appimage.sh <version> [<out>].
# As the Rust application's (.github/workflows/reusable-rune-release.yml). Publishes nothing.
set -euo pipefail
cd "$(dirname "$0")/.."
version=${1:?the version} out=${2:-out/CodeNomad-linux-x64-$1.AppImage}
tool=${APPIMAGETOOL:-$HOME/.cache/appimagetool-1.9.1}
if [ ! -x "$tool" ]; then
  mkdir -p "$(dirname "$tool")"
  curl -fsSL https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage -o "$tool.part"
  chmod 755 "$tool.part"; mv "$tool.part" "$tool"
fi
folder=$(mktemp -d); trap 'rm -rf "$folder"' EXIT
install -D -m 755 out/codenomad "$folder/usr/bin/codenomad"
cp ../images/CodeNomad-Icon.png "$folder/codenomad.png"
cat >"$folder/codenomad.desktop" <<'EOF'
[Desktop Entry]
Name=CodeNomad
Exec=codenomad
Icon=codenomad
StartupWMClass=codenomad
Type=Application
Categories=Development;
StartupNotify=true
EOF
ln -s usr/bin/codenomad "$folder/AppRun"
chmod 755 "$folder"
APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64 VERSION=$version "$tool" --no-appstream "$folder" "$out"
