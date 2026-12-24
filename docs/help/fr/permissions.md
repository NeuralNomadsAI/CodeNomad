# Questions et autorisations

Les questions, Forms et demandes d’autorisation natives se traitent dans le dock d’interruption juste au-dessus de la zone de saisie, pas dans les cartes d’outils en attente de la transcription.

## Trouver la demande et vérifier sa source {#request-dock}

1. Sélectionnez une conversation avec **Entrée requise** / **Autorisation requise**, ou cliquez sur le badge de demande du projet pour ouvrir le dock sur place.
2. Lisez le type de demande, le titre de conversation et la provenance avant de développer ou de répondre.
3. Si plusieurs demandes attendent, utilisez **Demande précédente** / **Demande suivante**. Utilisez **Voir la conversation** seulement pour naviguer vers sa source.

| Provenance | Sens et comportement |
| --- | --- |
| Conversation ouverte | Sa demande peut se développer normalement |
| Sous-agent, avec parent **Depuis …** | Un descendant récursif de la conversation ouverte relève du contexte local ; la provenance du parent reste visible |
| Autre conversation | Commence par un aperçu compact ; développez explicitement pour répondre sans quitter la conversation actuelle |
| Demande de projet / de service | Un Form peut ne pas avoir de conversation propriétaire ; aucun lien de conversation inventé n’est affiché |

**Replier les demandes** masque le corps ; cela ne refuse, n’annule et ne répond à rien. Un éditeur développé réduit temporairement la zone de saisie à sa hauteur minimale sans changer sa taille enregistrée ni son brouillon. Son contenu défile indépendamment des actions de réponse fixes.

## Répondre aux questions et Forms {#answer-questions-forms}

1. Développez la demande voulue et remplissez ses champs ou sélectionnez les choix proposés.
2. Lorsqu’un champ de choix autorise les réponses personnalisées, un champ supplémentaire permet de saisir votre propre réponse. Dans une question native à choix unique, il s’agrandit sur plusieurs lignes et conserve les retours à la ligne et les virgules tels que saisis. Dans un champ à choix multiples, séparez vos valeurs personnalisées par des virgules. Répondez à chaque question obligatoire.
3. Choisissez **Envoyer** ; n’utilisez **Annuler** pour une question ou un Form que si vous souhaitez cette annulation native.

Les questions natives des agents apparaissent aussi dans le **Fil direct**, dans le fil de leur conversation : remplissez-y les mêmes champs puis choisissez **Envoyer**. Répondre ou annuler à un endroit ferme la question aux deux. Une question posée pendant l’arrêt du serveur CodeNomad n’apparaît que dans le bandeau de la conversation.

Hors des champs de texte d’une question native développée, `1`–`9` choisit une option : sur une question unique à choix unique il envoie immédiatement, sur un choix multiple il bascule l’option, et le numéro suivant place le focus sur le champ libre. `Maj+Entrée` sélectionne ou bascule sans envoyer, et `Entrée` avance ou envoie dès que chaque question a une réponse. Dans le champ libre d’une question à choix unique, `Entrée` et `Maj+Entrée` insèrent une ligne, et `Ctrl+Entrée` / `Cmd+Entrée` envoie depuis tout champ. La soumission au clavier est ignorée pendant 800 ms après l’arrivée, le remplacement ou la réouverture d’une question, sauf interaction volontaire plus tôt dans le dock. Les commandes au pointeur, les permissions et les autres Forms restent inchangés.

L’énoncé d’une question native affiche un Markdown simple en lecture seule (mise en forme, listes, citations, code en ligne et blocs de code simples) jusqu’à 10 000 caractères, sélectionnable en copie texte brut sans lien cliquable, case interactive ni média externe. Les énoncés contenant des liens, images, tableaux, HTML brut, diagrammes ou un texte plus long restent affichés intégralement en texte brut ; les autres Forms restent en texte brut.

Les réponses partielles et brouillons de refus survivent aux actualisations de file et à la navigation entre conversations dans le client actif. Ce ne sont ni une décision soumise ni une garantie de récupération après effacement des données du client.

Certains Forms proposent **Ouvrir le formulaire externe** pour un parcours navigateur. Suivez les instructions puis revenez à son statut, sans considérer une page ouverte comme une réponse réussie. Les Forms arbitraires de fournisseur/d’authentification ne sont pas nécessairement des éléments de conversation.

