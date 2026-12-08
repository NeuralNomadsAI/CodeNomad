# CodeNomad

Le cockpit de codage IA pour OpenCode : un espace de travail natif sur ordinateur, dans le navigateur WebAssembly et sur Android, propulsé par `codenomad-rs`, pour les développeurs qui exécutent de nombreux agents entre projets, longues conversations et worktrees Git.

[Télécharger CodeNomad](download.md)

{{tour-video}}

## Confier le travail de longue haleine aux Missions {#missions}

Décrivez le travail une seule fois. Le coordinateur de la mission le planifie sous forme d’arbre de tâches, délègue des tâches délimitées à des conversations natives OpenCode et rend compte des résultats avec leurs preuves. Exécutez une fois, aux horaires ou intervalles choisis, ou après un changement vérifié du projet ; la création enregistre une Mission en pause que vous démarrez explicitement. Des scénarios couvrent le débogage, la livraison de produit et la comparaison de deux modèles avec un juge à l’aveugle. Voir [Missions](missions.md).

## Continuer à travailler depuis votre téléphone {#phone-access}

Le Contrôle à distance appaire un téléphone, une tablette ou un autre ordinateur avec votre backend CodeNomad en cours d’exécution grâce à un lien à usage unique ou un QR code, sans ouvrir de port réseau entrant. Depuis le téléphone, vous pouvez suivre les conversations et répondre aux questions et autorisations ; les projets, les identifiants et l’exécution des agents restent sur l’hôte. Voir [Contrôle à distance](remote-control.md) et [Mobile et PWA](mobile.md).

## S’y retrouver dans les longs historiques {#large-histories}

Recherchez dans tout l’historique enregistré d’une conversation, ou classez les résultats sur le projet ouvert et ses worktrees, y compris la sortie des outils et les réflexions si vous en avez besoin. La chronologie des messages permet de naviguer par sauts dans les longues sessions sans charger tous les messages intermédiaires. Voir [Historique, recherche et nettoyage](history.md).

## À lire en premier {#read-this-first}

CodeNomad relie votre espace de travail à un service OpenCode partagé en arrière-plan. Les sessions et les messages appartiennent à OpenCode ; les onglets, brouillons de saisie et dispositions appartiennent au client CodeNomad. Fermer un onglet de projet ferme le projet dans CodeNomad ; les sessions continuent dans OpenCode et se retrouvent en rouvrant le projet. Fermer CodeNomad n’arrête pas OpenCode.

