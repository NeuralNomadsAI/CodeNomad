# Dépannage

Trouvez le message ou le symptôme, puis suivez les étapes.

## Un dossier ne s’ouvre pas {#opencode-runtime}

### Ouverture impossible · Vérifiez le dossier ou la session {#opening-failed}

1. Vérifiez que le dossier existe toujours sur l’ordinateur qui exécute CodeNomad.
2. Vérifiez qu’OpenCode est installé : dans **Paramètres → OpenCode**, choisissez **Installer et démarrer OpenCode** si c’est proposé.

Si OpenCode n’est pas installé, l’ouverture d’un projet l’indique et propose **Ouvrir les paramètres OpenCode**. Choisissez-y **Installer et démarrer OpenCode**, puis le projet s’ouvre tout seul.

### Mise à jour d’OpenCode requise · version installée {version}, minimum {minimum} {#opencode-update-required}

Choisissez **Ouvrir les paramètres OpenCode**, mettez OpenCode à jour, puis **Réessayer**. Voir [Configuration d’OpenCode](opencode.md).

### OpenCode ne répond toujours pas {#opencode-service}

1. Dans **Paramètres → OpenCode**, choisissez **Vérifier l’état et les mises à jour**.
2. Choisissez **Connecter et continuer** ou **Redémarrer le service partagé**, selon ce qui est proposé.