Les outils de question natifs terminés montrent dans l’historique la question, la réponse sélectionnée, les descriptions d’options et le texte personnalisé exact. **Autres choix** garde les autres choix accessibles. Ces résultats terminés sont distincts du dock actif.

## Autoriser ou refuser une permission {#permission-decisions}

1. Lisez l’opération, les ressources et l’éventuel **Diff demandé**. Vérifiez quelle conversation recevra la décision.
2. Saisissez éventuellement un commentaire expliquant un refus ou une solution plus sûre.
3. Choisissez **Autoriser une fois** ou **Refuser**. **Toujours autoriser** s’affiche lorsque la demande permet d’enregistrer l’approbation.

| Choix | Effet natif | Limite de sécurité |
| --- | --- | --- |
| Autoriser une fois | Approuve cette demande d’autorisation | Pas une approbation globale d’opérations futures sans rapport |
| Toujours autoriser | Envoie le choix natif d’approbation persistante des demandes correspondantes dans le contexte de session applicable | Pas un commutateur de confiance pour tout CodeNomad ou tout le système ; vérifiez la ressource/le motif autorisé |
| Refuser | Rejette la demande, avec commentaire facultatif | N’annule pas le travail effectué avant cette demande |

L’approbation peut déclencher immédiatement l’exécution de l’outil. Les limites de lecture ou de diff et les contrôles d’identité de la source peuvent empêcher l’approbation quand le contenu demandé ne peut pas être validé. Actualisez et examinez la demande réelle avant de l’approuver.

Si un autre client traite une demande, elle peut disparaître ici. Après un délai dépassé ou un échec d’envoi, attendez que le dock actualise la demande en attente avant de décider s’il faut répondre de nouveau.

### Consulter les détails des automatisations et publications protégées {#protected-permission-details}

Les demandes protégées concernant des automatisations planifiées sans surveillance ou des publications d’artefacts n’affichent que leur résumé (opération, ressources et éventuelle **Portée Toujours autoriser**) tant que vous ne demandez pas leur consultation. Déployez le dock et choisissez **Charger les détails** (ou **Réessayer** après un échec de chargement) pour récupérer les détails complets à la demande. Replier le dock, changer de demande, actualiser, passer hors ligne ou refuser efface les détails chargés.

- **Automatisations sans surveillance** : affichent l’indicateur **Exécution planifiée sans surveillance**, le nom d’**Automatisation**, le **Déclencheur** (`at`, `every` ou `cron`, avec son fuseau horaire s’il est défini) et soit la **Commande shell** exacte, soit le **Code** exact accompagné de tous les **Outils** déclarés. Les commandes ou codes longs sont paginés (**Page précédente** / **Page suivante**) avec leur propre action **Copier la commande** / **Copier le code**, séparée de tout **Diff demandé**. Appuyez sur `Tab` pour placer le focus sur la commande, le code, la longue liste d’outils ou le diff, puis utilisez les touches fléchées ou `Page Up`/`Page Down` pour faire défiler la page affichée.
- **Publications d’artefacts** : affichent la **Visibilité** (**Local**, **Privé** ou **Public**), le **Titre**, le **Fournisseur** et la **Destination**.

Une fois les détails chargés, **Autoriser une fois** et **Toujours autoriser** deviennent disponibles. Si la commande, le code ou le diff compte plusieurs pages, allez d’abord jusqu’à la dernière ou copiez le texte complet. Lorsque les détails sont indisponibles, vous pouvez seulement **Refuser**, avec un commentaire facultatif.

## Lire les reçus d’autorisation {#permission-receipts}

1. Cherchez **Décisions d’autorisation** à côté du contenu de transcription associé, même si les cartes d’outils natives sont masquées.
2. Pour les décisions sans message source, ouvrez **Décisions d’autorisation de la session**.
3. Continuez à choisir **Charger d’autres décisions** tant que le bouton est affiché, même si une page n’ajoute aucun reçu. Après un échec de lecture, choisissez **Réessayer**.

Les reçus enregistrent les demandes et ressources connues, la décision confirmée, ainsi que tout motif et toute origine disponibles. **Décision dans CodeNomad** et **Décision automatique** identifient les réponses attribuées à ces sources. **Décision native** enregistre une réponse d’autorisation observée dans OpenCode.

