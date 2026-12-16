# Télécharger CodeNomad

Gratuit et open source (MIT). L’application de bureau inclut `codenomad-rs` et se connecte à votre service OpenCode ; vérifiez les [prérequis](install.md#requirements).

## Applications de bureau et mobiles {#desktop}

Sur ordinateur, le bouton automatique et le tableau ci-dessous téléchargent la dernière version stable de CodeNomad. Sur téléphone ou tablette, le bouton automatique ouvre le [guide d’accès mobile](mobile.md). Les préversions et versions alpha sont disponibles sur la [page des versions](https://github.com/NeuralNomadsAI/CodeNomad/releases).

{{release}}

{{download-button}}

| Plateforme | Téléchargement | Remarques |
| --- | --- | --- |
| Windows 10 ou ultérieur | [Installateur, x64](release:rune-windows-x64) | Installateur par utilisateur (`setup.exe`) ; aperçus intégrés via WebView2. |
| macOS 14 ou ultérieur (aperçus par profil) | [Archive, Apple Silicon](release:rune-macos-arm64) · [Archive, Intel](release:rune-macos-x64) | Extrait `CodeNomad.app` ; aperçus intégrés via WKWebView. |
| Linux (glibc 2.35+ x64 / 2.39+ arm64) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | Requiert les pilotes Vulkan/OpenGL et WebKitGTK 4.1 pour les aperçus intégrés. |
| Android 8.0 (API 26) ou ultérieur | [APK signé, arm64](release:rune-android-arm64) | Client distant pour un hôte CodeNomad actif ; voir [Accès mobile](mobile.md#android-app). |
| iPhone et iPad | [Dernière version](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | Fichier non signé `CodeNomad-ios-<version>-unsigned.ipa` ; voir [Installation sur iPhone et iPad](mobile.md#ios-app). |

Les versions de bureau embarquent l’application native, le backend `codenomad-rs` et le paquet navigateur WebAssembly, avec mises à jour intégrées et sans Node.js ni npm requis. L’automatisation native du navigateur par les agents est prise en charge sous Windows, macOS et Linux ; macOS et Linux utilisent des aperçus WebKit avec des limites de densité et de saisie propres au moteur. Sous Linux, les aperçus intégrés exigent une fenêtre X11 ; les fenêtres Wayland natives sont incompatibles. [Détails par plateforme](install.md#desktop-downloads).

## Serveur Rust autonome {#standalone-server}

Pour installer CodeNomad sans interface graphique, téléchargez l’archive correspondant à votre plateforme. Chaque archive contient `codenomad-rs`, son interface web et ses plugins.

| Plateforme | Téléchargement |
| --- | --- |
| Windows 10 ou ultérieur | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | [Archive, Apple Silicon](release:server-macos-arm64) · [Archive, Intel](release:server-macos-x64) |
| Linux | [Archive, x64](release:server-linux-x64) · [Archive, arm64](release:server-linux-arm64) |

Pour installer la dernière version stable du serveur en une commande (pour les préversions, définissez `CODENOMAD_UPDATE_FEED=preview`, ou redirigez vers `sh -s -- --channel preview` sur macOS et Linux), utilisez le script ci-dessous. Sur macOS et Linux, `python3`, `curl` et `tar` doivent être dans votre `PATH`. Le programme d’installation vérifie l’archive à l’aide du condensat SHA-256 si `latest-rune.json` le fournit :

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## Gestionnaires de paquets et serveur autonome {#package-managers}

Sur Windows, installez les versions stables signées via WinGet avec `winget install NeuralNomadsAI.CodeNomad`, ou utilisez le [programme d’installation](#desktop) ci-dessus.

Pour exécuter CodeNomad comme serveur autonome et l’utiliser dans un navigateur, démarrez `codenomad-rs` sur l’hôte avec son dossier d’interface WebAssembly `public/` :

```sh
codenomad-rs serve --generate-token
```

Sous Windows, après l’installation en une commande, rouvrez le terminal pour charger le `PATH` utilisateur. Au besoin, remplacez `codenomad-rs` par `& "$env:LOCALAPPDATA\Programs\CodeNomad Server\codenomad-rs.exe"` dans PowerShell. Sous macOS et Linux, le lien symbolique par défaut est `~/.local/bin/codenomad-rs` ; utilisez ce chemin si `~/.local/bin` est hors du `PATH`. Sous macOS et Linux, le programme d’installation conserve le `PATH` existant.

La page du [serveur autonome](server.md#run) couvre la première connexion, l’emplacement du paquet d’interface, les adresses et l’authentification ; les [prérequis](install.md#requirements) indiquent Git et OpenCode (aucun environnement Node.js n’est requis sur l’hôte serveur).

## Installation et premier lancement {#verify-and-install}

Téléchargez uniquement depuis cette page ou les [versions officielles](https://github.com/NeuralNomadsAI/CodeNomad/releases), et n’exécutez jamais une archive non fiable simplement pour contourner un avertissement.

- **Linux** : rendez l’AppImage exécutable (ou lancez-la avec `--appimage-extract-and-run` si FUSE est indisponible) ; voir [Installer sous Linux](install.md#linux-install).
- **macOS** : extrayez `CodeNomad.app` ; si macOS bloque le premier lancement, voir [Quarantaine macOS](troubleshooting.md#macos-quarantine).
- **Android** : installez l’APK et appairez-le avec votre hôte. Pour une préversion `-debug.apk`, installez les mises à jour manuellement. Voir [Application Android](mobile.md#android-app).
- **Hôte du serveur** : installez Git et une version compatible de la CLI OpenCode (voir les [prérequis](install.md#requirements)). Sur ordinateur, [sélectionnez OpenCode au premier lancement](install.md#first-launch).
