# Dépannage

## Problèmes de lancement sur ordinateur {#desktop-launch}

### Quarantaine macOS {#macos-quarantine}

macOS peut bloquer le premier lancement d’une version en quarantaine, par exemple si Apple ne l’a pas notariée. Vérifiez l’archive auprès de la publication officielle avant d’autoriser son exécution.

1. Vérifiez l’origine du téléchargement et le chemin de l’application installée.
2. Si l’application est installée dans `/Applications/CodeNomad.app`, retirez son attribut de quarantaine :

```sh
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

3. Relancez. Pour le message **Not Opened**, vous pouvez aussi, après le lancement bloqué, choisir **Open Anyway** pour CodeNomad dans **System Settings → Privacy & Security**, puis confirmer avec votre mot de passe administrateur.

Cela change l’attribut de quarantaine macOS de cette application. Cela ne répare pas un téléchargement corrompu et ne rend pas fiable un binaire inconnu.

### Graphismes Linux et FUSE {#linux-graphics}

Si l’AppImage ne peut pas être montée faute de FUSE, utilisez le mode extraction et exécution (remplacez `x64` par `arm64` sur les hôtes ARM64) ; voir [Installation Linux](install.md#linux-install) :

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Si la fenêtre Linux ne s’ouvre pas ou reste vide, vérifiez les pilotes graphiques. Sous Debian ou Ubuntu, installez le chargeur Vulkan et les pilotes Mesa adaptés (`libvulkan1`, `mesa-vulkan-drivers`). Pour diagnostiquer le démarrage du GPU, lancez CodeNomad en mode CPU prioritaire :

```sh
RUNE_CPU_FIRST=only ./CodeNomad-linux-x64-<version>.AppImage
```

Les fenêtres opaques compatibles restent sur le rendu CPU jusqu’à ce qu’une image exige une fonction GPU. Les fenêtres transparentes peuvent encore utiliser le GPU. Si le serveur local `codenomad-rs` ne démarre pas, lancez l’AppImage dans un terminal pour lire les erreurs et vérifier l’architecture et la version de glibc.

## Git et disponibilité des espaces de travail {#git-and-workspaces}

1. Vérifiez Git dans le `PATH` du compte backend, pas seulement dans le shell de l’agent.
2. Installez Git sur cet hôte/compte s’il manque, puis redémarrez le backend CodeNomad pour hériter de l’environnement mis à jour.
3. Rouvrez/actualisez l’espace de travail et vérifiez l’état du dépôt.

Les conversations limitées au répertoire restent disponibles sans Git ; pas les commandes Git et worktree. Sous Windows, Git installé seulement dans WSL ne suffit pas au backend Windows. Un dossier connu sans dépôt peut exposer **Initialiser Git** ; un exécutable Git manquant est un autre cas et doit être corrigé d’abord. Voir [Prérequis](install.md#requirements) et [Fichiers](files.md).

Si un worktree détenu ou l’emplacement d’une conversation ne peut être vérifié, ouvrez explicitement son dossier physique au lieu d’essayer des chemins arbitraires ou modifier le stockage natif. Retirer de force un worktree peut détruire des fichiers non validés ; ne l’utilisez pas comme réparation de connexion.

## Environnement OpenCode et WSL {#opencode-runtime}

Pour modifier les variables d’environnement, utilisez **Avancé → Variables d'environnement**.

1. Ouvrez **Paramètres → OpenCode**. Vérifiez la version installée et l’état du service dans **Version d’OpenCode**, puis l’exécutable sélectionné sous **Binaire OpenCode**.
2. Utilisez l’action d’installation/mise à jour prise en charge si l’environnement requis manque. Minimum actuel : **2.6.7**.
3. Si la CLI installée diffère du service actif, décidez explicitement s’il faut redémarrer le service partagé.

Si OpenCode n’est pas installé, l’ouverture d’un projet l’indique et propose **Ouvrir les paramètres OpenCode**. Choisissez-y **Installer et démarrer OpenCode**, puis le projet s’ouvre tout seul.

Si OpenCode est plus ancien que le minimum, l’ouverture d’un projet affiche les deux versions et propose **Ouvrir les paramètres OpenCode**. Après la mise à jour, le même message propose **Redémarrer le service partagé**, puis le projet s’ouvre tout seul.

**Redémarrer le service OpenCode**, sous **Dépannage**, redémarre immédiatement. Cette action interrompt les travaux des clients connectés et conserve l’historique des sessions. **Recharger la configuration OpenCode** s’exécute aussi immédiatement ; l’action conserve le processus, recrée les Locations chargées et annule les questions et permissions en attente. Prévoyez d’interrompre le travail avant d’utiliser l’une de ces commandes.

Pour un exécutable WSL, confirmez la distribution voulue et le transfert localhost Windows. Le cycle de vie du service s’exécute dans Linux ; CodeNomad doit encore atteindre son point d’accès de boucle locale depuis Windows. Ne modifiez jamais l’enregistrement/la base du service et n’envoyez pas de signaux depuis Windows à des PID Linux supposés.

## Connexion, TLS et connectivité directe {#login-and-tls}

| Symptôme | Vérification et récupération sûres |
| --- | --- |
| **Se reconnecter à CodeNomad** | Sur HTTP de bouclage, entrez vos identifiants et choisissez **Se connecter**. Sur une connexion appairée, [appairez de nouveau](remote-control.md#re-pair). Gardez la page ouverte pour conserver les brouillons. |
| Serveur inaccessible | Vérifiez que le backend tourne et utilisez l’adresse affichée/le port réel. |
| Erreur de nom/confiance du certificat | Dans un navigateur, vérifiez que les SAN du certificat correspondent à l’IP ou au nom d’hôte, et faites confiance à l’autorité émettrice. Dans CodeNomad, si un certificat généré épinglé change, appairez de nouveau avec un lien neuf. Voir [Autorité locale générée](remote-access.md#generated-certificates). |
| Connexion directe refusée | Vérifiez les écoutes HTTP/HTTPS effectives, le pare-feu et le routage. |

Les mots de passe d’exécution doivent être fournis à chaque démarrage backend ; un mot de passe enregistré par les paramètres persiste. Voir [Sécurité](security.md), [Règles TLS/d’écoute](remote-access.md) et [Référence serveur](server.md).

## Appairage du Contrôle à distance {#pairing}

1. Sur l’hôte, créez un nouveau lien pour la connexion d’origine ([Contrôle à distance](remote-control.md#start-and-pair) ou [HTTPS direct](remote-control.md#direct-https)). Scannez le QR ou ouvrez le lien sur l’appareil voulu avant son expiration.
2. Si le client affiche **Appairer à nouveau cet appareil**, appairez depuis l’hôte puis sélectionnez **Vérifier la connexion** sur le client.

Les identifiants d’appareil révoqués ou expirés par inactivité nécessitent un réappairage. Fermer les fenêtres de bureau laisse le serveur et le Contrôle à distance actifs ; **Fichier → Quitter complètement** arrête les deux, et un service activé reprend au prochain lancement de l’application. Voir [Contrôle à distance](remote-control.md) pour les surfaces réservées à l’hôte indisponibles et la révocation.

## État des fournisseurs, plugins et extensions {#providers-and-addons}

- Un plugin ajouté a échoué ou affiche **Non confirmé** — Vérifiez le nom du paquet, sa version et l’accès au registre depuis l’hôte OpenCode. Cherchez dans le journal d’OpenCode la référence d’erreur de l’infobulle du plugin. **Non confirmé** apparaît aussi pour un plugin désactivé.
- Extension installée manquante — Activez-la dans la personnalisation du panneau.
- **Timeline complète indisponible** — Choisissez **Réessayer**.

Voir [Fournisseurs](providers.md), [Intégrations](integrations.md) et [Extensions](extensions.md).

## Historique, demandes en attente et nettoyage {#history-and-requests}

La recherche dans tout l’historique ne se limite pas aux lignes de transcription chargées. Un filtre d’affichage masque sans supprimer ; utilisez [Historique](history.md) pour distinguer recherche, compactage, nettoyage technique et suppression.

Pour un nettoyage annulé ou partiel, lisez sa progression/ses reçus avant une autre suppression. Annuler ne défait pas un lot déjà envoyé. Ne réparez pas l’historique en modifiant la base native.

- **Historique illisible : CodeNomad doit tourner sur le même système qu'OpenCode.** OpenCode tourne dans WSL ou sur un autre ordinateur : lancez CodeNomad dans ce même système.
- **Historique illisible : mettez CodeNomad à jour pour cette version d'OpenCode.** Cet OpenCode enregistre les conversations d'une façon que votre CodeNomad ne sait pas lire : mettez CodeNomad à jour.

Dans ces deux cas, seuls les derniers messages sont affichés.

## Journaux et diagnostics sûrs {#diagnostics}

1. Ouvrez **Paramètres → OpenCode → Afficher les journaux OpenCode**. La fenêtre affiche la fin du journal global de l’hôte d’exécution sélectionné (128 Kio au maximum). Choisissez **Actualiser** pour le relire.
2. Pour plus de détails, ouvrez **Niveau de logs OpenCode** dans **Paramètres → OpenCode**. Pour les journaux du serveur CodeNomad, voir les [options de ligne de commande](server.md#cli-reference).
3. Ouvrez **Paramètres → Info → Diagnostics** et utilisez **Signaler un bug**, **Copier dans le presse-papiers** ou **Télécharger .txt**.

Les détails de journalisation peuvent exposer chemins, sorties et données applicatives. Masquez identifiants, liens d’appairage, adresses réseau, chemins privés et contenu des conversations avant de partager journaux/captures. Le rapport complet inclut chemins/adresses ; le formulaire de bug prérempli les exclut volontairement. Voir [Signaler un bug](support.md#report-a-bug).
