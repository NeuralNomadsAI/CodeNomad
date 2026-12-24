# Conversations

Les messages affichent du Markdown, des formules mathématiques LaTeX en Unicode, du code, des diffs et les images de résultats d’outils prises en charge. Les formules LaTeX en ligne (`$...$`, `\(...\)`) et en bloc (`$$...$$`, `\[...\]`) s’affichent en typographie Unicode lisible sans toucher aux montants monétaires, aux variables shell ni au code. Un patch portant sur plusieurs fichiers affiche les changements par fichier dans la limite d’affichage ; la copie de la sortie de l’outil inclut tous les fichiers. **Contenu des messages** change la visibilité sans supprimer les parties enregistrées ; [Historique](history.md#operation-reference) distingue les commandes d’affichage du nettoyage.

Les en-têtes de raisonnement et d’outils indiquent la durée de chaque étape, comptée en direct pendant son exécution ; les durées inférieures à une seconde ne sont pas affichées. Lorsque **Tokens** est affiché dans **Contenu des messages** (le préréglage **Tout** l’affiche), chaque message d’agent se termine par une seule ligne de tokens et de coût après son texte final. Cette ligne additionne le message et les messages contenant les outils et raisonnements que couvre son action **Supprimer les outils et raisonnements de cette réponse**, dans la transcription chargée ; dépliez-la pour les comptes de raisonnement et de cache.

## Diagrammes Mermaid {#mermaid}

Les organigrammes larges peuvent s’afficher de haut en bas pour tenir dans la largeur disponible.

CodeNomad dessine les blocs `mermaid` et `mmd` au fil des lignes reçues. Si une ligne ne peut pas être dessinée, le dernier diagramme valide peut rester visible jusqu’à la fermeture du bloc. Utilisez **Afficher la source** / **Afficher le diagramme** dans l’en-tête du code ; Copier conserve le texte source. Les diagrammes d’architecture, kanban et de paquets affichent leur source. Le rendu est local, sans réseau, limité à 50 000 caractères et 500 arêtes.

## Trouver des conversations et naviguer {#navigate-conversations}

1. Sélectionnez une ligne sous **Sessions**, ou utilisez **Nouvelle session** pour démarrer une conversation parente.
2. Cliquez sur le chevron d’un parent pour déplier ou replier ses sous-sessions en conservant leurs badges. Déplié ou replié, le chevron affiche l’état le plus urgent de ses descendants : en attente de saisie, actif, en compactage ou inactif ; son libellé accessible les compte. Faites un clic droit dessus et choisissez **Marquer comme lu** pour effacer d’un coup les badges **Inactif** et **Interrompu** de la conversation et de toutes ses sous-sessions.
3. Utilisez **Rechercher des sessions…**, **Sessions principales** / **Sous-sessions**, le filtre de worktree et le tri **Activité**, **Nom** ou **Worktree** pour réduire la liste. Dans les résultats de recherche, faites glisser le pointeur sur les cases des lignes pour sélectionner ou désélectionner plusieurs conversations d'un coup.
4. Utilisez **Retour** et **Avancer** dans la barre latérale pour revisiter les conversations affichées.

Cliquez sur un badge **Inactif** ou **Interrompu** (**Effacer**) pour l’acquitter sans ouvrir la conversation, ou appuyez sur Entrée/Espace lorsqu’il a le focus. À la souris ou au stylet, maintenez un badge et glissez sur les autres pour en effacer plusieurs ; le glissement tactile conserve le défilement. Les indicateurs d’activité et de saisie/permission en attente restent visibles. Consulter la session efface **Inactif** ; **Interrompu** exige un geste explicite d’effacement. Les acquittements sont enregistrés avec l’état des sessions de cette fenêtre ; une nouvelle interruption réaffiche le badge.

La navigation normale est hiérarchique ; les résultats de recherche/filtre sont des entrées à plat avec l’identité et le worktree propres à chaque conversation. Dans **Réglages → Général**, **Déplier automatiquement les sous-sessions** est activé par défaut. Les branches visibles de la conversation sélectionnée s’ouvrent quand des sous-sessions commencent à travailler, à compacter ou à attendre une réponse. Désactivez l’option pour empêcher l’activité d’ouvrir des branches ; le dépliage manuel et la navigation explicite restent disponibles. Les branches ouvertes, y compris automatiquement, sont mémorisées pour la restauration.

Retour/Avancer est un historique de visites par onglet de projet et par fenêtre, pas l’ordre de la liste. **Session précédente** / **Session suivante** dans la palette parcourent plutôt la liste visible.

## Garder des conversations dans les favoris {#favorites}

Survolez une ligne de session ou placez-y le focus pour afficher ses actions. Sur écran tactile, elles sont visibles sans survol. Utilisez le bouton étoile ou, si la place manque, ouvrez **Plus d'actions** (⋯) et choisissez **Ajouter aux favoris** ou **Retirer des favoris**.

Dans l’arbre, les demandes en attente de votre réponse passent en premier. Les favoris remontent uniquement parmi les sessions du même niveau et du même parent. Chaque branche garde son état ouvert ou replié. Dans la recherche, **Activité** donne la priorité aux favoris qui correspondent, y compris les sous-sessions affichées. **Nom** et **Worktree** suivent leur propre ordre.

Dans la recherche de sessions, choisissez **Favoris uniquement**. **Afficher … résultats masqués** active les deux types de sessions sans changer la recherche, le worktree ni les autres filtres. **Réinitialiser** rétablit les filtres et le tri par défaut.

Les fenêtres reliées au même serveur CodeNomad et ouvertes sur le même dossier partagent les favoris. Le nettoyage préserve les favoris et leurs ancêtres ; la suppression explicite reste possible.

## Exporter une conversation {#export-conversation}

Ouvrez la conversation, puis choisissez **Exporter la conversation (JSON)** dans la **Palette de commandes**. L’option **Masquer une partie des données sensibles** est cochée par défaut. Les identifiants, sous-chemins et permissions peuvent rester visibles. Vérifiez le fichier avant de le partager. Si vous décochez cette option, il peut contenir des messages privés, des commandes et des secrets.

Choisissez **Exporter**, puis sélectionnez la destination ou, sur le Web, **Télécharger le JSON**. Le fichier contient les messages enregistrés par OpenCode, y compris ceux hors de l’historique visible. Les réponses, commandes shell et compactages en cours sont exclus. Les exports de plus de 32 Mio sont refusés.

## Importer une conversation {#import-conversation}

Choisissez **Importer une conversation…** dans la **Palette de commandes**, puis un fichier JSON exporté. La conversation s’ouvre dans le projet actuel avec vos réglages des nouvelles conversations : les permissions, l’agent et le modèle enregistrés dans le fichier sont ignorés. Une conversation que vous avez déjà reste inchangée. Les fichiers de plus de 32 Mio sont refusés.

## Archiver et restaurer {#archive}

Choisissez **Archiver la session** dans les actions d’une ligne pour conserver son historique tout en retirant sa branche inactive de la navigation normale. La conversation sélectionnée et les conversations en cours de travail ou attendant une réponse restent accessibles. L’archivage n’arrête pas le travail, ne supprime aucun message et ne change pas l’état d’archivage propre aux sous-sessions.

Ouvrez **Rechercher des sessions…** et choisissez **Sessions archivées** ou **Toutes les sessions**. Les lignes portent la mention **Archivée** et proposent **Restaurer la session**. Activez **Sous-sessions** pour trouver les enfants indépendamment, y compris sous un parent archivé. **Sessions non archivées** filtre selon l’état propre à chaque conversation. Restaurez un ancêtre archivé pour retrouver sa branche inactive dans la navigation normale.

## Choisir Agent, Modèle et Réflexion {#agent-model-thinking}

1. Utilisez les sélecteurs d’agent et de modèle du pied de la zone de saisie avant l’envoi.
2. Si le modèle expose des variantes, sélectionnez son effort de **Réflexion** ; **Par défaut** laisse la valeur native par défaut. Le niveau suit la conversation dans tous les onglets. Les nouveaux sous-agents en héritent sauf si un modèle leur est spécifiquement attribué.
3. Envoyez le prochain prompt et vérifiez les métadonnées agent/modèle de la réponse pour diagnostiquer un résultat.

Une nouvelle conversation démarre avec l’agent qu’OpenCode résout comme agent par défaut, qu’un plugin peut définir, sauf si vous en choisissez un autre. Les profils de sous-agent portent un badge **sous-agent** dans le sélecteur d’agent et le sélecteur `@`. Les infobulles des sélecteurs indiquent leurs raccourcis.

Ces choix d’exécution concernent les envois suivants, pas les réponses antérieures. Lire un ancien passage dans la chronologie ne remplace pas les choix actuels de la zone de saisie par les métadonnées historiques. La visibilité des modèles, les favoris et les connexions fournisseurs se gèrent dans [Fournisseurs](providers.md).

## Brouillons et pièces jointes {#drafts-attachments}

Sélectionnez du texte dans un message, puis faites un clic droit sur la sélection. Sur téléphone, les actions apparaissent automatiquement. **Ajouter en citation** et **Ajouter en code** insèrent le texte au curseur ou remplacent la sélection dans le brouillon. **Copier** place uniquement le texte sélectionné dans le presse-papiers.

Si la restauration au démarrage est activée, l’application de bureau restaure les fichiers et les images collées des brouillons enregistrés, dans les limites de pièces jointes.

Survolez une image jointe pour l’aperçu, ou choisissez **Agrandir l’image** sur une image jointe ou une image d’outil.
Utilisez **+** et **−** pour zoomer, et sélectionnez le pourcentage pour ajuster l’image à la fenêtre. À l’échelle ajustée, utilisez **←** et **→** pour passer entre les images d’une même réponse ou d’un même groupe de pièces jointes. **Échap** réinitialise d’abord le zoom, puis ferme l’aperçu.

1. Rédigez dans la conversation sélectionnée. Changer de conversation conserve son brouillon au lieu de l’envoyer.
2. Choisissez **Joindre un fichier…** dans le menu **Plus d'actions** de la zone de saisie, ou déposez ou collez, pour des fichiers de cet appareil ; ou tapez `@` pour sélectionner des fichiers du projet, agents ou compétences.
3. Vérifiez les étiquettes des pièces jointes et retirez tout ce qui n’est pas destiné au prochain envoi.

| Entrée | Source et effet |
| --- | --- |
| Pièce jointe de l’appareil | Le sélecteur, le dépôt ou le presse-papiers lit des octets depuis l’appareil exécutant l’interface ; ce n’est pas un chemin serveur. Tapez `@` pour mentionner les pièces jointes image, audio ou vidéo déjà dans ce brouillon sous **Pièces jointes**, en insérant un marqueur tel que `[Image #1]` sans dupliquer la pièce jointe |
| Référence de projet `@` | Résolue dans le projet/la Location de la conversation sur le backend, y compris son worktree. Ajouter `#7` ou `#10-25` puis sélectionner le résultat joint un instantané texte UTF-8 de ces lignes (lecture limitée à 5 Mio, comptée dans le budget de pièces jointes) ; **Tab** complète sans lire et **Maj+Entrée** conserve uniquement le chemin |
| Mention d’agent | Joint la référence de l’agent sélectionné plutôt que de modifier les messages passés |
| Compétence | Recherche les compétences de la Location par nom/description et joint une sélection de compétence retirable |

Les fichiers de l’appareil doivent être lisibles et respecter le budget de pièces jointes : au maximum 20 Mio chacun, 10 fichiers et 20 Mio au total. Un fichier refusé n’est pas joint ; lisez l’avis au lieu de supposer que toute la sélection a réussi.

Un fil de **Fil direct** accepte aussi des fichiers, dans les mêmes limites : collez-les ou déposez-les dans son champ de réponse, ou utilisez **Joindre un fichier…**. Quand un message avec des fichiers échoue, son bouton **Réessayer** n’apparaît que tant que l’application les détient. Une image envoyée apparaît dans son message ; sélectionnez-la pour l’agrandir. Après un redémarrage ou sur un autre appareil, le projet du fil doit être ouvert ; sinon, seul le nom du fichier s’affiche.

Choisir une compétence retire le jeton `@query` et ajoute une étiquette. L’envoi efface cette sélection de la zone de saisie, pas les instructions déjà enregistrées par OpenCode avec le message envoyé. Les messages historiques conservent les étiquettes de compétences.

Envoyer un message ramène la conversation à la fin, même si vous étiez remonté plus haut. Sur ordinateur, l’envoi place le focus clavier sur la conversation : les flèches, les touches de défilement par page et Espace la font défiler ; taper un caractère revient à la zone de saisie avec ce caractère. **Effacer le texte du prompt** dans **Plus d'actions** (par défaut **Ctrl/Cmd+K**) efface le brouillon de la zone de saisie.

Les brouillons sont un état de travail côté client, pas des messages natifs partagés. La restauration au démarrage peut conserver l’état de saisie pris en charge, mais ne considérez pas un brouillon non envoyé ou une pièce jointe comme une sauvegarde, ni comme disponible sur un autre appareil. Enregistrez le texte important avant d’effacer les données de démarrage ou de fermer un client dont la restauration est désactivée ; voir [Bureau](desktop.md).

## Ouvrir des fichiers depuis les réponses {#open-files-from-replies}

1. Les réponses de l’agent lient des fichiers du projet par des chemins relatifs et absolus.
2. Un chemin écrit en texte simple ou dans du code en ligne devient aussi un lien lorsque le worktree de la conversation est connu pour contenir le fichier, y compris des noms de fichiers dans tout système d'écriture ; les chemins inexistants restent en texte simple. Dans l'application de bureau, pour un projet sur cet ordinateur, les dossiers deviennent aussi des liens.
3. Un clic simple ouvre le fichier lié dans l’aperçu du fichier, lu depuis le worktree de la conversation.
4. Dans l'application de bureau, pour un projet sur cet ordinateur, l'aperçu du fichier garde les fichiers texte et les images qu'il sait afficher. Les dossiers, les autres fichiers (vidéos, PDF…), les chemins hors du worktree et les liens `file:` s'ouvrent avec votre système, comme toujours avec Ctrl/Cmd-clic et le clic milieu ; une erreur s'affiche s'ils ne peuvent pas être ouverts.
5. Ailleurs, les clics modifiés (Ctrl/Cmd-clic, Maj-clic, clic milieu) et les liens hors du worktree de la session conservent le comportement normal des liens.

## Commandes et mode shell {#commands-shell}

1. Tapez `/` et choisissez une commande personnalisée, puis saisissez ses arguments. Pour utiliser un brouillon comme arguments, tapez `/` au début du brouillon et choisissez la commande. Le texte après le curseur est conservé.
2. Pour une commande shell directe, tapez `!` au début d’une zone de saisie vide — ou pendant la lecture de la conversation avec une zone de saisie vide — pour lui donner le focus et entrer en **Mode shell**.
3. Envoyez la commande. La commande et sa sortie apparaissent dans la conversation comme un appel shell de l’agent. Pour quitter le mode shell sans l’exécuter, utilisez Échap, ou Retour arrière dans un champ vide.

Seuls les noms de commandes slash connus passent par le chemin des commandes personnalisées ; un `/text` inconnu est un prompt ordinaire. Les pièces jointes fichier/image ne sont pas envoyées par ce chemin et restent disponibles pour un prompt ultérieur ; le texte collé utilisé dans les arguments est résolu dans ceux-ci.

Le mode shell exécute une demande shell native de session, et ne demande pas au modèle de proposer une commande. Il peut modifier des fichiers et démarrer des processus sur l’hôte d’exécution. Les paramètres d’environnement du profil s’appliquent avant le prochain prompt, la prochaine commande personnalisée ou demande shell ; ils ne redémarrent pas un service existant. Voir [Intégrations](integrations.md) et [Configuration d’OpenCode](opencode.md).

## Orienter, mettre en file et modifier les suivis {#follow-ups}

1. Dans **Paramètres → Général**, activez **Mettre les prompts envoyés en file d’attente** pour mettre en file les suivis envoyés pendant que la session travaille ; laissez-le désactivé (par défaut) pour orienter la tâche en cours.
2. Pendant que la session travaille, envoyez un suivi avec ce comportement. Pour l’autre comportement, choisissez **Mettre le message en file d'attente** ou **Injecter maintenant** dans le menu **Plus d'actions** de la zone de saisie, ou utilisez le raccourci d’envoi alternatif (par défaut **Alt+Enter** sous Windows et Linux, **Cmd+Shift+Return** sous macOS ; voir [Raccourcis](shortcuts.md)).
3. Dans la file de prompts, utilisez **Copier**, **Injecter maintenant**, **Remettre en file**, **Modifier le prompt en attente** ou **Retirer le prompt en attente** tant que l’entrée est encore en attente. Un prompt que CodeNomad n’a pas encore transmis à OpenCode propose les mêmes actions, sauf la modification.

| Livraison | Effet |
| --- | --- |
| Orienter | Entrée d’orientation native pour l’exécution en cours |
| Mettre en file | Suivi natif en file, conservé pour traitement ultérieur |

Au repos, un envoi ordinaire utilise le chemin immédiat normal quel que soit ce réglage, et l’alternative de **Plus d'actions** n’est pas disponible. La modification restaure un prompt en attente et ses pièces jointes retirables dans la zone de saisie ; **Annuler la modification** quitte ce mode. Un prompt déjà consommé par OpenCode n’est plus une entrée en attente modifiable. Retirer une entrée n’annule pas le travail déjà effectué.

Si l’envoi reste non confirmé après la tentative, choisissez **Garder en brouillon**. CodeNomad effectue une vérification : si la session est inactive et qu’OpenCode indique que le message portant cet identifiant exact est introuvable, vous pouvez renvoyer le brouillon. Si la session est toujours active, que le message est retrouvé ou que la vérification échoue, CodeNomad indique pourquoi l’envoi reste bloqué. Rien n’est envoyé automatiquement. Le message d’origine peut encore arriver ou avoir déjà été traité ; vérifiez la conversation et la file de messages avant de le renvoyer.

## Poser une question annexe avec /btw {#side-question}

1. Envoyez `/btw your question` dans une conversation existante, ou `/btw` pour ouvrir la fenêtre de question annexe.
2. Lisez la réponse, utilisez **Copier la réponse**, ou choisissez **Annuler la question** pendant son attente.
3. Fermez la fenêtre une fois terminé.

C’est une demande au modèle distincte utilisant le contexte de la session. Elle n’exécute pas de boucle d’outils, n’effectue pas d’actions et n’ajoute pas sa question/réponse à la conversation. Les pièces jointes fichier/image restent dans la zone de saisie ; le texte collé utilisé dans la question est inclus comme texte.

La fenêtre de question annexe flotte en superposition non modale sur la conversation sans déplacer la zone de saisie ; appuyez sur **Échap** pour la fermer, puis envoyez à nouveau `/btw` pour rouvrir la dernière réponse sans nouvelle requête au modèle. Fermer annule une demande annexe en attente sans interrompre la session principale. Quitter la conversation active efface cette fenêtre éphémère ; copiez d’abord ce dont vous avez besoin.

## Continuer jusqu’à un objectif avec /goal {#goal}

1. Envoyez `/goal` suivi d’un objectif, par exemple `/goal Make every test pass`. La session continue de travailler, tour après tour, jusqu’à ce que le relecteur d’objectif d’OpenCode juge l’objectif atteint.
2. Tant que la conversation a un objectif, **Statut** l’affiche sur une ligne au-dessus de **Tokens** : son état (**Actif**, **En pause** ou **Atteint**), l’objectif et les tours utilisés sur le maximum autorisé. Survolez l’objectif ou donnez-lui le focus pour le lire en entier, avec la raison du dernier changement, par exemple pourquoi l’objectif s’est mis en pause ou a été atteint.
3. Utilisez **Mettre l'objectif en pause** ou **Reprendre l'objectif** sur cette ligne, ou envoyez `/goal pause` ou `/goal resume`. Utilisez **Effacer l'objectif** ou `/goal clear` pour supprimer l’objectif.

Un objectif appartient à sa conversation : les sous-sessions et les bifurcations commencent sans objectif. OpenCode met aussi un objectif en pause de lui-même quand vous arrêtez la session, quand une exécution échoue, quand il ne progresse plus, à sa limite de tours ou au redémarrage du service ; reprenez-le pour continuer. Mettre en pause ou effacer n’annule pas le travail déjà fait. Sans objectif, ou avec un service OpenCode qui ne prend pas en charge les objectifs, la ligne n’apparaît pas.

## Suivre les automations de la session avec /automation {#automations}

1. Créez ou gérez des automations planifiées ou événementielles dans une conversation avec `/automation` (ou via les outils d’automation de l’agent).
2. Tant que la conversation comporte des automations, **Statut** les affiche au-dessus de **Tokens** (sous **Objectif** lorsqu’un objectif est actif) : chaque ligne montre son état (**Active**, **En pause** ou **Terminée**), son nom, la prochaine exécution ou la règle, et le nombre d’exécutions. Les automations terminées restent repliées sous **Terminées (N)** jusqu’à ouverture.
3. Survolez une ligne ou donnez-lui le focus pour lire son déclencheur, sa planification et sa dernière sortie, ou cliquez dessus pour ouvrir la fenêtre de détail. Utilisez **Exécuter maintenant** (pour les automations planifiées actives quand OpenCode le prend en charge), **Mettre l'automation en pause**, **Reprendre l'automation** ou **Supprimer l'automation** sur une ligne pour la piloter directement. Pendant une exécution, la ligne affiche **En cours** et masque **Exécuter maintenant**.
4. **Modifier l'automation** change le nom, la planification, le prompt et l'expiration d'une automation de prompt programmée, en conservant son historique. Écrivez les dates comme `2027-01-31T09:00` ou `in 8 hours`, et videz **Expiration** pour la retirer. Les automations shell, code ou déclenchées par un événement se modifient par l'agent. Si l'automation a changé entre-temps, rien n'est enregistré.

Seules les automations appartenant à la conversation active s’affichent. La suppression est définitive et n’annule pas le travail déjà effectué. Sans automation, ou avec un service OpenCode qui n’expose pas l’API d’automation, le bloc n’apparaît pas.

## Suivre les tâches en arrière-plan de la session {#background-jobs}

1. Ouvrez **Statut** dans le panneau droit lorsqu’une conversation est active et dépliez **Tâches en arrière-plan**, distinct de **Shells en arrière-plan** lié au worktree.
2. Chaque ligne affiche une tâche d’arrière-plan hors shell (**Sous-agent**, **Image**, **Vidéo** ou **Mode Code**) avec son état (**En cours**, **Terminée**, **Échec** ou **Annulée**), son titre, une barre de progression réelle lorsqu’elle est transmise, la phase ou le message d’état et le temps restant estimé pendant l’exécution. Survolez une ligne, donnez-lui le focus, appuyez sur `Entrée` ou `Espace`, ou touchez-la pour lire ses détails complets bornés.
3. Au-delà de 32 tâches, utilisez **Page précédente** et **Page suivante** pour parcourir toute la liste. Repliez **Tâches en arrière-plan**, masquez la section ou changez son ordre depuis **Personnaliser le panneau droit**.

Une ligne en cours propose un bouton **Arrêter** qui arrête cette tâche sans confirmation ; la ligne affiche ensuite l’état indiqué par OpenCode. Si OpenCode ne sait pas annuler les tâches, le bouton est absent. La section démarre repliée, charge uniquement lorsque vous la dépliez pour la conversation active, se replie lors d’un changement de conversation, s’actualise sur les événements de mise à jour des tâches tant qu’elle est dépliée, affiche **Aucune tâche en arrière-plan.** lorsqu’elle est vide et propose **Réessayer** en cas d’erreur temporaire de lecture. Si un service OpenCode n’expose pas cette route, la section reste masquée.

## Bifurquer, annuler et récupérer une exécution échouée {#fork-errors}

L’annulation retire le message choisi et tout ce qui le suit, et remet son texte dans le composeur, à la place du brouillon. Elle arrête d’abord une réponse en cours. Dans un dépôt Git, les fichiers reviennent aussi en arrière : ceux que les réponses retirées ont modifiés retrouvent leur état antérieur, et perdent les changements que vous ou une autre conversation du même dossier y avez apportés depuis. Les fichiers ignorés par Git et les nouveaux fichiers de plus de 2 Mio restent tels quels, comme tous les fichiers d’un dossier sans Git. Tant que vous n’avez pas envoyé de nouveau message ni compacté la conversation, **Rétablir le dernier message**, au-dessus de la conversation, restaure les messages et les fichiers, en remplaçant tout changement apporté depuis à ces fichiers. Pour revenir en arrière sans toucher aux fichiers, choisissez **Bifurquer après ce message** sur la dernière réponse à garder. Le serveur doit prendre en charge l’annulation et la suppression des outils et raisonnements.

1. Choisissez **Bifurquer après ce message** pour démarrer une conversation distincte à partir de ce point. La copie apparaît à la racine de la liste des sessions. L’originale reste intacte. Une longue conversation prend du temps à copier : le bouton indique que la copie est en cours et vous pouvez continuer à travailler. La copie s’ouvre une fois prête si vous êtes toujours sur l’originale ; sinon elle apparaît dans la liste des sessions.
2. Pour annuler, examinez attentivement **Annuler les changements jusqu'ici (supprime les messages)**. La palette propose **Annuler le dernier message** quand le dernier tour est chargé et qu’un message utilisateur peut être annulé, et **Rétablir le dernier message** quand une annulation est en cours.
3. Si l’exécution échoue, consultez l’erreur de réponse et les détails **Échec de l'envoi** avant d’envoyer à nouveau.

La bifurcation copie le contexte de conversation jusqu’au point sélectionné ; elle ne crée pas de worktree Git et n’isole pas les fichiers. Utilisez une bifurcation pour une discussion alternative sans réécrire le parcours initial.

Un statut **Nouvelle tentative** avec un compte à rebours signifie qu’OpenCode réessaie de lui-même après une erreur du fournisseur ; attendez ou arrêtez la session plutôt que d’envoyer à nouveau. Une exécution échouée peut déjà avoir exécuté des outils : vérifiez [Fichiers](files.md), les [demandes](permissions.md) en attente et l’activité native avant de réessayer. **Arrêter la session** interrompt l’exécution, sans annuler les changements aux fichiers ou aux services externes.

**Reconnexion** peut indiquer que CodeNomad rétablit le flux d’événements ou actualise l’historique de la conversation. Dans une conversation déjà chargée, vous pouvez envoyer des messages ordinaires pendant que l’historique se met à jour après la reconnexion, sauf si une demande de page plus ancienne était en cours lors de la déconnexion. Les actions qui utilisent l’historique, comme `/undo`, attendent la fin de l’actualisation. Un envoi refusé conserve le brouillon et affiche une erreur. Si un message reste non confirmé, vérifiez-le avec [**Garder en brouillon**](#follow-ups). Une commande slash non confirmée attend son accusé de réception. La reconnexion ne renvoie rien automatiquement.

L’enregistrement automatique peut écarter les plus anciens accusés de réception en attente pour les messages ou commandes des conversations fermées. Ils ne bloquent alors plus l’envoi après un redémarrage.
