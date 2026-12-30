# Installer CodeNomad

Installez l’application, vérifiez qu’OpenCode est prêt et ouvrez votre premier dossier. Prenez le fichier pour votre système sur la page [Télécharger](download.md).

**Vous voulez seulement le serveur et son interface web ?** Allez directement à [Serveur autonome](server.md).

## Installer l’application {#desktop-downloads}

| Votre système | Ce qu’il faut faire |
| --- | --- |
| Windows | Lancez le programme d’installation. |
| macOS | Extrayez l’archive et ouvrez `CodeNomad.app`. Si macOS la bloque, voir [les problèmes de lancement](troubleshooting.md#desktop-launch). |
| Linux | [Rendez l’AppImage exécutable](#linux-install), puis lancez-la. |
| Android | [Installez l’APK](mobile.md#android-app), puis appairez-le avec un ordinateur qui exécute CodeNomad. |
| iPhone, iPad | Il faut iOS 16 ou une version plus récente. [Installez l’application hors App Store](mobile.md#ios-app), puis appairez-la de la même façon. |

Sous Windows, macOS et Linux, l’application inclut son serveur CodeNomad et n’a besoin ni de Node.js ni de npm. OpenCode et Git s’installent à part. [Les aperçus web et les actions des agents dans le navigateur](browser-sidecars.md#signins-automation) diffèrent d’un système à l’autre.

## Installer sous Linux {#linux-install}

Dans le dossier de votre téléchargement, avec le vrai processeur (`x64` ou `arm64`) et la vraie version :

```sh
chmod +x CodeNomad-linux-x64-<version>.AppImage
./CodeNomad-linux-x64-<version>.AppImage
```

Sans FUSE, lancez-la ainsi :

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Pour les erreurs d’affichage ou de FUSE, voir [Graphismes et FUSE sous Linux](troubleshooting.md#linux-graphics).

## Premier lancement {#first-launch}

1. **Vérifiez OpenCode.** Ouvrez **Paramètres → OpenCode**. S’il manque OpenCode, choisissez **Installer et démarrer OpenCode**. Si le vôtre est antérieur à la version 2.6.7, utilisez la mise à jour ou le remplacement proposés à cet endroit.
2. **Installez Git** si vous ne l’avez pas (voir [ce qu’il vous faut](#requirements)).
3. **Connectez un fournisseur de modèles** dans **Paramètres → Fournisseurs** : voir [connecter un fournisseur](providers.md#connect).
4. **Ouvrez un dossier.** Dans l’onglet vide, sous **Parcourir**, choisissez **Cet ordinateur**, prenez le dossier de votre projet et choisissez **Ouvrir**.

Choisissez ensuite **Nouvelle session** pour commencer une [conversation](conversations.md).

Si un dossier ne s’ouvre pas parce qu’OpenCode est trop ancien, choisissez **Ouvrir les paramètres OpenCode**, faites la mise à jour, puis **Réessayer**. Pour choisir une installation précise ou redémarrer le service OpenCode, voir [Configuration d’OpenCode](opencode.md).

## Ce qu’il vous faut {#requirements}

- **OpenCode 2.6.7 ou une version plus récente**, sur l’ordinateur qui contient vos dossiers. Les [versions](opencode.md#versions) plus récentes conviennent aussi.
- **Git**, sur ce même ordinateur et dans son `PATH`, pour les worktrees, les changements et les commits. CodeNomad ne l’inclut pas. Sans Git, vous pouvez tout de même [parler aux agents](projects.md#initialize-git).

Pour installer Git sous Windows, utilisez [Git for Windows](https://gitforwindows.org/) et autorisez son usage depuis la ligne de commande et d’autres logiciels. Une copie installée seulement dans WSL ne compte pas. Sous macOS et Linux, suivez [les instructions de Git](https://git-scm.com/downloads).

Sous Windows, après avoir installé Git ou modifié le `PATH`, choisissez **Paramètres → Info → Dépannage → Redémarrer le serveur**. Sous macOS et Linux, un Git installé dans un dossier déjà présent dans le `PATH` ne demande aucun redémarrage ; après avoir modifié le `PATH`, choisissez **Arrêter le serveur** au même endroit, fermez votre session sur l’ordinateur, rouvrez-la et lancez CodeNomad.

Pour compiler CodeNomad vous-même, voir [Compiler depuis les sources](support.md#build-from-source).

## Utiliser plutôt un navigateur {#browser-install}

Sur un serveur sans l’application de bureau, lancez le [serveur autonome](server.md), avec OpenCode et Git sur la même machine. Pour atteindre depuis un autre appareil un ordinateur qui exécute CodeNomad, utilisez le [Contrôle à distance](remote-control.md) ou l’[accès direct](remote-access.md).

## Passer de CodeNomad 1.x à 2 {#upgrade-v1}

CodeNomad 2 reprend vos onglets et vos réglages de bureau sans supprimer vos données. Sous Windows, le programme d’installation ferme une version 1.x en cours, puis la remplace ainsi que ses raccourcis : enregistrez d’abord votre travail. Supprimez vous-même le dossier d’une version 1.x portable une fois que CodeNomad 2 fonctionne.

Si vous venez de la 2.0.x, lisez [Mettre à jour depuis CodeNomad 2.0.x](updates.md#from-2-0).
