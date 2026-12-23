# Paramètres et disposition

La fenêtre de bureau **Paramètres** utilise le serveur du projet sélectionné pour ses paramètres, ses fournisseurs et ses statistiques. **Mémoire** et **Ranger** utilisent ce serveur en connexion locale ou directe. Ces fonctions sont indisponibles via le relais de serveurs enregistrés. Un serveur indisponible rend les commandes du projet inactives. Les réglages de l’appareil et les SideCars restent locaux. Les réglages des images et de la recherche web suivent le serveur du projet et ses valeurs globales.

## Ouvrir les paramètres et identifier leur portée {#open-settings}

1. Utilisez l’engrenage **Ouvrir les paramètres** dans la barre d’onglets. Cliquez à nouveau sur l’engrenage pour fermer la fenêtre. L’application de bureau ouvre une fenêtre native, même depuis un projet distant enregistré. Les applications web et mobiles affichent les paramètres dans la vue principale.
2. Sélectionnez une section. **Gérer les fournisseurs** dans le sélecteur de modèles et l’engrenage de l’historique des notifications ouvrent directement leurs sections. L’engrenage du panneau des missions ouvre **Paramètres** ; sélectionnez ensuite **Missions**.
3. Vérifiez la portée du réglage et toute action **Enregistrer** avant de quitter.

La plupart des choix s’appliquent immédiatement, y compris les préférences de Missions, qui enregistrent chaque changement au fur et à mesure. Les fournisseurs de son, les noms de voix, les couleurs de palette personnalisées et les fichiers de configuration gardent un bouton **Enregistrer**. Cliquez, appuyez sur Entrée ou touchez le **i** à côté du titre d’un réglage pour une courte explication, et recommencez pour la fermer. Quand le réglage a sa propre section d’aide, le **i** ouvre cette section dans la langue de l’interface, dans le navigateur système ou un onglet séparé. **Paramètres → Info** contient aussi la carte **Soutenir CodeNomad** : **Parrainer ou contribuer** ouvre la page [Soutenir CodeNomad](sponsor.md).

