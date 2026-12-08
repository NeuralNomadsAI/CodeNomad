# Télécharger CodeNomad

Gratuit et open source (MIT). L’application de bureau inclut `codenomad-rs` et se connecte à votre service OpenCode ; vérifiez les [prérequis](install.md#requirements).

## Applications de bureau et mobiles {#desktop}

Ce guide concerne CodeNomad 2.0. Sur la [page des versions](https://github.com/NeuralNomadsAI/CodeNomad/releases), choisissez l’aperçu 2.0 le plus récent, puis le fichier indiqué dans la colonne Aperçu. Dans les noms ci-dessous, `<version>` correspond au tag de la version sélectionnée sans le `v` initial. Sur ordinateur, le bouton automatique et la colonne Stable pointent vers la dernière version stable. Sur téléphone ou tablette, le bouton automatique ouvre le [guide d’accès mobile](mobile.md).

{{release}}

{{download-button}}

| Plateforme | Fichier de préversion 2.0 | Stable | Remarques |
| --- | --- | --- | --- |
| Windows 10 ou ultérieur | `CodeNomad-Rune-windows-x64-<version>-setup.exe` | [Installateur, x64](release:rune-windows-x64) | Installateur par utilisateur (`setup.exe`) ; aperçus intégrés via WebView2. |
| macOS 14 ou ultérieur (aperçus par profil) | `CodeNomad-Rune-macos-<arch>-<version>.app.tar.gz` (`arm64` / `x64`) | [Archive, Apple Silicon](release:rune-macos-arm64) · [Archive, Intel](release:rune-macos-x64) | Extrait `CodeNomad Rune.app` ; aperçus intégrés via WKWebView. |
| Linux (glibc 2.35+ x64 / 2.39+ arm64) | `CodeNomad-Rune-linux-<arch>-<version>.AppImage` (`x64` / `arm64`) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | Requiert les pilotes Vulkan/OpenGL et WebKitGTK 4.1 pour les aperçus intégrés. |
| Android 8.0 (API 26) ou ultérieur | `CodeNomad-Rune-android-arm64-<version>.apk` | [APK signé, arm64](release:rune-android-arm64) | Client distant pour un hôte CodeNomad actif ; voir [Accès mobile](mobile.md#android-app). |
| iPhone et iPad | `CodeNomad-Rune-ios-<version>-unsigned.ipa` | [Stable](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | Voir [Installation sur iPhone et iPad](mobile.md#ios-app). |

Les versions de bureau embarquent l’application native, le backend `codenomad-rs` et le paquet navigateur WebAssembly, avec mises à jour intégrées et sans Node.js ni npm requis. L’automatisation native du navigateur par les agents est prise en charge sous Windows, macOS et Linux ; macOS et Linux utilisent des aperçus WebKit avec des limites de densité et de saisie propres au moteur. Sous Linux, les aperçus intégrés exigent une fenêtre X11 ; les fenêtres Wayland natives sont incompatibles. [Détails par plateforme](install.md#desktop-downloads).

## Serveur Rust autonome {#standalone-server}

Pour installer CodeNomad 2.0 sans interface graphique, trouvez l’aperçu 2.0 le plus récent sur la [page des versions](https://github.com/NeuralNomadsAI/CodeNomad/releases) et choisissez l’archive correspondante. Chaque archive contient `codenomad-rs`, son interface web et ses plugins.

| Plateforme | Fichier de préversion 2.0 | Stable |
| --- | --- | --- |
| Windows 10 ou ultérieur | `CodeNomad-Server-windows-x64-<version>.zip` | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | `CodeNomad-Server-macos-<arch>-<version>.tar.gz` (`arm64` / `x64`) | [Archive, Apple Silicon](release:server-macos-arm64) · [Archive, Intel](release:server-macos-x64) |
| Linux | `CodeNomad-Server-linux-<arch>-<version>.tar.gz` (`x64` / `arm64`) | [Archive, x64](release:server-linux-x64) · [Archive, arm64](release:server-linux-arm64) |

Pour l’installation en une commande, sélectionnez explicitement le canal d’aperçu. Il suit la dernière version admissible ; pour une version précise, utilisez plutôt son archive. Sur macOS et Linux, `python3`, `curl` et `tar` doivent être dans votre `PATH`. Le programme d’installation vérifie l’archive à l’aide du condensat SHA-256 si `latest-rune.json` le fournit :

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh -s -- --channel preview

# Windows (PowerShell)
& ([scriptblock]::Create((irm 'https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1'))) -Channel preview
```

## Gestionnaires de paquets et serveur autonome {#package-managers}

WinGet propose CodeNomad 1.x sous `NeuralNomadsAI.CodeNomad`. Pour CodeNomad 2.0 sur Windows, utilisez le [programme d’installation de la préversion](#desktop) ci-dessus.

Pour exécuter CodeNomad comme serveur autonome et l’utiliser dans un navigateur, démarrez `codenomad-rs` sur l’hôte avec son dossier d’interface WebAssembly `public/` :

```sh
codenomad-rs serve --generate-token
```

Sous Windows, après l’installation en une commande, rouvrez le terminal pour charger le `PATH` utilisateur. Au besoin, remplacez `codenomad-rs` par `& "$env:LOCALAPPDATA\Programs\CodeNomad Server\codenomad-rs.exe"` dans PowerShell. Sous macOS et Linux, le lien symbolique par défaut est `~/.local/bin/codenomad-rs` ; utilisez ce chemin si `~/.local/bin` est hors du `PATH`. Sous macOS et Linux, le programme d’installation conserve le `PATH` existant.

La page du [serveur autonome](server.md#run) couvre la première connexion, l’emplacement du paquet d’interface, les adresses et l’authentification ; les [prérequis](install.md#requirements) indiquent Git et OpenCode (aucun environnement Node.js n’est requis sur l’hôte serveur).

## Installation et premier lancement {#verify-and-install}

Téléchargez uniquement depuis cette page ou les [versions officielles](https://github.com/NeuralNomadsAI/CodeNomad/releases), et n’exécutez jamais une archive non fiable simplement pour contourner un avertissement.

- **Linux** : rendez l’AppImage exécutable (ou lancez-la avec `--appimage-extract-and-run` si FUSE est indisponible) ; voir [Installer sous Linux](install.md#linux-install).
- **macOS** : extrayez `CodeNomad Rune.app` ; si macOS bloque le premier lancement, voir [Quarantaine macOS](troubleshooting.md#macos-quarantine).
- **Android** : installez l’APK signé et appairez-le avec votre hôte ; voir [Application Android](mobile.md#android-app).
- **Hôte du serveur** : installez Git et une version compatible de la CLI OpenCode (voir les [prérequis](install.md#requirements)). Sur ordinateur, [sélectionnez OpenCode au premier lancement](install.md#first-launch).

## Soutenir le développement {#support-development}

La page [Soutenir CodeNomad](sponsor.md) explique pourquoi le parrainage compte et comment il est géré.

{{funding}}