Les reçus sont des annotations CodeNomad en lecture seule, pas des messages natifs ou des éditeurs de règles d’autorisation. Ils sont exclus de la recherche native dans tout l’historique, de la copie des messages et de l’export. Ils ne peuvent pas reconstruire les décisions manquées quand CodeNomad était hors ligne, et un résultat d’outil réussi ne remplace pas un reçu manquant. Supprimer une session retire ses reçus.

## Mode de permissions par conversation {#conversation-mode}

Sélectionnez une conversation, ouvrez **Statut → Permissions** et choisissez un mode. La section repliée indique le dernier mode connu.

- **Autonome** — Applique les règles de permissions d’OpenCode.
- **Supervisé** — Demande confirmation avant que l’agent modifie des fichiers ou exécute des commandes shell. Pour ces actions, les interdictions globales, du projet et de la conversation restent en vigueur, et les règles d’autorisation deviennent des demandes. Les accords **Toujours autoriser** enregistrés par OpenCode restent valables pour les demandes correspondantes.

Les deux modes utilisent les règles de session d’OpenCode, y compris dans son interface terminal lorsqu’elle est connectée au même service et ouverte sur la même conversation. Revenir à **Autonome** retire seulement les règles ajoutées pour la supervision. Les fichiers de configuration d’OpenCode restent inchangés. CodeNomad n’approuve pas automatiquement les demandes, quel que soit le mode.

En mode **Supervisé**, les lectures, les accès hors projet et les outils MCP gardent leurs propres règles. Les demandes en cours gardent les règles en vigueur lors de leur création.

Dans un sous-agent, **Permissions** affiche et modifie le mode de la conversation racine. Les sous-agents existants gardent leurs règles quand le mode change ; lorsqu’un sous-agent en lance un autre, le nouveau copie les règles de son parent direct.

Une conversation bifurquée copie les règles de sa source et a son propre mode. Si CodeNomad ne peut pas vérifier quelles règles retirer, la conversation bifurquée les conserve et vous pouvez toujours envoyer des messages.

Si le mode n’est pas confirmé, choisissez **Recharger les permissions**. Pour régler le mode initial, voir [Permissions autonomes des nouvelles conversations](settings.md#new-conversation-permissions).

## Consulter les règles Toujours autoriser enregistrées {#saved-rules}

Ouvrez **Statut → Permissions** et dépliez **Règles Toujours autoriser** pour consulter en lecture seule les accords **Toujours autoriser** enregistrés pour le projet. Cette vue fonctionne pour tout projet ouvert, même sans conversation sélectionnée.

- La liste ne se charge que lorsque vous dépliez **Règles Toujours autoriser**. La replier annule une lecture en cours. Utilisez **Recharger les règles enregistrées** (ou **Réessayer** après une erreur) pour actualiser.
- Lorsqu’une conversation est placée dans un worktree lié, CodeNomad lit les règles enregistrées de ce worktree exact au lieu de se rabattre sur le répertoire principal.
- **Aucune règle enregistrée pour ce projet.** s’affiche uniquement après une réponse vide confirmée. Un accès refusé, une erreur d’authentification, une absence de prise en charge du serveur, un projet fermé, une liste trop volumineuse ou une erreur de lecture affichent des états distincts et effacent toute règle affichée précédemment.

## Récupérer les demandes manquantes ou périmées {#request-recovery}

1. Vérifiez l’indicateur de connexion et reconnectez-vous au même backend/projet.
2. Laissez la récupération réconcilier les demandes natives en attente ; les demandes connues et brouillons restent conservés si la couverture est incomplète.

Les échecs temporaires de récupération sont réessayés en arrière-plan sans créer de notification. Si le plugin OpenCode intégré ne peut pas lister les demandes en attente, un seul avis par backend s’affiche dans l’onglet du navigateur jusqu’à ce que la récupération réussisse.

Une réponse incomplète n’est pas une file vide faisant autorité, et un avis de plugin indisponible n’autorise pas à répéter un prompt, une réponse ou une approbation. Recharger la configuration peut annuler des Forms/autorisations natifs ; ne l’utilisez pas comme bouton d’actualisation habituel des demandes. Voir [Dépannage](troubleshooting.md) et [Configuration d’OpenCode](opencode.md).
