# CodeNomad

[English](../README.md) · **Français** · [Deutsch](README.de.md) · [Español](README.es.md) · [Русский](README.ru.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md) · [עברית](README.he.md) · [Türkçe](README.tr.md) · [नेपाली](README.ne.md)

## Le client OpenCode natif en Rust pour les développeurs

**CodeNomad 2.0** est un espace de travail natif en **Rust** pour OpenCode sur ordinateur, navigateur et mobile, associant une interface GPU construite avec [Rune](https://github.com/anomalyco/rune) au serveur autonome `codenomad-rs`. Une seule base de code Rust cible **Windows, macOS, Linux, les navigateurs WebAssembly, Android et iOS**, sans Electron, Chromium ni Node.js : démarrage rapide, faible empreinte mémoire et rendu fluide sur de longues conversations et des espaces multi-projets.

> OpenCode vous donne le moteur. CodeNomad vous donne l'espace de travail.

![Aperçu rapide de CodeNomad 2.0 : Missions récursives, filtres de messages en temps réel, diffs Git côte à côte, aperçu Web intégré et réglages natifs](screenshots/codenomad-2.0-tour.gif)

*Interface CodeNomad 2.0 (palette Classic sombre) avec données de démonstration.*

[Télécharger CodeNomad](https://codenomad.neuralnomadsai.org/fr/download.html) · [Aide utilisateur (10 langues)](https://codenomad.neuralnomadsai.org/fr/) · [Lire le guide français sur GitHub](help/fr/index.md)

---

## Ce qui distingue CodeNomad 2.0

- **⚡ Architecture native en Rust avec Rune** : interface GPU native et serveur Rust (`codenomad-rs`) compilés pour ordinateur, WebAssembly, Android et iOS. Démarrage rapide, faible consommation RAM et aucune dépendance Node.js ou npm à l'exécution.
- **🌐 Vrai espace multi-backends dans une seule fenêtre** : ouvrez vos dépôts locaux côte à côte avec des projets hébergés sur plusieurs serveurs distants appairés dans les onglets de la même fenêtre. Appairez en HTTPS direct ou activez **Remote Control** via [OpenTunnel](https://github.com/anomalyco/opentunnel) sans ouvrir de port entrant.
- **🧭 Missions récursives (v3)** : confiez des tâches longues ou récurrentes à un arbre de tâches piloté par playbooks (`custom`, `debug`, `wayfinder`, `delivery`, `compare`), planifications, sous-missions parallèles et rapports avec preuves.
- **🧠 Multi-projets à grande échelle, recherche d'historique et worktrees Git** : gérez des centaines de projets et des milliers de sessions par onglets sans ralentir, recherchez dans tout l'historique inter-worktrees, filtrez le fil en temps réel et relisez vos diffs Git dans la même fenêtre.
- **💬 Conversations riches et résilience aux quotas** : Markdown, coloration syntaxique, diffs en ligne et côte à côte, diagrammes Mermaid, questions latérales `/btw`, reprise automatique sur remise à zéro de quota et rotation de comptes.
- **🧩 Extensions de panneau JS/TS et SideCars** : installez des extensions dans le panneau droit, détachez des fenêtres flottantes et ouvrez vos outils web locaux ou distants comme SideCars.
- **🔎 Aperçus navigateur pilotés par les agents** : WebView native intégrée sur Windows (WebView2), macOS (WKWebView), Linux (WebKitGTK 4.1 sur X11/XWayland) et Android WebView.
- **🎙️ Dictée et voix en direct** : dictez vos prompts, écoutez les réponses et échangez en voix directe en local comme à distance.
- **⌨️ Conçu pour s'adapter** : profils multi-fenêtres, palette de commandes, raccourcis configurables, 17 palettes claires/sombres et 10 langues d'interface (dont RTL).

---

## Démarrage rapide

### 🖥️ Applications ordinateur et mobile

Téléchargez la dernière version stable depuis la [page de téléchargement](https://codenomad.neuralnomadsai.org/fr/download.html) ou [GitHub Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases).

| Plateforme | Paquet | Architectures | Notes |
| --- | --- | --- | --- |
| Windows | `CodeNomad-windows-x64-<version>-setup.exe` | x64 | Installateur par utilisateur, Windows 10+, aperçus WebView2 |
| macOS | `CodeNomad-macos-<arch>-<version>.app.tar.gz` | Apple Silicon (`arm64`), Intel (`x64`) | Extrait `CodeNomad.app`, aperçus WKWebView (isolés par profil sur macOS 14+) |
| Linux | `CodeNomad-linux-<arch>-<version>.AppImage` | x64, arm64 | glibc 2.35+ (x64) / 2.39+ (arm64), aperçus WebKitGTK 4.1 sur X11/XWayland |
| Android | `CodeNomad-android-arm64-<version>.apk` | arm64 | Android 8.0+ ; client distant avec mises à jour intégrées vers `codenomad-rs` |
| iOS | `CodeNomad-ios-<version>-unsigned.ipa` | arm64 | iOS 16+ ; paquet non signé pour installation directe |

### 💻 Serveur autonome (`codenomad-rs`)

Lancez `codenomad-rs` sur n'importe quelle machine et connectez-vous depuis le client bureau, un navigateur WebAssembly ou l'application Android/iOS.

**Installation en une commande** :

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

**Remote Control sans écran** (sans mot de passe ni port entrant) :

```bash
codenomad-rs serve --remote-control
```

Consultez le [guide du serveur autonome](help/fr/server.md) pour toutes les options CLI et TLS.

---

## Prérequis

- **[OpenCode V2](https://opencode.ai/v2/docs/)** : **2.4.2** minimum, **2.5.1** recommandé.
- **[Git](https://git-scm.com/downloads)** : requis dans le `PATH` du backend pour les dépôts, diffs et worktrees (sans Git, CodeNomad fonctionne en mode dossier seul).

---

## Compiler depuis les sources

```bash
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
cargo +1.99.1 build --locked -p codenomad-rune-app --bin codenomad-rune
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml
```

Voir [BUILD.md](../BUILD.md) et [CONTRIBUTING.md](../CONTRIBUTING.md).

---

## Communauté

[![GitHub stars](https://img.shields.io/github/stars/NeuralNomadsAI/CodeNomad?style=flat-square&label=GitHub%20stars)](https://github.com/NeuralNomadsAI/CodeNomad)

---

**Conçu avec ♥ par [Neural Nomads](https://neuralnomadsai.org)** · [Licence MIT](../LICENSE) · [Politique de confidentialité](../PRIVACY.md) · [Politique de signature de code](../CODE_SIGNING.md)
