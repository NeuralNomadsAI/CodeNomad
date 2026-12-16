# Installer CodeNomad

Installez l’application de bureau (avec `codenomad-rs`), utilisez un [client mobile](mobile.md) avec un hôte en cours d’exécution, ou lancez le [serveur autonome](server.md). OpenCode possède le service partagé et l’historique.

## Téléchargements pour ordinateur {#desktop-downloads}

1. Ouvrez [la page de téléchargement](download.md) ou [les versions sur GitHub](https://github.com/NeuralNomadsAI/CodeNomad/releases).
2. Choisissez le paquet correspondant à votre système d’exploitation et à votre processeur.
3. Exécutez l’installateur, extrayez l’archive ou rendez l’AppImage exécutable, puis lancez CodeNomad.

| Plateforme | Paquet | Architectures | Notes de plateforme |
| --- | --- | --- | --- |
| Windows | Installateur (`CodeNomad-windows-x64-<version>-setup.exe`) | x64 | Windows 10 ou ultérieur ; les aperçus intégrés utilisent WebView2. |
| macOS | Archive (`CodeNomad-macos-<arch>-<version>.app.tar.gz`) | Apple Silicon (`arm64`), Intel (`x64`) | Extrait `CodeNomad.app` ; les aperçus intégrés utilisent WKWebView (stockages par profil sur macOS 14+). |
| Linux | AppImage (`CodeNomad-linux-<arch>-<version>.AppImage`) | x64, arm64 | Compilé sur Ubuntu 22.04 (`x64`, glibc 2.35+) et Ubuntu 24.04 (`arm64`, glibc 2.39+) ; nécessite des pilotes Vulkan/OpenGL et WebKitGTK 4.1 pour les aperçus intégrés. |
| Android | APK signé (`CodeNomad-android-arm64-<version>.apk`) | arm64 | Android 8.0 (API 26) ou ultérieur ; client distant se connectant à un hôte CodeNomad actif (voir [Accès mobile](mobile.md#android-app)). |
| iPhone, iPad | Application non signée (`CodeNomad-ios-<version>-unsigned.ipa`) | arm64 | iOS 16 ou ultérieur ; installée avec un outil externe qui la signe avec votre compte Apple ; client distant (voir [Accès mobile](mobile.md#ios-app)). |

Les versions de bureau intègrent l’application de bureau native, le backend natif `codenomad-rs` et le paquet navigateur WebAssembly ; aucune installation de Node.js ou de npm n’est donc nécessaire pour les exécuter. Git n’est pas fourni. L’automatisation native du navigateur par les agents est prise en charge sur ordinateur sous Windows, macOS et Linux ; macOS et Linux utilisent des aperçus WebKit avec des limites de densité et de saisie propres au moteur. Sous Linux, les aperçus intégrés exigent une fenêtre X11 ; les fenêtres Wayland natives sont incompatibles. Voir les [aperçus web](browser-sidecars.md#signins-automation).

Pour un téléchargement vérifié bloqué au lancement, consultez le [dépannage de plateforme](troubleshooting.md#desktop-launch). N’exécutez jamais une archive non fiable simplement pour contourner un avertissement.

## Installer sous Linux {#linux-install}

Depuis le dossier contenant votre AppImage téléchargée, remplacez l’architecture (`x64` ou `arm64`) et la version par leurs valeurs réelles :

```sh
chmod +x CodeNomad-linux-x64-<version>.AppImage
./CodeNomad-linux-x64-<version>.AppImage
```

Si FUSE est indisponible, utilisez le mode extraction et exécution de l’AppImage :

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Pour les problèmes de pilotes graphiques Linux ou de lancement FUSE, voir [Graphismes Linux et FUSE](troubleshooting.md#linux-graphics).

## Prérequis {#requirements}

| Prérequis | Où il doit être disponible | Exigence actuelle |
| --- | --- | --- |
| CLI OpenCode | Hôte d’exécution sélectionné, y compris la distribution WSL choisie le cas échéant | Minimum **2.4.2** ; **2.5.1** est la cible recommandée/qualifiée. Les versions plus récentes ou personnalisées passent une validation des contrats plutôt qu’une interdiction des versions non testées. |
| Git | `PATH` du compte du backend CodeNomad | Requis pour l’identité des dépôts, les opérations Git et les worktrees. Non fourni avec CodeNomad. |
| Dossier de travail | Disque accessible au backend | Dossier physique explicitement ouvert, pas un dossier local à l’appareil déduit par un navigateur distant ou un téléphone. |
| Chaîne d’outils de compilation *(compilations depuis les sources uniquement)* | Hôte de compilation | Rust `1.99.1`, Git et le Bun embarqué dans OpenCode épinglé dans `.opencode-bun` pour les scripts d’empaquetage et d’aide ; voir [Compiler depuis les sources](support.md#build-from-source). Les versions de bureau, les binaires autonomes `codenomad-rs` et les compilations depuis les sources ne nécessitent ni Node.js ni npm. |

Sous Windows, installez [Git for Windows](https://gitforwindows.org/) avec l’accès en ligne de commande/par les logiciels tiers activé. Une installation par utilisateur, modifiable par celui-ci, suffit. Sous macOS/Linux, suivez les [instructions Git pour votre plateforme](https://git-scm.com/downloads).

Après modification de `PATH`, quittez complètement puis relancez l’application de bureau, ou redémarrez le backend autonome sous le compte voulu. Recharger un navigateur ne met pas à jour l’environnement du backend. Un Git disponible uniquement dans WSL ne satisfait pas le besoin Git d’un backend Windows.

Sans Git, vous pouvez toujours ouvrir un dossier physique et utiliser des conversations limitées à ce répertoire, notamment pour demander de l’aide d’installation à l’agent. Les opérations de dépôt/worktree restent indisponibles ; l’accès aux sessions se limite à ce dossier exact. L’hôte d’exécution de l’agent peut différer de celui du backend : installez donc Git pour le backend, pas seulement pour le shell de l’agent.

## Sélectionner OpenCode au premier lancement {#first-launch}

1. Pendant la configuration, choisissez un exécutable existant compatible ou utilisez l’action d’installation OpenCode proposée.
2. Vérifiez l’état de l’environnement d’exécution avant d’ouvrir un projet.
3. Revenez dans **Paramètres → OpenCode** pour gérer séparément l’exécutable, l’installation et le service partagé.

CodeNomad privilégie les exécutables compatibles dans `PATH` et accepte un exécutable explicitement sélectionné. Si `PATH` lance un OpenCode plus ancien, la configuration propose, après confirmation, de remplacer un OpenCode 1.x installé avec npm, ou d’installer OpenCode 2 pour CodeNomad à côté d’une installation faite autrement, qu’elle ne modifie jamais ; voir la [configuration d’OpenCode](opencode.md#select-cli). Installer/mettre à jour une CLI ne redémarre pas silencieusement un service partagé déjà lancé. Consultez la [configuration d’OpenCode](opencode.md) pour les conséquences d’un redémarrage/rechargement, WSL et l’environnement des sessions.

## Utiliser plutôt un navigateur {#browser-install}

Installez Git et OpenCode sur l’hôte, puis suivez les [étapes de lancement du serveur](server.md) avec le binaire `codenomad-rs` et son interface WebAssembly dans `public/`. Utilisez l’URL HTTP de bouclage affichée sur l’hôte, ou un lien d’appairage par tunnel ou HTTPS direct sur un autre appareil. Laissez le serveur fonctionner pendant l’utilisation.

Pour les ports, les adresses d’écoute et TLS, consultez l’[accès direct](remote-access.md). Pour appairer un appareil sans ouvrir de ports entrants, utilisez le [Contrôle à distance](remote-control.md). Pour les commandes de développement et de création des paquets, consultez la [compilation depuis les sources](support.md#build-from-source).

## Passer de CodeNomad 1.x à 2.0 {#upgrade-v1}

CodeNomad 2.0 reprend vos onglets et votre configuration sans supprimer vos données, migre automatiquement les Missions vers le format v3 et actualise les plugins OpenCode embarqués à la connexion. Sur Windows, le programme d’installation 2.0 remplace proprement une installation 1.x existante et ses raccourcis ; supprimez manuellement une éventuelle archive portable 1.x une fois CodeNomad 2.0 lancé.