1. Vérifiez les [prérequis de l’hôte](install.md#requirements) et la [configuration d’OpenCode](opencode.md).
2. [Ouvrez un projet](projects.md), puis choisissez les réglages Agent, Modèle et Réflexion de la conversation.
3. Vérifiez la portée concernée avant de modifier des identifiants, de redémarrer un service ou de supprimer l’historique. D’autres clients peuvent utiliser le même service natif.

Le site d’aide public fonctionne sans CodeNomad, son backend ni connexion. **Aide → Aide de CodeNomad** sur ordinateur et **Ouvrir l’aide** dans la palette de commandes l’ouvrent séparément dans la langue actuelle de l’interface. Changer de langue ne traduit pas les conversations enregistrées.

**Paramètres** ouvre la fenêtre native **Préférences** dans un client de bureau local ; les clients navigateur et distants utilisent les paramètres intégrés. Les chemins tels que **Paramètres → Fournisseurs** désignent la même section dans les deux interfaces.

Pour un espace de travail autonome dans un navigateur sur un hôte préparé, le [guide du serveur](server.md) explique comment exécuter `codenomad-rs` et ses exigences d’authentification/TLS :

```sh
codenomad-rs serve --generate-token
```

## Choisir son client {#choose-your-client}

| Fonctionnalité | Bureau local | Navigateur direct (WASM) | Application Android et Contrôle à distance |
| --- | --- | --- | --- |
| Projets, conversations, fichiers et historique | Dossiers du backend et sessions natives | Dossiers et sessions du serveur connecté | Surfaces autorisées de l’espace de travail de l’hôte (Android utilise le sélecteur de fichiers système pour les pièces jointes et les fichiers enregistrés) |
| Préférences et fenêtres de bureau | Préférences natives et plusieurs fenêtres de bureau | Paramètres intégrés dans le navigateur | Paramètres intégrés ; commandes réservées au bureau hôte indisponibles |
| Aperçu navigateur de session | WebView native (WebView2, WKWebView, WebKitGTK) sous Windows, macOS et Linux | Iframe si disponible | WebView Android dans l’application Android ; iframe dans un navigateur tant que l’hôte autorise les aperçus web |
| Automatisation native du bureau/navigateur | Fenêtres et aperçus locaux détenus | Ne remplace pas l’automatisation native du bureau | Points d’accès d’automatisation réservés à l’hôte indisponibles |
| Authentification | Initialisation locale ou session par mot de passe | Mot de passe sur la boucle locale de l’hôte ; [appairage HTTPS direct](remote-control.md#direct-https) depuis un autre appareil | [Appairage par lien ou QR](mobile.md#connect) via le Contrôle à distance ou HTTPS direct |
| Installation et mises à jour | Application native avec mises à jour signées dans l’application | Servi par `codenomad-rs` ; PWA navigateur en option en HTTPS de confiance | APK Android `arm64` signé avec mises à jour dans l’application via **Installer et redémarrer**, ou navigateur mobile/PWA |

Pour les limites précises, consultez [aperçus navigateur et SideCars](browser-sidecars.md), [Contrôle à distance](remote-control.md) et [mobile/PWA](mobile.md). Vous connecter depuis un autre appareil ne transforme pas le système de fichiers de cet appareil en espace de travail du serveur.

## Savoir à qui appartient l’état {#state-and-scope}

| Terme | Sens dans CodeNomad |
| --- | --- |
| Onglet de projet / espace de travail / instance | Connexion CodeNomad à un dossier explicitement ouvert ; plusieurs onglets peuvent utiliser le service partagé. |
| Conversation / session | Historique et exécution natifs OpenCode associés à leur répertoire. |
| Famille | Conversation et ses sous-sessions récursives ; intervient dans les déplacements, l’activité et les commandes des Missions. |
| Worktree | Copie de travail détenue d’un dépôt, sélectionnée pour la navigation ou l’emplacement des sessions. La parcourir ne déplace pas une conversation. |
| Location | Contexte d’exécution natif OpenCode propre à un répertoire ; fermer un onglet de projet ferme uniquement le projet dans CodeNomad, sans décharger la Location native. |
| Backend CodeNomad | Serveur fournissant l’espace de travail, Git, l’authentification et la connectivité des clients. Son compte et son environnement déterminent l’accès au système de fichiers du backend. |
| Configuration | Paramètres CodeNomad dans le répertoire de configuration du serveur ; les paramètres OpenCode Global/Projet ont leur propre portée native. |
| Fenêtre | Ses propres onglets, navigation, brouillons et vue restaurée. L’historique natif est partagé, pas copié pour chaque fenêtre. |
| Profil de données de bureau | Stockage natif/client choisi dans les Paramètres ; n’isole pas automatiquement les sessions OpenCode ni toute la configuration partagée. |

La racine de l’espace de travail limite les dossiers que CodeNomad ouvre ; ce n’est pas un bac à sable pour l’agent. Consultez la [sécurité](security.md) avant d’exposer un hôte ou d’autoriser un accès étendu aux outils.

## Explorer par tâche {#explore-by-task}

| Tâche | Guide |
| --- | --- |
| Installer ou servir l’espace de travail | [Installation](install.md), [Référence serveur](server.md), [Réseau et TLS](remote-access.md) |
| Travailler avec plusieurs copies de travail et conversations | [Projets](projects.md), [Conversations](conversations.md), [Fichiers](files.md) |
| Rechercher dans l’historique ou le nettoyer sans risque | [Historique](history.md) |
| Régler les permissions d’une conversation ou répondre aux demandes | [Modes de permissions](permissions.md#conversation-mode), [Questions et autorisations](permissions.md) |
| Coordonner un travail délimité ou programmé | [Missions](missions.md) |
| Configurer l’exécution et les intégrations | [OpenCode](opencode.md), [Fournisseurs](providers.md), [Intégrations](integrations.md) |
| Connecter un autre appareil | [Contrôle à distance](remote-control.md), [Sécurité](security.md), [Mobile](mobile.md) |
| Adapter l’espace de travail | [Paramètres](settings.md), [Raccourcis](shortcuts.md), [Voix](voice.md), [Extensions](extensions.md) |
| Gérer l’application native | [Bureau](desktop.md), [Aperçus navigateur et SideCars](browser-sidecars.md), [Mises à jour](updates.md) |
| Diagnostiquer ou contribuer | [Dépannage](troubleshooting.md), [Signalement de bugs et compilation depuis les sources](support.md), [Soutenir CodeNomad](sponsor.md) |

## Surveiller le travail sans le modifier {#monitor-work}

Le panneau Statut expose l’utilisation du fournisseur de la session active et les Shells natifs en arrière-plan. Le statut des conversations et l’activité des enfants indiquent les sessions actives, en compactage ou en attente de saisie. Surveiller un Shell en arrière-plan est distinct de l’envoi d’une demande Shell depuis la zone de saisie ou de l’utilisation d’un SideCar terminal hébergé séparément.

1. Ouvrez **Statut → Shells en arrière-plan** pour la Location de la conversation sélectionnée (ou l’espace de travail ouvert si aucune conversation n’est sélectionnée).
2. Les commandes en cours explicitement passées en arrière-plan occupent chacune une seule ligne, avec un état discret ; les commandes longues sont tronquées. Cliquez sur la commande, ou placez-y le focus et appuyez sur Entrée ou Espace, pour ouvrir sa fenêtre de sortie.
3. Survolez la commande, placez-y le focus clavier ou faites un appui long sur écran tactile pour consulter la commande intégrale et son état, ainsi que le dossier, le shell, le PID, le code de sortie et les dates de début/fin disponibles. Appuyez sur Échap ou touchez à l'extérieur pour fermer ces détails.
4. La poubelle se trouve à droite, à l'extérieur du champ de commande. Pour un shell actif, choisissez **Arrêter et supprimer** et confirmez ; si une entrée terminée est encore affichée, choisissez **Supprimer** et confirmez. La poubelle agit sur le shell sans ouvrir sa sortie.

Supprimer un Shell en cours arrête ce processus ; fermer sa fenêtre de sortie ne l’arrête pas.

Si un résultat est incertain, actualisez l’état faisant autorité avant de réessayer une modification ; ne renvoyez pas la demande simplement parce qu’une notification ou un événement a été manqué.