| État | Ce qu’il contrôle |
| --- | --- |
| Configuration CodeNomad | Préférences d’interface partagées et commandes signalées par **Paramètre serveur**, dont les fournisseurs de son et les choix de Voix, les SideCars, le Contrôle à distance et les variables d’environnement. |
| Moteurs vocaux | Le [moteur de dictée](voice.md#desktop-dictation) vaut pour tous les projets sur cet appareil. Le [moteur de conversation](voice.md#conversation) est choisi pour le profil de bureau ou pour le profil du navigateur et le serveur connecté. |
| Disposition de fenêtre/d’onglet de projet | État d’affichage de CodeNomad : volets ouverts, onglets sélectionnés, état du lecteur, brouillons et disposition restaurables. |
| Paramètres OpenCode Global/Projet | Changements de plugins/configuration natifs à la portée affichée. Les commandes Projet nécessitent un projet/une Location actif. |
| Profil de données de bureau | Fenêtres natives, état de restauration et stockage navigateur, indépendamment du fichier de configuration et du service OpenCode partagé. Voir [Fenêtres de bureau et données](desktop.md). |

L’onglet sélectionné du panneau droit et le mode Fichiers sont enregistrés séparément pour chaque onglet de projet. Vos derniers choix explicites servent de valeurs par défaut aux nouveaux onglets ; les dimensions des panneaux, l’ordre des onglets, la personnalisation et l’apparence restent des éléments de disposition et de préférences partagés.

**Stats** utilise par défaut **Service entier** (tous les projets, clones indépendants et sous-sessions du service OpenCode connecté) avec **Outils** sur **Aucun**, sur les 7, 30, 90 ou 365 derniers jours. Utilisez **Portée** pour filtrer sur **Projet actuel** (le projet OpenCode de l’espace de travail ouvert ; les espaces dans la portée globale partagée affichent une erreur sans revenir au service), **Outils** pour afficher le **Résumé** des totaux ou le **Détail** par outil (avec la durée médiane), et **Période précédente**, **Période suivante** et **Récent** pour parcourir des fenêtres contiguës non chevauchantes avec leurs dates effectives exactes (**Période suivante** reste alignée sur la fenêtre initiale jusqu’à ce que vous choisissiez **Récent**). La section nécessite un projet ouvert et affiche les tokens et coûts enregistrés par OpenCode, pas les factures des fournisseurs ni les allocations d’abonnement ; les derniers totaux enregistrés peuvent s’afficher uniquement pendant l’actualisation de la vue service par défaut. Les longs tableaux de modèles ou d’outils se parcourent par pages de 25 lignes sur tous les éléments renvoyés avec **Début**, **Précédent**, **Suivant** et **Fin**, et les fenêtres dépassant la limite du serveur demandent une période plus courte ou moins de détails d’outils. Les quotas de forfait relèvent de la section Statut **Utilisation**.

## Langue et apparence {#language-appearance}

1. Dans **Général**, sélectionnez **Langue** : anglais, espagnol, français, russe, japonais, chinois simplifié, hébreu, allemand, népalais ou turc.
2. Dans **Palette de couleurs**, choisissez **Mode** : **Auto**, **Sombre** ou **Clair**. Auto suit le système d’exploitation.
3. À côté de **Mode**, choisissez **Contraste** : **Auto** (par défaut) suit la préférence de contraste du système ; **Activé** renforce le contraste de toute palette ; **Désactivé** utilise le contraste normal.
4. Choisissez une palette pour l’apparence affichée. Les sélections claire et sombre sont enregistrées indépendamment ; Auto utilise celle qui correspond.
5. Pour des couleurs personnalisées, utilisez les échantillons et **Enregistrer** ; **Réinitialiser** restaure les couleurs d’une palette intégrée. Utilisez **Nouveau** pour nommer une palette distincte et **Supprimer** pour retirer une palette que vous avez créée.
6. Dans **Polices**, indiquez si besoin un ou plusieurs noms de police séparés par des virgules pour **Police de l’interface** et **Police à chasse fixe**, puis cliquez sur **Enregistrer** (ou appuyez sur Entrée). **Réinitialiser** rétablit les polices par défaut.

Le contraste s’applique et s’enregistre immédiatement, indépendamment d’**Enregistrer** pour les couleurs. Il adapte le rendu en conservant la palette sélectionnée, les couleurs éditables et le brouillon de conversation. Le **i** indique l’état actuel du contraste en Auto.

L’interface se met à jour sans redémarrer de conversation. L’hébreu utilise une disposition de droite à gauche ; code et valeurs techniques restent lisibles dans leur propre sens. La sélection de langue change les textes d’interface, pas la langue des messages existants ou instructions d’agent. Les menus natifs du bureau passent à la langue de l’interface dès qu’une fenêtre CodeNomad est chargée. Dans l’application web, l’interface suit la langue du navigateur jusqu’au choix d’une langue dans les paramètres, un choix possible avant la connexion et conservé sur l’appareil jusqu’à ce que les réglages d’un serveur connecté prennent le relais ; l’ajout de `?locale=<code>` à l’adresse l’emporte sur elle.

Si les couleurs deviennent difficiles à lire, choisissez **Contraste → Activé**. Vous pouvez aussi sélectionner une palette intégrée ou réinitialiser celle modifiée. Changer de palette peut demander d’abandonner les modifications de couleur non enregistrées ; votre brouillon de conversation est conservé.

## Garder l’ordinateur éveillé {#keep-computer-awake}

Dans l’application de bureau locale, **Paramètres → Général → Garder l’ordinateur éveillé tant que CodeNomad tourne** est désactivé par défaut. Activez-le pour empêcher la mise en veille du système sur Windows, macOS et Linux tant que le serveur de bureau local tourne, même toutes fenêtres fermées ou après un démarrage à l’ouverture de session, jusqu’à ce que vous quittiez complètement le serveur. Lorsqu’il est désactivé, les sessions actives, les Missions en cours et un shell en arrière-plan dans la conversation affichée empêchent toujours la mise en veille ; dès que le travail se termine, le système se met en veille normalement. L’écran peut s’éteindre dans tous les cas.

## Permissions autonomes des nouvelles conversations {#new-conversation-permissions}

Dans **Paramètres → Général**, **Permissions autonomes des nouvelles conversations** est coché par défaut afin que les nouvelles conversations principales créées dans CodeNomad démarrent en mode **Autonome**. Décochez cette option pour les démarrer en mode **Supervisé**. Les conversations existantes restent inchangées. Pour en modifier une, ouvrez son panneau [Statut → Permissions](permissions.md#conversation-mode).

## Mémoire persistante de l’agent {#agent-memory}

Consultez et modifiez la mémoire en connexion locale ou directe. Les navigateurs appairés et les PWA installées qui utilisent le Contrôle à distance ou HTTPS direct nécessitent `ui.settings.multiBackend: true` dans le fichier `config.yaml` de l’hôte.

Dans **Paramètres → Général**, ouvrez **Mémoire**. La mémoire est désactivée par défaut. Activez-la pour que l’agent garde des faits et préférences utiles entre les conversations. Le choix s’applique à la configuration CodeNomad connectée ; désactiver la mémoire conserve les entrées et leur historique. Lorsqu’elle est désactivée, les agents ne peuvent pas utiliser l’outil de mémoire. Le changement s’applique en quelques secondes, sans redémarrage. À la prochaine invite, CodeNomad tente de retirer les instructions de mémoire déjà attachées à la conversation. Si ce nettoyage échoue, elles peuvent rester attachées.

- **À propos de vous** : jusqu’à 60 entrées partagées entre les projets de cette configuration.
- **Projet** : jusqu’à 200 entrées. Le périmètre suit le projet sélectionné dans la fenêtre de bureau **Paramètres**, ou le projet actif de la fenêtre principale dans les paramètres intégrés. Le serveur identifie le dépôt par son adresse Git distante normalisée ou, à défaut, son chemin local. Les worktrees partagent la mémoire. Ouvrez un projet pour choisir ce périmètre.

1. Sélectionnez une portée, dépliez son nombre d'entrées (par exemple **7/200**) puis sélectionnez une entrée. **Nouveau** et **Modifié** signalent les changements depuis le dernier affichage des entrées de cette portée dans cette vue navigateur ou bureau ; la ligne du compteur repliée les reprend, et ils restent visibles pendant la visite en cours.
2. Modifiez **Titre**, **Type** (**Fait**, **Préférence** ou **Référence**) et **Texte**, puis **Enregistrer**. Le titre accepte 60 caractères et le texte 2 000. **Annuler** rétablit le contenu enregistré de l’entrée. Si elle a été modifiée ailleurs, utilisez **Recharger** et vérifiez avant d’enregistrer à nouveau.
3. Pour retirer une entrée, ouvrez son menu d’actions et confirmez **Oublier**. Elle sort de la mémoire active ; Git conserve son historique local, ancien texte compris. Oublier retire l’entrée de l’usage de l’agent, sans constituer un effacement sécurisé.
4. Si la mémoire est pleine, fusionnez ou oubliez des entrées avant de réessayer. Un titre identique ou un texte fortement similaire remplace une entrée existante, dont Git conserve le texte précédent.

**À vérifier** signale des consignes suspectées de contourner les protections ou de divulguer des identifiants. Ces entrées restent modifiables ici, comptent dans le plafond et sont écartées des titres et lectures de l’agent. Les vérifications ont lieu à chaque lecture ; corrigez le contenu et enregistrez, ou utilisez **Oublier**.

**Ranger** demande confirmation, puis ouvre une nouvelle conversation dans le projet affiché dans **Paramètres** pour vérifier et fusionner le périmètre sélectionné. Les entrées invérifiables et les références externes sont conservées ; les changements sont signalés. Il faut un projet ouvert et une mémoire active, lisible, inscriptible et contenant au moins une entrée non signalée.

La mémoire est tenue par l’agent. S’il tient déjà une mémoire ailleurs, par exemple `.claude/…/MEMORY.md`, il enregistre une **Référence** vers ce fichier ; les mémoires externes gardent leur propre gestion. Le stockage reste local, sans synchronisation distante. Voir [Fenêtres et données du bureau](desktop.md) pour les limites entre configuration et profils.

## Panneaux et sections Statut {#panels-status}

**Statut** est en premier par défaut ; un ordre d’onglets enregistré reste prioritaire. Il reste disponible. Dans **Personnaliser le panneau droit**, son chevron replie ou déplie la liste des cases de ses rubriques sans masquer les rubriques elles-mêmes.

Faites glisser le bord intérieur d’un panneau ancré pour le redimensionner.

1. Utilisez **Volet gauche** et **Volet droit** aux coins extérieurs de l’en-tête, ou leurs entrées du menu **Affichage**, pour afficher ou masquer chaque panneau.
2. Ouvrez **Personnaliser le panneau droit** dans le panneau droit. Utilisez les cases pour choisir les onglets intégrés et sections Statut ; au moins une section Statut reste visible. Faites glisser le pointeur sur ces cases pour en régler plusieurs d'un coup.
3. Faites glisser les onglets du panneau droit pour les réordonner. Utilisez **Réinitialiser** pour restaurer les choix de disposition intégrée.

Réordonnez toute section Statut en faisant glisser sa poignée ou avec les touches Haut/Bas. Le masquage et l’ordre persistent aux rechargements.

Statut inclut les informations de tokens, Permissions, l’utilisation fournisseur, les shells en arrière-plan, MCP et Plugins. Tant que la conversation a un [objectif](conversations.md#goal), une ligne d’objectif au-dessus de ces sections l’affiche ; cette ligne n’est pas une section et ne peut être ni masquée ni déplacée. Masquer une section ne désactive pas son service et ne révoque pas de permissions. Les dispositions étroites ferment les panneaux qui ne tiennent plus au lieu de comprimer la conversation ; un panneau ouvert alors flotte au-dessus d’elle, et ouvrir un panneau flottant ferme l’autre.

La disposition intégrée est propre à la fenêtre. La [case Missions](missions.md#activation) change aussi l’activation globale du plugin ; le balayage des cases l’ignore. Les cases d’extension activent du code dans tous les projets utilisant la configuration. **Réinitialiser** ne change pas le consentement aux extensions. Voir [Extensions de panneau](extensions.md).

## Détail de transcription et taille de saisie {#transcript-composer}

1. Ouvrez **Chat** pour choisir les niveaux de détail par défaut. Les préréglages sont **Rien**, **Minimal**, **Équilibré** et **Tout** ; les changements individuels produisent **Personnalisé**.
2. Réglez l’**État par défaut** de chaque ligne (**Masqué**, **Réduit** ou **Développé**), ou utilisez le menu **Contenu des messages** de la conversation, qui partage ces choix. Pour **Groupes d’outils**, **Désactivé** affiche une carte par appel ; **Réduit** et **Développé** règlent l’ouverture des groupes.
3. Dans **Général**, cochez au besoin **Afficher la chronologie des messages**, **Placer les flèches premier/dernier message sous la chronologie**, **Scinder les diffs des appels d’outils** et **Mettre les prompts envoyés en file d’attente** (mettre en file les prompts envoyés pendant qu’une session travaille au lieu de l’orienter).
4. Redimensionnez la zone de saisie avec sa commande ; les longs brouillons défilent dans le champ.

La chronologie a un marqueur pour chaque réponse, réflexion, outil, compactage et contexte système affiché dans la conversation, dans le même ordre. Ses marqueurs suivent **Contenu des messages** : masquer à cet endroit un type d’outil, la réflexion ou les messages système masque aussi leurs marqueurs, sauf celui d’un outil avec une autorisation en attente, et **Rien** masque tous les marqueurs d’outils. Les réglages de visibilité et de développement changent seulement la présentation. Ils ne retirent pas les outils/raisonnements enregistrés et ne compactent pas le contexte du modèle. Voir [Historique et nettoyage](history.md) pour les opérations destructrices.

Le réglage manuel prend pour référence la hauteur de la conversation sans le clavier à l’écran : au moins 8 % avec un plancher de 44 px, au plus 60 %. Une largeur réduite ou un long texte n’augmentent pas ces limites. Lorsque le clavier s’ouvre, le champ peut rétrécir temporairement pour laisser de la place aux commandes et aux messages, sans modifier la proportion enregistrée. Une autorisation/question développée réduit temporairement la saisie sans changer sa hauteur enregistrée ni son brouillon. Repliez ou réglez la demande pour reprendre le redimensionnement.

## Notifications et badges {#notifications}

Pour un onglet de projet sur un autre serveur CodeNomad, les notifications indiquent le nom du serveur. **Voir la conversation** ouvre ce projet et cette conversation précis ; détacher le serveur efface ses notifications.

La compaction des sessions techniques des Missions reste silencieuse.

1. Ouvrez **Notifications**. Pour chaque type de notification, cochez où elle apparaît : **À l'écran** (une bulle temporaire), **Historique** (conservée dans l’historique des notifications de la cloche de la barre d’onglets) et **Système** (une notification du système d’exploitation). Faites glisser le pointeur sur une ligne ou une colonne de cases pour en régler plusieurs d'un coup.
2. Cocher une case **Système** demande l’autorisation si nécessaire. Sous **Notifications système**, **Demander l'autorisation** relance la demande tant que l’autorisation manque.
3. Activez **Notifier lorsque l'application est au premier plan** pour garder les notifications système pendant que cette fenêtre est au premier plan. Sinon, elles s’affichent dès qu’elle ne l’est pas, même si elle reste ouverte à l’écran.

Par défaut, **Une session attend votre réponse** et **Une session est terminée** vont uniquement vers Système, afin que les états passagers des sessions ne s’accumulent pas dans l’Historique ; elles concernent les sessions principales, pas les sous-agents, et une session que vous arrêtez vous-même n’est pas annoncée. Les erreurs apparaissent toujours à l’écran et dans l’Historique, quoi qu’indique le tableau, et les courts messages de progression restent uniquement à l’écran.

La permission navigateur/système appartient à l’appareil et à l’origine applicative ; une préférence enregistrée ne peut pas contourner un refus. Si elle est bloquée, activez les notifications dans les paramètres du navigateur ou du système, puis revenez ici. Les environnements non pris en charge, y compris l’application Android, gardent la colonne **Système** et **Notifier lorsque l'application est au premier plan** désactivées (les notifications intégrées et l’historique restent disponibles).

Le nombre de non-lus de la cloche/de l’historique, qui ne compte que les notifications dirigées vers l’Historique, pilote le point de favicon et le badge de l’application native. Afficher une conversation marque ses notifications comme lues. Sous **Icône de l'application**, **Afficher l'état des conversations** fait plutôt compter à l'icône les conversations qui attendent une réponse ou qui sont terminées sans avoir été vues ; sous Windows, le bouton de la barre des tâches affiche aussi une barre orange tant qu'une conversation attend et une barre animée tant qu'une conversation travaille.

Si le système prend en charge les actions de notification, un clic affiche la conversation si elle est toujours ouverte. Le passage de la fenêtre au premier plan dépend de l’environnement de bureau.

Dans un navigateur HTTPS compatible ou une application web installée (ajoutez d’abord CodeNomad à l’écran d’accueil sur iOS), **Notifications push** permet d’activer les alertes Web Push en arrière-plan pour **Messages Fil direct**, **Réponse attendue** et **Session terminée**. Les alertes push affichent des libellés génériques sans texte de message ni identifiant de session ; leur ouverture affiche, après authentification, le fil Direct ou la conversation concernée, et la révocation ou la déconnexion de l’appareil le désabonne automatiquement.

## Options avancées {#advanced}

Cliquez ou touchez le **i** à côté d’un réglage désactivé pour connaître la raison. L’éditeur de configuration indique la ligne des erreurs JSON/JSONC et laisse l’enregistrement disponible.

L’éditeur de configuration nécessite une connexion à un service OpenCode en cours d’exécution. En cas de conflit ou d’écriture potentiellement partielle, CodeNomad conserve votre brouillon. Copiez les modifications à conserver avant de recharger le fichier. Les anciens serveurs peuvent enregistrer sans vérifier les modifications sur le disque. Si la réponse d’un ancien serveur est perdue, un client récent ne peut pas confirmer l’enregistrement, car le serveur ne renvoie ni le chemin résolu ni l’empreinte du contenu.

1. Ouvrez **Avancé**.
2. Cochez ou décochez seulement les options nécessaires ; chaque changement est enregistré via les préférences CodeNomad. Pour changer l’environnement d’exécution des sessions, dépliez le groupe replié **Variables d'environnement** à la fin.

| Option | Effet et précaution |
| --- | --- |
| Nettoyage auto des sessions vides | Créer une session nettoie les sessions vides du projet en cours. Les onglets des autres serveurs gardent leur historique de navigation. Laissez cette option désactivée pour conserver les sessions vides. |
| Conserver les marqueurs d’inactivité des sous-agents | Conserve les marqueurs d’inactivité non vus jusqu’à consultation plutôt que de les masquer après cinq secondes. |
| Focaliser la fenêtre existante au second lancement | Bureau natif seulement ; change le comportement de fenêtre au second lancement, pas la création d’onglets. |
| Solde de crédits du fournisseur | Affiche les soldes complémentaires dans Utilisation ; n’achète pas de crédits et ne change pas de compte. |
| Masquer les changements d’espaces | Omet les fichiers non indexés ne différant que par espaces/fins de ligne de Changements et ses actions groupées ; les fichiers indexés restent visibles. Voir [Fichiers](files.md). |
| Respecter les fichiers .gitignore | Désactivé par défaut. Activé, masque les fichiers et dossiers ignorés par Git dans le panneau Fichiers (Espace de travail) et la recherche `@` ; les règles `.ignore` (y compris les négations `!`) s’appliquent toujours à la recherche `@`. Voir [Fichiers](files.md). |
| Retenir les longues réponses de l’assistant | Arrête le suivi automatique lorsqu’une réponse en cours dépasse la zone visible. |
| Variables d’environnement | Appliquées côté serveur avant chaque prompt ou commande de session ; les lectures ne mettent pas à jour une exécution déjà active. Voir [Configuration d’OpenCode](opencode.md). |

Pour configurer le clavier, voir [Raccourcis clavier](shortcuts.md). **Voix** regroupe [Dictée, Lecture et Conversation](voice.md). La restauration au démarrage et les profils de données de bureau sont décrits dans [Fenêtres de bureau et données](desktop.md).
