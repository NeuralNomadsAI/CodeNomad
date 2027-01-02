# Paramètres et disposition

Trouvez un réglage, ce qu’il fait et où il est expliqué.

## Ouvrir et trouver un réglage {#open-settings}

1. Choisissez la roue dentée **Ouvrir les paramètres** dans la barre d’onglets. Cliquez de nouveau pour fermer.
2. Choisissez une section. Pour atteindre depuis n’importe où une section autre que **Général**, ouvrez la palette de commandes (`Ctrl+Shift+P`, ou `Cmd+Shift+P` sur macOS) et tapez son nom.

La plupart des changements s’appliquent aussitôt. Les couleurs personnalisées, les polices, les fournisseurs vocaux et **Fichiers de configuration** ont leur propre **Enregistrer**. Le **i** à côté d’un réglage l’explique.

| Section | Ce que vous y réglez | Plus |
| --- | --- | --- |
| **Général** | Langue, apparence, démarrage, options des conversations, mémoire | [Langue](#language-appearance), [mémoire](#agent-memory) |
| **Chat** | Telegram, Discord et Slack | [Applications de discussion](direct.md#chat-apps) |
| **Raccourcis clavier** | Vos propres raccourcis | [Raccourcis](shortcuts.md#customize) |
| **Notifications** | Ce qui vous notifie, et où | [Notifications](#notifications) |
| **Voix** | Dictée, lecture et conversation vocale | [Voix](voice.md#configure) |
| **Accès distant** | L’accès depuis vos autres appareils | [Contrôle à distance](remote-control.md#start-and-pair), [accès direct](remote-access.md#enable-direct-access) |
| **Serveurs** | Les autres serveurs CodeNomad que vous avez enregistrés | [Serveurs enregistrés](remote-access.md#saved-servers) |
| **OpenCode** | Quel OpenCode tourne, ses mises à jour et journaux, lancement au démarrage | [OpenCode](opencode.md) |
| **Fournisseurs** | Comptes, modèles, recherche web et images | [Fournisseurs](providers.md#connect) |
| **Missions** | Valeurs par défaut des nouvelles Missions, profondeur des sous-agents | [Missions](missions.md#agents-models) |
| **Stats** | Tokens et coût enregistrés par OpenCode | [Portée](#settings-scope) |
| **SideCars** | Vos propres outils web, ouverts dans un onglet | [SideCars](browser-sidecars.md#register-sidecar) |
| **Fichiers de configuration** | Les fichiers de configuration globaux d’OpenCode | [Fichiers de configuration](opencode.md#configuration-files) |
| **Avancé** | Options moins courantes et variables d’environnement | [Avancé](#advanced) |
| **Info** | Version, mises à jour, diagnostics, redémarrage du serveur et support | [Mises à jour](updates.md), [signaler un bug](support.md#report-a-bug) |

### Détails et limites {#settings-scope}

- Certaines sections et options n’apparaissent que là où votre serveur et votre appareil les prennent en charge.
- Depuis un projet d'un serveur enregistré, les réglages s'ouvrent sur ce serveur. Là où il y a un sélecteur **Serveur**, vous pouvez en choisir un autre. Les choix propres à votre appareil, comme la langue, l'apparence, les raccourcis et les notifications, restent les mêmes quel que soit le serveur.
- **Stats** commence avec tout ce qui concerne l’OpenCode connecté sur les 7 derniers jours. Ce n’est ni la facture de votre fournisseur ni le quota de votre formule.

## Langue et apparence {#language-appearance}

Dans **Général** :

- **Langue** : anglais, espagnol, français, russe, japonais, chinois simplifié, hébreu, allemand, népalais, turc ou portugais du Brésil. Seule l’interface change. Les messages et les réponses des agents gardent leur langue. Avec le portugais du Brésil, l’aide s’ouvre en anglais.
- **Palette de couleurs** : avec **Auto**, **Mode** suit votre système. **Contraste** le fait aussi par défaut ; choisissez **Activé** si les couleurs sont difficiles à lire. Le clair et le sombre gardent chacun leur palette.
- Les couleurs personnalisées et les **Polices** (noms séparés par des virgules) demandent **Enregistrer**. **Réinitialiser** les rétablit.

L’application web suit la langue du navigateur tant que vous n’en choisissez pas une. Ajouter `?locale=fr` à son adresse la remplace.

## Garder l’ordinateur éveillé {#keep-computer-awake}

**Général → Garder l’ordinateur éveillé tant que CodeNomad tourne** existe dans l’application de bureau et est désactivé par défaut.

- Activé : l’ordinateur ne se met pas en veille tant que son serveur CodeNomad tourne, même toutes fenêtres fermées.
- Désactivé : il ne reste éveillé que pendant qu’une conversation, une Mission ou un shell en arrière-plan travaille.

L’écran peut quand même s’éteindre.

## Permissions des nouvelles conversations {#new-conversation-permissions}

**Général → Permissions autonomes des nouvelles conversations** est activé par défaut. Les nouvelles conversations suivent alors les règles de permission d’OpenCode, qui peuvent laisser un agent modifier des fichiers et lancer des commandes sans demander. Désactivez-le pour les démarrer en mode **Supervisé**. Les conversations existantes gardent leur mode : [changez-le à cet endroit](permissions.md#conversation-mode).

## Mémoire persistante des agents {#agent-memory}

La mémoire permet aux agents de garder d’une conversation à l’autre des informations et des préférences utiles. Elle est désactivée par défaut.

1. Dans **Général**, activez **Mémoire**.
2. Choisissez **À propos de vous** (tous les projets) ou **Projet** (le projet sélectionné et ses worktrees), puis ouvrez le nombre d’entrées pour les lister.
3. Sélectionnez une entrée, modifiez **Titre**, **Type** ou **Texte**, et choisissez **Enregistrer**. Pour l’abandonner, choisissez **Oublier** dans son menu.

**Ranger** demande une confirmation, puis ouvre une nouvelle conversation qui vérifie les entrées et fusionne les doublons.

- **Oublier** empêche les agents d’utiliser une entrée, mais l’historique Git local garde son texte.
- Une nouvelle entrée avec un titre identique ou un texte très proche remplace l’ancienne. Git garde le texte précédent.
- Désactiver la mémoire conserve les entrées. Les instructions de mémoire déjà données à une conversation peuvent rester si leur retrait échoue.
- **À vérifier** signale une entrée qui pourrait contourner des protections ou exposer des identifiants. Les agents ne la voient pas tant que vous ne l’avez pas corrigée ou oubliée.

### Détails et limites {#agent-memory-details}

- Jusqu’à 60 entrées vous concernant et 200 par projet, avec des titres de 60 caractères au plus et un texte de 2 000 au plus. Quand c’est plein, fusionnez ou oubliez des entrées.
- **Nouveau** et **Modifié** montrent ce qui a changé depuis votre dernière visite.
- La mémoire reste sur le serveur CodeNomad et n’est pas synchronisée. Sans Git sur ce serveur, elle est en lecture seule.
- Dans un projet ouvert à travers un serveur enregistré, c’est la mémoire de ce serveur.

## Panneaux et sections de Statut {#panels-status}

Affichez ou masquez les panneaux latéraux avec **Volet gauche** et **Volet droit** aux coins de l’en-tête, et faites glisser le bord intérieur d’un panneau pour le redimensionner. Dans une fenêtre étroite, un panneau s’ouvre par-dessus la conversation.

**Personnaliser le panneau droit** choisit les onglets et les sections de **Statut**. Faites glisser les onglets pour les réordonner (sur un écran tactile, maintenez d’abord l’onglet appuyé s’ils ne tiennent pas tous), faites glisser une section par sa poignée pour la déplacer, et utilisez **Réinitialiser** pour rétablir la disposition d’origine. Les nouveaux onglets de projet s’ouvrent sur le premier onglet visible (**Statut** par défaut).

- Masquer une section n’arrête pas son service et ne retire aucune permission.
- La case **Missions** [désactive aussi les Missions](missions.md#activation), et la case d’une extension [exécute son code](extensions.md#activate-scope) pour tous les projets.

## Détail de la conversation et taille du champ de message {#transcript-composer}

**Contenu des messages**, dans une conversation, choisit [le niveau de détail affiché](history.md#operation-reference). Masquer ne supprime rien et ne libère pas de contexte. Pour agrandir le champ de message, faites glisser sa poignée de redimensionnement.

Dans **Général** :

| Option | Par défaut | Effet quand elle est activée |
| --- | --- | --- |
| **Afficher la chronologie des messages** | Activé | Affiche la [chronologie](history.md#timeline-navigation). |
| **Placer les flèches premier/dernier message sous la chronologie** | Désactivé | Déplace les deux flèches. |
| **Scinder les diffs des appels d’outils** | Activé | Montre les changements côte à côte au lieu d’une seule colonne. |
| **Déplier automatiquement les sous-sessions** | Activé | Ouvre une branche de la liste quand ses sous-sessions se mettent au travail ou ont besoin de vous. |
| **Mettre les prompts envoyés en file d’attente** | Désactivé | Un message envoyé pendant que l’agent travaille [attend son tour](conversations.md#follow-ups) au lieu d’être injecté. |

## Notifications et badges {#notifications}

Dans **Notifications**, choisissez pour chaque type d’événement où il apparaît : **À l’écran** (une bulle temporaire), **Historique** (la cloche dans la barre d’onglets) et **Système** (votre système d’exploitation). Les erreurs apparaissent toujours à l’écran et dans l’Historique.

| Par défaut | Apparaît |
| --- | --- |
| **Une session attend votre réponse**, **Une session est terminée**, **Messages Fil direct** | Système |
| **Mises à jour** | À l’écran, Historique et Système |
| **Git et fichiers**, **Projets et onglets**, **Messages d’OpenCode et des plugins** | À l’écran et Historique |
| Les autres | À l’écran |

- Les deux premiers événements concernent les conversations principales, pas les sous-agents. Une conversation que vous arrêtez vous-même n’est pas annoncée.
- Les notifications système ont besoin de votre autorisation ; **Demander l’autorisation** la redemande. Elles apparaissent quand CodeNomad n’a pas le focus, ou toujours avec **Notifier lorsque l’application est au premier plan**.
- Les applications Android et iOS affichent des notifications système tant qu'elles sont connectées ; toucher une alerte du Fil direct ouvre ce fil sur son serveur. Quand l'application est suspendue, seules les [**Notifications push**](#notification-details) d'un navigateur ou de l'application web de l'écran d'accueil arrivent.

### Alertes sur le téléphone et icône de l’application {#notification-details}

- **Notifications push** envoie des alertes pour **Messages Fil direct**, **Réponse attendue** et **Session terminée** à un navigateur compatible ou à une application web installée, en HTTPS ; sur iOS, ajoutez d’abord CodeNomad à l’écran d’accueil. Les alertes ne contiennent pas le texte des messages. Désappairer ou révoquer l’appareil les arrête.
- L’icône de l’application compte les entrées non lues de l’Historique. Avec **Afficher l’état des conversations**, elle compte les conversations qui vous attendent ou qui sont terminées et pas encore vues ; sous Windows, la barre des tâches montre aussi une barre orange quand l’une attend et une barre animée quand l’une travaille.

## Options avancées {#advanced}

| Option | Par défaut | Effet |
| --- | --- | --- |
| **Nettoyage auto des sessions vides** | Activé | Créer une conversation [supprime les vides](history.md#delete-scrub) du projet. |
| **Garder les marqueurs inactifs des sous-agents** | Activé | Garde le repère non vu jusqu’à ce que vous regardiez, au lieu de cinq secondes. |
| **Focaliser la fenêtre existante au second lancement** | Désactivé | Application de bureau seulement. |
| **Solde de crédits du fournisseur** | Désactivé | Ajoute les soldes de crédits à **Utilisation**. |
| **Masquer les changements d’espaces** | Activé | Les fichiers non indexés qui n’ont que des [changements d’espaces](files.md#whitespace-line-endings) sortent de **Changements**, et ses actions groupées les ignorent. |
| **Respecter les fichiers .gitignore** | Désactivé | Masque les fichiers ignorés dans le panneau Fichiers et la recherche de fichiers avec `@`. |
| **Suspendre le suivi des longues réponses** | Activé | Cesse de suivre une réponse qui devient plus haute que la vue. |
| **Suivre les réglages régionaux du système** | Désactivé | Garde l’interface dans la langue choisie tandis que les dates, heures, nombres et la voix système suivent les réglages du système ou du navigateur. |
| **Variables d’environnement** | Vide | [Appliquées](opencode.md#session-environment) avant chaque prompt ou commande que vous envoyez. |

La restauration de l’état précédent et les profils de données sont dans [Fenêtres et données sur ordinateur](desktop.md#preferences-startup).
