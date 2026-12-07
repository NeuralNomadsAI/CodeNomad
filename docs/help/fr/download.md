# Télécharger CodeNomad

Gratuit et open source (MIT). L’application de bureau inclut `codenomad-rs` et se connecte à votre service OpenCode ; vérifiez les [prérequis](install.md#requirements).

## Applications de bureau et mobiles {#desktop}

{{release}}

{{download-button}}

| Plateforme | Téléchargement | Remarques |
| --- | --- | --- |
| Windows 10 ou ultérieur | [Installateur, x64](release:rune-windows-x64) | Installateur par utilisateur (`setup.exe`) ; aperçus intégrés via WebView2. |
| macOS 14 ou ultérieur (aperçus par profil) | [Archive, Apple Silicon](release:rune-macos-arm64) · [Archive, Intel](release:rune-macos-x64) | Extrait `CodeNomad Rune.app` ; aperçus intégrés via WKWebView. |
| Linux (glibc 2.35+ x64 / 2.39+ arm64) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | Requiert les pilotes Vulkan/OpenGL et WebKitGTK 4.1 pour les aperçus intégrés. |
| Android 8.0 (API 26) ou ultérieur | [APK signé, arm64](release:rune-android-arm64) | Client distant pour un hôte CodeNomad actif ; voir [Accès mobile](mobile.md#android-app). |
| iPhone et iPad | [IPA non signé](https://github.com/NeuralNomadsAI/CodeNomad/releases) | Voir [Installation sur iPhone et iPad](mobile.md#ios-app). |

Les versions de bureau embarquent l’application native, le backend `codenomad-rs` et le paquet navigateur WebAssembly, avec mises à jour intégrées et sans Node.js ni npm requis. L’automatisation native du navigateur par les agents est prise en charge sous Windows, macOS et Linux ; macOS et Linux utilisent des aperçus WebKit avec des limites de densité et de saisie propres au moteur. [Détails par plateforme](install.md#desktop-downloads).

## Serveur Rust autonome {#standalone-server}

Exécutez CodeNomad en serveur autonome sans Node.js avec l’archive native `codenomad-rs` (livrée avec l’interface web et les plugins) :

| Plateforme | Serveur Rust autonome (`codenomad-rs`) |
| --- | --- |
| Windows 10 ou ultérieur | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | [Archive, Apple Silicon](release:server-macos-arm64) · [Archive, Intel](release:server-macos-x64) |
| Linux | [Archive, x64](release:server-linux-x64) · [Archive, arm64](release:server-linux-arm64) |

Installez en une commande et mettez à jour avec `codenomad-rs --upgrade`. Le programme vérifie l’archive si `latest-rune.json` contient un condensat SHA-256 :

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## Gestionnaires de paquets et serveur autonome {#package-managers}

WinGet propose CodeNomad 1.x sous `NeuralNomadsAI.CodeNomad`. Pour installer CodeNomad 2.0 sous Windows, sélectionnez une préversion publique `v2.0.0-dev-*` dans les [versions GitHub](https://github.com/NeuralNomadsAI/CodeNomad/releases), puis exécutez son fichier `CodeNomad-Rune-windows-x64-<version>-setup.exe`.

Pour exécuter CodeNomad comme serveur autonome et l’utiliser dans un navigateur, démarrez `codenomad-rs` sur l’hôte avec son dossier d’interface WebAssembly `public/` :

```sh
codenomad-rs serve --generate-token
```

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
