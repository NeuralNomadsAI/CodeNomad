# Télécharger CodeNomad

Application de bureau libre et open source (MIT) pour Windows, macOS et Linux, accompagnée d’une application Android distante. Elle se connecte à votre service OpenCode ; vérifiez d’abord les [prérequis](install.md#requirements).

## Applications de bureau et Android {#desktop}

{{release}}

{{download-button}}

| Plateforme | Rune (nouvelle native) | Tauri | Electron |
| --- | --- | --- | --- |
| Windows 10 ou ultérieur | [Installateur, x64](release:rune-windows-x64) | [Installateur, x64](release:tauri-windows-x64) | [ZIP, x64](release:electron-windows-x64) |
| macOS – Rune et Tauri 14+ ; Electron 13.5+ | [Archive, Apple Silicon](release:rune-macos-arm64) · [Archive, Intel](release:rune-macos-x64) | [ZIP, Apple Silicon](release:tauri-macos-arm64) · [ZIP, Intel](release:tauri-macos-x64) | [ZIP, Apple Silicon](release:electron-macos-arm64) · [ZIP, Intel](release:electron-macos-x64) |
| Linux (testé sur Ubuntu 24.04) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | [AppImage, x64](release:tauri-linux-x64) | [Paquet Debian, x64](release:electron-linux-x64) |
| Android 8.0 (API 26) ou ultérieur | [APK signé, arm64](release:rune-android-arm64) | — | — |

Les trois distributions de bureau offrent le même espace de travail et l’automatisation native du navigateur par les agents sous Windows, macOS et Linux. Rune est la nouvelle application native Rust (embarquant le backend `codenomad-rs` sans runtime Node.js, avec Linux arm64 et un APK Android distant) ; Rune et Tauri installent les mises à jour depuis l’application, tandis qu’Electron se met à jour en téléchargeant une nouvelle version. Sous macOS/Linux, Rune et Tauri utilisent des aperçus WebKit natifs avec des limites de densité et de saisie propres au moteur. [Comparer les distributions](install.md#desktop-downloads).

## Serveur Rust autonome {#standalone-server}

Exécutez CodeNomad en serveur autonome sans Node.js avec l’archive native `codenomad-rs` (livrée avec l’interface web et les plugins) :

| Plateforme | Serveur Rust autonome (`codenomad-rs`) |
| --- | --- |
| Windows 10 ou ultérieur | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | [Archive, Apple Silicon](release:server-macos-arm64) · [Archive, Intel](release:server-macos-x64) |
| Linux | [Archive, x64](release:server-linux-x64) · [Archive, arm64](release:server-linux-arm64) |

Installez-le en une commande (vérification SHA-256 via `latest-rune.json`) puis mettez-le à jour sur place avec `codenomad-rs --upgrade` :

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## Gestionnaires de paquets {#package-managers}

Sous Windows, winget installe la distribution Rune ou la distribution Tauri :

```sh
winget install NeuralNomadsAI.CodeNomadRune
winget install NeuralNomadsAI.CodeNomad
```

Pour exécuter CodeNomad comme serveur autonome et l’utiliser dans un navigateur, lancez-le avec npm sur un hôte disposant de Node.js 24 :

```sh
npx @neuralnomads/codenomad --generate-token --launch
```

La page du [serveur autonome](server.md#run) couvre la première connexion, l’installation globale, les adresses et l’authentification ; les [prérequis](install.md#requirements) indiquent Node.js, Git et OpenCode.

## Installation et premier lancement {#verify-and-install}

Téléchargez uniquement depuis cette page ou les [versions officielles](https://github.com/NeuralNomadsAI/CodeNomad/releases), et n’exécutez jamais une archive non fiable simplement pour contourner un avertissement.

- **Linux** : rendez l’AppImage exécutable (Rune x64/arm64 ou Tauri x64) ou installez le paquet Debian Electron ; voir [Installer sous Linux](install.md#linux-install).
- **macOS** : si macOS bloque le premier lancement, voir [Quarantaine macOS](troubleshooting.md#macos-quarantine).
- **Android** : installez l’APK Rune signé et appairez-le avec un hôte CodeNomad actif ; voir [Mobile et PWA](mobile.md).
- **Toutes les plateformes** : installez Git et une CLI OpenCode compatible comme indiqué dans les [prérequis](install.md#requirements), puis [sélectionnez OpenCode au premier lancement](install.md#first-launch). Les autres problèmes de lancement sont traités dans le [dépannage](troubleshooting.md#desktop-launch).

## Soutenir le développement {#support-development}

La page [Soutenir CodeNomad](sponsor.md) explique pourquoi le parrainage compte et comment il est géré.

{{funding}}
