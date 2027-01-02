# CodeNomad

[English](../README.md) · **Français** · [Deutsch](README.de.md) · [Español](README.es.md) · [Русский](README.ru.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md) · [한국어](README.ko.md) · [עברית](README.he.md) · [Türkçe](README.tr.md) · [नेपाली](README.ne.md)

## L'espace de travail OpenCode natif en Rust pour les développeurs

**CodeNomad (`v2.1.2`)** est un espace de travail natif en **Rust** pour OpenCode sur ordinateur, navigateur et mobile, associant une interface GPU native et le serveur Rust autonome toujours actif (`codenomad-rs`). Une seule base de code Rust cible **Windows, macOS (Apple Silicon et Intel `x64`), Linux, les navigateurs WebAssembly, Android et iOS**, sans aucun plugin à installer dans OpenCode et sans Node.js ni npm à l'exécution.

> OpenCode vous donne le moteur. CodeNomad vous donne l'espace de travail.

![Aperçu rapide de CodeNomad : Missions récursives, filtres de messages en temps réel, diffs Git côte à côte, aperçu web intégré et paramètres natifs](screenshots/codenomad-2.0-tour.gif)

*Interface CodeNomad (palette Classic sombre) avec données de démonstration.*

[Télécharger CodeNomad](https://codenomad.neuralnomadsai.org/fr/download.html) · [Aide en français (10 langues)](https://codenomad.neuralnomadsai.org/fr/) · [Dernière version stable v2.1.2](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) · [Lire le guide français sur GitHub](help/fr/index.md)

---

## Ce qui distingue CodeNomad v2.1.2

- **Zéro plugin dans OpenCode et serveur Rust toujours actif** : requiert **OpenCode `v2.6.7` ou ultérieur**. Les outils d'agent, les Missions, la reprise sur quota et la lecture d'historique tournent directement dans `codenomad-rs`, sans rien installer dans OpenCode (un nettoyage automatique retire les anciens fichiers de plugin au démarrage). Tant que la machine reste allumée, les agents et les Missions continuent après fermeture des fenêtres ; après un redémarrage du serveur, les fenêtres se reconnectent automatiquement en conservant brouillons, fichiers ouverts et dialogues.
- **Espace multi-backends dans une seule fenêtre et Contrôle à distance** : ouvrez vos dépôts locaux côte à côte avec des projets hébergés sur plusieurs serveurs distants appairés dans les onglets d'une même fenêtre (chaque création, clonage, onglet temporaire et réglage s'applique au serveur de l'onglet actif). Activez le **Contrôle à distance** chiffré de bout en bout via [OpenTunnel](https://github.com/anomalyco/opentunnel) sans port entrant, mot de passe ni VPN, ou appairez en **HTTPS direct** sur votre réseau local ou Tailscale (les appareils restent appairés au renouvellement du certificat à 30 jours dès que l'hôte tourne en `2.1.2` avant expiration ; gestion et révocation dans **Paramètres → Accès distant**).
- **Missions récursives et Vue nodale** : confiez un travail trop vaste pour une seule conversation à un agent coordinateur qui le découpe en tâches dépendantes confiées à des sessions OpenCode natives. Suivez l'avancement dans la **Vue nodale** en direct, avec des **Scénarios** (`custom`, `debug`, `wayfinder`, `delivery`, `compare`), des exécutions programmées ou déclenchées par événement et des rapports structurés.
- **Fil direct et ponts Telegram, Discord et Slack** : retrouvez dans **Fil direct** les messages courts et formulaires de questions de vos agents, avec Markdown et pièces jointes (jusqu'à 10 fichiers, 20 Mio au total). Configurez **Telegram, Discord ou Slack** dans **Paramètres → Chat** (messages localisés dans les 10 langues de l'application) pour répondre depuis n'importe où sans adresse publique ni port ouvert.
- **Voix, dictée en direct et appels vocaux** : configurez vos fournisseurs une seule fois dans **Paramètres → Fournisseurs → Voix**. Profitez des appels vocaux en direct (Gemini Live / OpenAI Realtime), de la lecture vocale des réponses, de la dictée en flux continu avec OpenAI `gpt-live-transcribe`, de la saisie vocale Windows, de la dictée Système sur l'appareil sous Android 12+ et de la dictée locale hors ligne Hex sur ordinateur.
- **Sessions, recherche d'historique et worktrees Git** : parcourez les familles de sessions imbriquées, bifurquez des conversations, importez ou exportez en JSON, recherchez dans tout l'historique inter-projets et inter-worktrees avec aperçus sur la chronologie, créez et changez de worktrees Git, relisez vos diffs en ligne ou côte à côte, posez des questions latérales avec `/btw` et bénéficiez de la reprise automatique après quota. `.codenomad/design/` est exclu de Git par défaut.
- **Aperçu web indépendant par onglet, extensions de panneau et SideCars** : chaque onglet dispose de sa propre page et taille d'aperçu web (même lorsque deux onglets affichent la même conversation), accessible aussi depuis un appareil distant appairé. Aperçus natifs intégrés sur Windows (WebView2), macOS (WKWebView), Linux (WebKitGTK 4.1 sous X11/XWayland) et Android WebView, extensions JS/TS isolées dans le panneau droit (dont **Design**) et outils web de confiance en **SideCars**.
- **Conçu pour s'adapter** : profils multi-fenêtres avec conservation des brouillons et de la position de lecture, palette de commandes, raccourcis configurables, palettes claires et sombres et **10 langues d'interface** (avec polices CJK et IME Linux X11 `fcitx5` / `rime`).