Un [redémarrage interrompt le travail dans toutes les applications connectées](opencode.md#maintenance).

Sous Windows, CodeNomad ne peut pas lancer un OpenCode installé dans WSL : [faites tourner CodeNomad dans WSL](opencode.md#execution-host) ou installez OpenCode sous Windows.

## Git est absent {#git-and-workspaces}

**Git n’est pas disponible pour CodeNomad.** [Installez Git](install.md#requirements) sur l’ordinateur qui contient vos dossiers, puis choisissez **Fichier → Quitter complètement** et rouvrez CodeNomad. Un Git installé seulement dans WSL ne compte pas pour Windows.

**Ce dossier n’est pas un dépôt Git.** Choisissez [**Initialiser Git**](files.md#initialize-git) si vous voulez des worktrees, des changements et des commits. Les conversations fonctionnent sans.

Si un worktree ne peut pas s’ouvrir, ouvrez directement son dossier. Ne forcez pas sa suppression pour régler cela : vous perdriez ses fichiers non validés.

## Connexion {#login-and-tls}

| Ce que vous voyez | Ce qu’il faut faire |
| --- | --- |
| **Connexion impossible · Vérifiez l’adresse et le mot de passe** | Vérifiez l’adresse et le mot de passe du serveur, et qu’il est en marche. |
| **Connexion au serveur de cet ordinateur impossible · Choisissez Fichier → Quitter complètement, puis relancez CodeNomad** | Faites ce qu’il indique. Le démarrage suivant peut prendre jusqu’à une minute. Si le message revient, redémarrez l’ordinateur. |
| **Se reconnecter à CodeNomad** | Saisissez le nom d’utilisateur et le mot de passe, puis **Se connecter**. Laissez la page ouverte pour garder vos brouillons. |
| **Appairer à nouveau cet appareil** | Voir [l’appairage](#pairing). |
| **Instance déconnectée** | Choisissez **Fermer l’onglet**, vérifiez le serveur, puis rouvrez le dossier. |
| Erreur de nom ou de confiance du certificat | Comparez l’adresse au certificat et faites confiance à son émetteur. Si la clé du certificat généré par CodeNomad a été remplacée, appairez de nouveau. Voir [les certificats](remote-access.md#generated-certificates). |
| Connexion refusée | Vérifiez l’adresse, le port, le réglage HTTP ou HTTPS et le pare-feu. |

## Appairage du Contrôle à distance {#pairing}

1. Sur l’ordinateur qui exécute CodeNomad, [créez un nouveau lien](remote-control.md#start-and-pair).
2. Ouvrez-le, ou scannez son QR code, sur l’autre appareil avant qu’il expire. Chaque lien fonctionne une seule fois.
3. Choisissez **Vérifier la connexion**.

Un appareil révoqué ou inutilisé trop longtemps doit être [appairé de nouveau](remote-control.md#re-pair).

## L’application ne démarre pas {#desktop-launch}

### Quarantaine macOS {#macos-quarantine}

macOS peut bloquer une version téléchargée la première fois. Vérifiez qu’elle vient bien de la version officielle avant de l’autoriser.

Après le message indiquant que CodeNomad n’a pas été ouvert, ouvrez **Réglages Système → Confidentialité et sécurité**, choisissez **Ouvrir quand même** pour CodeNomad et confirmez. Ou retirez la marque de quarantaine :

```sh
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

Cela ne répare pas un téléchargement abîmé et ne rend pas sûr un fichier inconnu.

### Graphismes et FUSE sous Linux {#linux-graphics}

Sans FUSE, lancez l’AppImage ainsi (utilisez `arm64` sur un ordinateur ARM) :

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Si la fenêtre ne s’ouvre pas ou reste vide, vérifiez vos pilotes graphiques (sous Debian ou Ubuntu, `libvulkan1` et `mesa-vulkan-drivers`), ou essayez d’afficher sans la carte graphique :

```sh
RUNE_CPU_FIRST=only ./CodeNomad-linux-x64-<version>.AppImage
```

Démarrez l’AppImage depuis un terminal pour lire les erreurs. Vérifiez que le fichier correspond à votre processeur. Voir [Installer sous Linux](install.md#linux-install).

## CodeNomad s’est arrêté dans le navigateur {#web-crash}

**CodeNomad s’est arrêté** signifie que l’interface web a planté. Choisissez **Recharger** : le travail en cours continue sur le serveur. Si cela se reproduit, signalez-le avec l’erreur affichée sous le message. Voir [Journaux et diagnostics](#diagnostics).

## Un plugin, une extension ou la chronologie manque {#providers-and-addons}

| Ce que vous voyez | Ce qu’il faut faire |
| --- | --- |
| Un plugin ajouté a échoué ou affiche **Non confirmé** | Vérifiez son nom, sa version et l’accès au registre depuis l’ordinateur qui exécute OpenCode, puis cherchez dans le journal la référence indiquée dans son infobulle. **Non confirmé** apparaît aussi pour un plugin désactivé. |
| Une extension installée manque | Activez-la dans [la personnalisation du panneau](extensions.md). |
| **Chronologie complète indisponible** | Choisissez **Réessayer**. |

Voir aussi [Fournisseurs](providers.md) et [Intégrations](integrations.md).

## L’historique ne peut pas être lu {#history-and-requests}

- **Historique illisible : CodeNomad doit tourner sur le même système qu’OpenCode.** Faites tourner CodeNomad sur le même système, par exemple dans WSL.
- **Historique illisible : mettez CodeNomad à jour pour cette version d’OpenCode.** [Mettez CodeNomad à jour](updates.md).

D’ici là, seuls les derniers messages sont affichés.

Si un nettoyage a été annulé ou seulement fait en partie, lisez sa progression avant d’en lancer un autre : annuler ne défait pas ce qui a déjà été envoyé. Ne modifiez jamais la base de données d’OpenCode. Voir [Historique](history.md).

## Journaux et diagnostics sûrs {#diagnostics}

- **Paramètres → OpenCode → Afficher les journaux OpenCode** montre la fin du journal. **Niveau de journalisation d’OpenCode** enregistre plus de détails.
- **Paramètres → Info → Diagnostics** propose **Signaler un bug**, **Copier dans le presse-papiers** et **Télécharger .txt**.

Avant de partager des journaux ou un rapport, retirez les mots de passe, les liens d’appairage, les adresses réseau, les chemins privés et le texte des conversations. Voir [Signaler un bug](support.md#report-a-bug).