---

## Démarrage rapide

### Applications de bureau et mobiles

Téléchargez la dernière version stable (`v2.1.2`) depuis la [page de téléchargement française](https://codenomad.neuralnomadsai.org/fr/download.html) ou [GitHub Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest). Les préversions (`vX.Y.Z-dev-*`) et builds Alpha sont publiés sur la même page Releases.

| Plateforme | Paquet | Architectures | Remarques |
| --- | --- | --- | --- |
| Windows | `CodeNomad-windows-x64-<version>-setup.exe` | x64 | Installateur par utilisateur, Windows 10+, aperçus WebView2 |
| macOS | `CodeNomad-macos-<arch>-<version>.app.tar.gz` | Apple Silicon (`arm64`), Intel (`x64`) | Extrait `CodeNomad.app`, aperçus WKWebView (isolés par profil sur macOS 14+) |
| Linux | `CodeNomad-linux-<arch>-<version>.AppImage` | x64, arm64 | x64 compilé sur Ubuntu 22.04 (glibc 2.35+), arm64 sur Ubuntu 24.04 (glibc 2.39+), WebKitGTK 4.1 sous X11/XWayland |
| Android | `CodeNomad-android-arm64-<version>.apk` | arm64 | Android 8.0 (API 26)+ ; APK signé avec lecteur QR et mises à jour intégrées |
| iOS | `CodeNomad-ios-<version>-unsigned.ipa` | arm64 | iOS 16+ ; paquet non signé pour installation par sideloading |

**Gestionnaires de paquets :**

- **Windows (WinGet, `2.1.2`)** :

```powershell
winget install NeuralNomadsAI.CodeNomad
```

- **Arch Linux (AUR, maintenu par la communauté)** : paquet [`codenomad-bin`](https://aur.archlinux.org/packages/codenomad-bin) (`x86_64`).

**Lancement AppImage sous Linux :** installez d'abord les bibliothèques GTK 3 et WebKitGTK 4.1 de votre distribution, puis lancez (remplacez le nom par le fichier téléchargé) :

```bash
appimage=./CodeNomad-linux-x64-2.1.2.AppImage
chmod +x "$appimage"
"$appimage"
```

Sans FUSE (par exemple dans un conteneur), ajoutez `--appimage-extract-and-run`. Les paquets de bureau incluent `CodeNomad`, `codenomad-rs` et l'interface WebAssembly (`public/`), vérifient les mises à jour signées dans l'application et ne demandent ni Node.js ni npm.

Si vous utilisez un **Mac Intel (`macos-x64`)**, consultez le [guide dédié OpenCode et CodeNomad sur Mac Intel](https://neuralnomadsai.org/blog/intel-mac-coding-agent-opencode-codenomad/).

### Serveur autonome (`codenomad-rs`)

Exécutez `codenomad-rs` sur n'importe quel hôte et connectez-vous depuis l'application de bureau, un navigateur WebAssembly ou l'application Android/iOS.

**Installation en une commande** (installe la dernière version stable de `codenomad-rs` et son dossier `public/` WebAssembly) :

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

**Contrôle à distance sans écran** (sans mot de passe ni port entrant) :

```bash
codenomad-rs serve --remote-control
```

Une fois le tunnel prêt, le terminal affiche un lien d'appairage à usage unique et un QR code. Appairez d'autres appareils avec `codenomad-rs pair`, mettez le serveur à jour sur place avec `codenomad-rs --upgrade`, ou démarrez avec un jeton local via `codenomad-rs serve --generate-token`. Voir le [guide du serveur autonome](help/fr/server.md) pour toutes les options CLI et TLS.

---

## Prérequis et OpenCode V2

- **[OpenCode V2](https://opencode.ai/v2/docs/)** : version **2.6.7** ou plus récente requise. Installez ou sélectionnez OpenCode depuis **Paramètres → OpenCode** ou avec `codenomad-rs opencode install`. CodeNomad partage le même service OpenCode que votre terminal : fermer un onglet, une fenêtre ou choisir **Fichier → Quitter complètement** (qui arrête `codenomad-rs`) laisse OpenCode en marche.
- **[Git](https://git-scm.com/downloads)** : requis dans le `PATH` du backend pour les dépôts, diffs et worktrees (un Git présent uniquement dans WSL ne suffit pas pour un backend Windows). Sans Git, CodeNomad fonctionne en mode dossier seul.
- **Sans Node.js ni npm** : aucune dépendance Node.js n'est requise à l'exécution sur ordinateur comme sur serveur autonome.

---

## SideCars

Les SideCars ouvrent dans un onglet CodeNomad des outils web de confiance hébergés sur la boucle locale du serveur (`127.0.0.1:<port>`), comme OpenVSCode Server ou `ttyd`. Lancez votre service puis ajoutez-le dans **Paramètres → SideCars**. Les SideCars locaux disposent des mêmes droits que l'application : n'ajoutez que des services de confiance. Voir [Browser Automation](../dev-docs/BROWSER_AUTOMATION.md).

---

## Dépannage

<details>
<summary><strong>macOS : « CodeNomad.app est endommagé et ne peut pas être ouvert »</strong></summary>

Indicateur Gatekeeper pour une archive non notariée. Après avoir vérifié la provenance du téléchargement, retirez l'attribut de quarantaine :

```bash
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

Sur Mac Intel, vérifiez aussi **Réglages Système → Confidentialité et sécurité** au premier lancement.
</details>

<details>
<summary><strong>Linux : AppImage sans FUSE ou souci d'aperçu WebKitGTK</strong></summary>

Sans FUSE :

```bash
./CodeNomad-linux-x64-2.1.2.AppImage --appimage-extract-and-run
```

Les aperçus intégrés WebKitGTK nécessitent une session X11 ou XWayland. En cas de problème de rendu NVIDIA DMA-BUF/GBM, essayez :

```bash
WEBKIT_DISABLE_DMABUF_RENDERER=1 ./CodeNomad-linux-x64-2.1.2.AppImage
```
</details>

---

## Compiler depuis les sources et contribuer

CodeNomad est développé principalement en Rust (la compilation depuis les sources demande Rust `1.99.1`, Git et les dépendances système ; le serveur autonome se trouve dans [`packages/server-rs`](../packages/server-rs)). Consultez [BUILD.md](../BUILD.md) pour la compilation ordinateur, WebAssembly et mobile, ainsi que [CONTRIBUTING.md](../CONTRIBUTING.md) pour les tests et les pull requests.

---

## Guides, benchmarks et liens utiles

- [Site produit et documentation CodeNomad (10 langues)](https://codenomad.neuralnomadsai.org/) · [Documentation française](https://codenomad.neuralnomadsai.org/fr/)
- [Dernière version stable (GitHub Releases)](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest)
- [Architecture zéro plugin et benchmarks CodeNomad 2.1](https://neuralnomadsai.org/blog/codenomad-2-1-zero-plugin-architecture-and-benchmarks/)
- [Comparatif CodeNomad vs OpenCode Desktop](https://neuralnomadsai.org/compare/codenomad-vs-opencode-desktop/)
- [Guide Mac Intel (`macos-x64`) pour OpenCode et CodeNomad](https://neuralnomadsai.org/blog/intel-mac-coding-agent-opencode-codenomad/)
- [Journal des versions stables (Changelog)](https://neuralnomadsai.org/changelog/)

---

## Communauté

[![GitHub stars](https://img.shields.io/github/stars/NeuralNomadsAI/CodeNomad?style=flat-square&label=GitHub%20stars)](https://github.com/NeuralNomadsAI/CodeNomad)

<a href="https://www.star-history.com/?repos=NeuralNomadsAI%2FCodeNomad&amp;type=date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date&amp;theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date" />
    <img alt="CodeNomad star history" src="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date" />
  </picture>
</a>

---

**Conçu avec ♥ par [Neural Nomads](https://neuralnomadsai.org)** · [Licence MIT](../LICENSE) · [Politique de confidentialité](../PRIVACY.md) · [Politique de signature de code](../CODE_SIGNING.md)
