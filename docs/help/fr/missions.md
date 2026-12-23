# Missions

Une Mission rassemble un objectif, une conversation de coordination, des tâches et leurs résultats. Ouvrez **Missions** dans le panneau droit.

L’onglet **Missions** apparaît si l’espace de travail actuel le prend en charge. Si la liste ne se charge pas, choisissez **Réessayer**.

## Afficher ou masquer Missions {#activation}

Dans **Personnaliser le panneau droit**, cochez **Missions** pour afficher l’onglet, ou décochez et confirmez pour le masquer. Ce geste désactive aussi les Missions sur le serveur CodeNomad connecté : les agents n’ont plus les outils de Mission, et aucun tour ni aucune exécution planifiée ne démarre tant que la case n’est pas recochée. Les exécutions manquées entre-temps ont alors lieu une seule fois. Rien n’est supprimé ni mis en pause. Si le changement échoue, l’onglet conserve la visibilité choisie. **Réinitialiser** n’agit que sur la disposition.

## Créer une Mission {#create}

Les clients appairés utilisent le même formulaire et les mêmes commandes.

Choisissez **Créer une mission** pour ouvrir le formulaire. Il remplace l’arborescence jusqu’à ce que vous choisissiez **Créer** ou **Annuler**. Une création confirmée sélectionne la mission ; si elle est refusée, le formulaire reste modifiable.

Demandez à un agent dans toute conversation du projet, y compris un sous-agent ou un passage programmé, de préparer une Mission séparée, ponctuelle ou programmée. Sa conversation reste inchangée ; une nouvelle coordination est créée par défaut. Gardez le backend CodeNomad propriétaire disponible. Demander explicitement **Démarrer automatiquement** autorise le premier démarrage de cette nouvelle Mission ; la récupération lit le résultat d’origine. Les agents peuvent aussi lister, enregistrer, mettre en pause, reprendre et supprimer les Missions programmées du projet, y compris celles créées dans l’éditeur. Une action non confirmée conserve sa demande d’origine pour consulter son état en lecture seule.

### Configuration {#saved-briefs}

Les agents peuvent consulter toutes les Missions du projet, y compris les vôtres, depuis toute conversation possédée. Les vues en lecture seule couvrent tâches, résultats, nettoyage, passages programmés et choix des sources ; consulter ne lance ni ne relance le travail.

Les agents peuvent aussi diagnostiquer la programmation, préparer ses réglages en préservant un OFF explicite et reprendre une modification partielle confirmée avec sa demande d’origine.

Pour les Missions ponctuelles, les agents peuvent démarrer, reprendre, mettre en pause douce, interrompre immédiatement, arrêter, modifier, supprimer, reprendre la coordination après échec ou demander un rapport manquant. Cela inclut vos Missions, avec les mêmes contrôles d’admission et de révision que le panneau. La suppression suit votre préférence de suppression des sessions gérées, sauf choix explicite. Un contrôle ou nettoyage non confirmé conserve son identité ; les agents lisent son état enregistré avant de poursuivre explicitement une action partielle confirmée.

**Configuration** charge éventuellement un objectif, des notes, un scénario et des choix d’agents et de modèles enregistrés. Son nom fournit le titre modifiable. Vérifiez les champs remplis avant de créer.

Les agents peuvent lire, enregistrer, remplacer ou renommer, supprimer et réparer les configurations, y compris enregistrer les instructions d’une Mission existante. Ils peuvent aussi modifier les profils par défaut, globalement ou par scénario, rétablir l’héritage, réinitialiser les préférences invalides et modifier la préférence de suppression des conversations de tâches. La bibliothèque et ces préférences s’appliquent à tous les projets du profil CodeNomad. La profondeur des sous-agents du projet accepte 1 à 10 ou **Hériter**, avec réparation d’un bloc de configuration vide. Chaque modification vérifie la valeur lue et préserve les changements humains intervenus depuis.

**Enregistrer la configuration**, en bas à côté de **Annuler** et **Créer**, nomme et enregistre une configuration réutilisable. Elle inclut **Démarrer automatiquement** ; la programmation se choisit à part. L’engrenage des missions ouvre **Paramètres** ; choisissez ensuite **Missions** pour accéder à la bibliothèque des configurations. Retirer une configuration conserve les missions et conversations existantes.

Pour remplacer une configuration enregistrée, utilisez son nom et choisissez **Remplacer**. Si plusieurs portent ce nom, chargez d’abord celle à remplacer. Un nouveau nom crée une copie tant que la bibliothèque dispose de place.

### Objectif, Titre et Notes {#mission-instructions}

- **Objectif** : le résultat souhaité et comment le vérifier.
- **Titre** : le nom dans l’arbre. Pour une Mission vierge, il suit la première phrase de l’objectif, dans la limite de 60 caractères ; vous pouvez le modifier.
- **Notes** : du contexte, des contraintes ou des consignes complémentaires pour les agents, facultatifs. Mettez-y ce qui est utile au travail, plutôt que des réglages d’interface.

### Options et scénario {#playbooks}

**Scénario** choisit la méthode de travail du coordinateur : Mission flexible, Débogage, Exploration, Livraison produit ou Comparer deux modèles. [Scénarios](playbooks.md) décrit leurs rôles et étapes.

Le scénario guide les agents dans leurs permissions natives. Un commit, push, une pull request ou une modification du suivi de tickets demande une instruction explicite pour cette action dans l’objectif ou les Notes.

### Profondeur des sous-agents {#profiles}

**Profondeur des sous-agents** est un réglage de projet pour toutes ses conversations OpenCode. Choisissez **Hériter** ou une profondeur de 1 à 10 ; ce choix est enregistré immédiatement. Le **ⓘ** indique la profondeur effective observée, les permissions d’imbrication et les fichiers de configuration. Lorsque la profondeur héritée effective est connue, le sélecteur affiche **Hériter ({depth})**.

Les informations de profondeur des sous-agents indiquent leur source effective sous **Fichier de configuration OpenCode :**.

Enregistrer une profondeur de projet autorise aussi les sous-agents à déléguer dans cette limite, en primant sur les restrictions de General d’autres fichiers lorsque le réglage est compatible. **Hériter** retire la règle ajoutée. Enregistrer ne recharge pas OpenCode et ne modifie pas les conversations en cours.

### Agents et modèles {#agents-models}

Dépliez **Agents et modèles** pour modifier une ligne **Agent** / **Modèle** / **Réflexion** par rôle. Une fois la section repliée, le résumé affiche toujours les choix demandés. La création part des valeurs par défaut de **Paramètres → Missions** ; les changements dans le formulaire s’appliquent à cette mission.

Définissez les valeurs par défaut pour **Toutes les missions** ou pour un scénario particulier. Chaque modification est enregistrée immédiatement. Les listes de modèles suivent les réglages de visibilité et de favoris du sélecteur de conversation ; un modèle enregistré hors liste reste sélectionné.

**Comparer deux modèles** exige des modèles différents pour A et B ; changer seulement Réflexion ne suffit pas. Le juge aveugle utilise le modèle du coordinateur sauf choix différent. Employer A ou B comme juge peut biaiser la comparaison.

[Planifier une mission](missions.md#native-scheduling) exige de choisir explicitement un agent et un modèle pour le coordinateur et chaque rôle du scénario.

### Démarrer automatiquement {#automatic-start}

**Démarrer automatiquement** se trouve hors de Programmation et reste décoché par défaut. Laissez-le décoché pour créer une Mission en pause, puis utilisez ▶ **Démarrer** dans l’en-tête. Cochez-le pour demander le démarrage après confirmation de la création, avec les contrôles habituels et la préparation automatique de la programmation.

Si le démarrage automatique d’une Mission ponctuelle reste incertain, utilisez **Vérifier l’état** sur la Mission créée avant de réessayer.

### Autonomie du coordinateur {#coordinator-goal}

Les missions continuent tant que les tâches avancent, sans plafond de tours. Le coordinateur attend les rapports des sous-missions et se met en pause après cinq tours sans progrès. Reprenez depuis les commandes de la mission. Une mission à laquelle il ne reste que des sous-missions programmées reste active, sans nouveau tour.

## Programmation {#daily-schedules}

Une Mission avec un horaire répété ou un événement reste une seule ligne de la liste : chaque lancement remplace le précédent dans la même conversation de coordination, et attend tant que le précédent est encore actif. Son détail affiche **Lancer quand**, **État voulu**, le prochain réveil ou la prochaine vérification, **Passages lancés** et **Exécutions passées** (date et issue de 20 lancements passés au maximum, avec le motif sous les exécutions en échec lorsqu’il est enregistré). Si **Démarrer automatiquement** est décoché, elle est créée en pause. **Modifier la mission sélectionnée** ouvre un éditeur dans le panneau ; le prochain lancement utilise les modifications enregistrées. **Supprimer la mission sélectionnée…** retire d’abord sa programmation. Utilisez les [commandes de la barre d’outils](#controls-recovery) pour mettre la Mission en pause, la reprendre ou l’arrêter.

### Critères {#native-scheduling}

Dans le formulaire de création, choisissez **Horaire** sous **Lancer quand**. Le premier critère est **Horaire**, réglé au départ sur **Tous les jours** à `09:00` (`0 9 * * *` dans **Expression cron**).

Choisissez un raccourci de récurrence (**Tous les jours**, **Toutes les N heures**, **Toutes les N minutes**, **Certains jours de la semaine** ou **Un jour de chaque mois**) pour remplir **Expression cron**, ou modifiez directement **Expression cron** (**Avancé (cron)**). **Un jour de chaque mois** ignore les mois qui ne comportent pas le jour choisi. **Fuseau enregistré (IANA)** est toujours affiché pour un horaire et utilise au départ le fuseau local détecté, ou `UTC` si la détection échoue. **Une fois, à une date** lance la mission une seule fois, à la **Date** et à l’heure saisies, dans le fuseau de l’horaire ; ce raccourci ne se combine pas avec une condition d’événement.

**Ajouter un critère** ajoute une ligne d’horaire. Utilisez le sélecteur de type d’une ligne pour choisir entre **Horaire** et les critères d’événement ; changer de type réinitialise ses champs. Réordonnez les lignes avec ↑ et ↓, et supprimez-les avec la corbeille. Gardez au moins un critère.

La planification fonctionne tant que le serveur CodeNomad tourne et qu’OpenCode est disponible.

### Événements et combinaisons {#scheduling-conditions}

Pour **Activité du dépôt**, appuyez sur le bouton du fournisseur pour parcourir GitHub, GitLab et Gitea, puis sur celui de l’événement pour parcourir les ouvertures ou fusions de demandes et les nouveaux tickets. Saisissez le nom d’hôte de la forge dans **Git**, puis `owner/repository` dans **Dépôt**. **Auteur (facultatif)** accepte des noms comme `dependabot[bot]`.

Les vérifications utilisent `gh`, `glab` ou `tea` sur l’ordinateur où tourne le serveur CodeNomad, même si toutes les fenêtres sont fermées. Les dépôts publics sont accessibles anonymement ; pour une forge auto-hébergée, connectez le CLI à cet hôte. Des critères GitHub distincts couvrent les nouvelles demandes de tirage, les tickets, les notifications et les alertes Dependabot. Pour les notifications et les alertes, connectez `gh` avec [l’accès aux notifications](https://docs.github.com/en/rest/activity/notifications) ou [la lecture des alertes](https://docs.github.com/en/rest/dependabot/alerts). Les notifications gardent leur état de lecture ; les alertes corrigées ou ignorées sont incluses. Laissez **Dépôt GitHub (facultatif)** vide pour suivre les notifications de tout le compte.

Pour **Nouveaux commits sur une branche locale**, saisissez le dossier local dans **Dépôt**, puis le nom de la branche dans **Branche**. Pour **Nouveaux commits sur une branche distante**, choisissez le fournisseur avec son bouton, puis renseignez **Git**, **Dépôt** (`owner/repository`) et **Branche**. Pour **Modification de fichiers explicites**, saisissez un seul chemin relatif au projet dans **Chemins relatifs des fichiers (un par ligne)**. Le champ est sur une seule ligne et supprime les sauts de ligne collés. Ajoutez un critère distinct par fichier.

- **ou** combine des horaires voisins, ou des événements voisins.
- **si** : les événements après des horaires sont leurs conditions. À chaque horaire, l’un d’eux doit avoir changé depuis le repère enregistré pour cet horaire.

Les événements en tête peuvent lancer un passage à chaque nouvelle occurrence ; les planifications composées uniquement d’événements créées depuis le formulaire vérifient toutes les 15 minutes (une planification enregistrée peut utiliser une autre cadence). La première vérification planifiée établit la référence, de sorte que les changements survenus avant cette vérification y sont intégrés sans lancer de passage. Ce repère avance dès qu’un lancement est déclenché, si bien qu’un lancement en échec ne se redéclenche pas pour le même événement. Les passages ne se chevauchent pas.

### Compteurs et historique {#scheduling-limits}

Dans **Session du coordinateur**, le choix par défaut est **Nouvelle session**. Une mission programmée réutilise la même conversation à chaque lancement. Choisissez **Session existante** pour sélectionner une conversation racine éligible dans la copie de travail ouverte ; la mission utilise la Location de cette conversation. Chaque lancement applique le profil du coordinateur et conserve la transcription et les permissions. Les commandes de la mission affectent aussi le travail déjà en cours dans cette conversation. Plusieurs missions peuvent utiliser la même conversation : elles y travaillent l’une après l’autre. Si l’heure d’un lancement arrive alors que le précédent travaille encore ou est en pause, il attend sa fin.

Vous pouvez demander à un agent de préparer la programmation dans sa conversation racine actuelle. Les passages attendent que la conversation soit au repos.

Une politique enregistrée que l’éditeur ne peut pas représenter reste sous **Politique de lancement enregistrée** jusqu’à son remplacement explicite. Une mission enregistrée qui avait une date de fin, une limite de lancements ou un budget de tokens revient en pause, et ses notes indiquent les limites qui ne s’appliquent plus.

Pour une mission immédiate, choisissez **Ajouter une conversation** dans **Conversations suivies**, puis une conversation. Avant de choisir **Démarrer**, vous pouvez modifier la sélection ou la retirer avec ×.

La vérification d’une branche distante lit directement le dépôt saisi, sans récupération locale. Plusieurs commits entre deux vérifications donnent lieu à un seul passage.

## Suivre l’arbre et lire les résultats {#tracking}

Le chevron déplie ou replie les tâches d’une mission. Cliquez sur une ligne pour sélectionner la mission ou la tâche ; les actions de la sélection restent dans l’en-tête. Une mission sans tâche n’a pas de chevron. **Filtrer les missions** filtre les missions à mesure qu’elles se chargent, de la plus récente à la plus ancienne.

L’icône en forme d’œil affiche ou masque **Résumé** dans le lecteur central et suit votre sélection tant qu’elle reste activée. Sélectionnez la mission et choisissez **Ouvrir la conversation** pour son coordinateur, ou sélectionnez une tâche et choisissez **Ouvrir la conversation de la tâche** si l’action est disponible. Le mode conversation suit aussi la sélection. Chaque mode désactive l’autre. Cliquez à nouveau sur le bouton actif pour arrêter le suivi. **Plus d'actions** (⋯) propose les commandes d’interruption, d’enregistrement de configuration et de modification applicables.

En haut du lecteur, **Vue nodale** montre la mission sous forme de graphe : un nœud par tâche, avec une flèche de chaque tâche vers celles qui en dépendent. Les tâches reliées à aucune autre viennent en dernier. Les nœuds apparaissent et changent d’état pendant que la mission avance. Cliquez sur un nœud pour lire sa tâche, ou sur celui d’une sous-mission pour voir son propre graphe. Depuis une tâche, **Vue nodale** vous ramène au graphe. Cette vue ne modifie rien dans la mission.

La sélection, les sections développées et le lecteur appartiennent à chaque onglet de projet et sont restaurés avec lui. Des onglets ouverts sur le même projet peuvent lire des rapports différents ou garder un rapport dans l’un et la conversation, un fichier ou un aperçu web dans l’autre. Ouvrir ou fermer un lecteur change uniquement cet onglet ; le travail des Missions et les confirmations de lecture des résultats terminés restent partagés dans la fenêtre.

Les missions et les tâches de la mission sélectionnée se chargent automatiquement. Si l’actualisation échoue, la dernière liste reste visible. Cliquez sur **Réessayer** pour la mettre à jour.

### Couleurs et états {#status-colours}

Le drapeau indique l’état de la Mission ; son chevron porte l’attention de ses tâches. Une entrée récurrente utilise une icône de répétition.

| Couleur et forme | Sens |
| --- | --- |
| Rouge | Une question ou permission attend votre réponse. Sélectionnez la Mission ou la tâche concernée pour ouvrir le panneau d’interruption. |
| Jaune | Une activité native a été observée. |
| Symbole pause orange | En pause jusqu’à la reprise de la Mission. |
| Triangle d’avertissement orange | Interrompue, avec une action pour continuer. |
| Vert | Une Mission, tâche ou exécution programmée réussie attend votre consultation dans cette fenêtre. |
| Sablier d’accent | **En attente programmée** : le prochain réveil est confirmé. L’accent suit votre palette. |
| Icône d’accent seule | Mission préparée ou tâche qui n’a pas commencé. |
| Neutre | Fin consultée ou programmation arrêtée ; lisez le texte d’état. |

Sélectionnez une Mission ou tâche verte, cliquez ou balayez les icônes vertes des tâches, ou choisissez **Marquer comme lu** dans le menu du chevron. Pour **Passage réussi à consulter**, sélectionnez explicitement la ligne récurrente dans la fenêtre active ou utilisez **Marquer comme lu**. L’icône revient à l’attente si la programmation reste active, sinon au neutre. Les nouveaux résultats reçus sur une ligne déjà sélectionnée restent à consulter.

Retirer une tâche conserve son historique.

### Questions et décisions {#questions}

Le coordinateur est invité à trancher lui-même les questions et à consigner ses choix. Il peut vous interroger une fois avant la première tâche d’une mission ponctuelle, puis seulement si votre objectif ou vos **Notes** le demandent. Répondez dans le dock d’interruption. Sélectionnez une tâche de décision pour lire son résultat et le **Résumé**, ainsi que les **Prochaines étapes recommandées** et les **Preuves** si elles sont fournies. Une tâche terminée sans rapport actuel affiche **Terminée** et, si elle existe, une **Note du coordinateur**. Les [Scénarios](playbooks.md) détaillent ces modalités.

### Avancement et résumé {#briefings}

Ouvrez **Résumé** dans le lecteur central pour consulter les réalisations enregistrées, les obstacles signalés et le résumé final du coordinateur, ou choisissez **Ouvrir la conversation** pour écrire directement au coordinateur.

## Contexte et résultats {#context-flow}

Une nouvelle Mission ou un passage programmé possède son propre plan. Placez les résultats antérieurs utiles dans Objectif ou Notes, ou demandez au coordinateur de les retrouver.

### Rechercher les conversations antérieures {#context-search}

Lorsque CodeNomad fonctionne, les agents peuvent rechercher les conversations enregistrées du projet. Demandez-le explicitement lorsque les conclusions antérieures comptent ; une autre Mission n’hérite pas automatiquement de toute une conversation.

## Fermeture et redémarrages {#lifetime}

Fermer un projet ou toutes les fenêtres n’arrête pas les Missions : le serveur CodeNomad continue leurs tours et leur calendrier. Quand le serveur lui-même s’arrête, un agent déjà au travail finit son tour, puis les Missions reprennent au retour du serveur ; les exécutions planifiées manquées entre-temps ont lieu une seule fois. Ce que vous avez mis en pause ou arrêté le reste.

Si vous revenez à une version de CodeNomad antérieure aux missions dans le serveur, elles reviennent telles qu’elles étaient au moment de la mise à jour, normalement en pause : vérifiez-les, puis reprenez celles qui doivent continuer.

Une Mission ponctuelle en cours continue d’attribuer ses tâches et de transmettre leurs rapports même si aucune fenêtre CodeNomad n’a le projet ouvert. Les variables d’environnement et les réglages de permissions modifiés dans CodeNomad s’appliquent de nouveau à ces conversations dès que le projet est ouvert.

## Pause, arrêt et actions non confirmées {#controls-recovery}

⏸ **Pause** laisse les conversations actives terminer leurs étapes en cours. Les nouvelles étapes et les lancements programmés attendent que vous choisissiez ▶ **Reprendre**. **Interrompre maintenant** demande une interruption immédiate. Des effets d’outils peuvent se poursuivre après une interruption ; vérifiez les résultats partiels.

Après confirmation, ■ **Arrêter définitivement la mission** met fin à l’exécution en cours et fait passer la Mission à l’état **Arrêtée**. Pendant un passage programmé, cette action retire aussi les programmations actives et annule les prochains lancements.

Entre les passages, ■ **Arrêter définitivement la programmation** demande confirmation, puis supprime la programmation et conserve la Mission dans la liste.

Conservez la requête d’origine d’une action non confirmée : tant que la vue d’un programme natif ou l’éditeur est ouvert, CodeNomad la relit automatiquement jusqu’à ce qu’elle soit tranchée et ne relance de lui-même qu’une préparation partielle exactement enregistrée. Utilisez **Vérifier l’état** pour les commandes de Mission ponctuelle, et **Actualiser la carte de mission** pour une création ponctuelle ordinaire lorsqu’ils sont proposés ; ne créez pas de remplacement pour contourner l’incertitude.

Une Mission ponctuelle interrompue ou échouée peut proposer **Reprendre la mission interrompue**. Les tâches admissibles proposent la récupération d’un rapport manquant.

## Modifier, supprimer et nettoyer les conversations {#cleanup}

Le nettoyage des conversations de tâches est une option des Missions ponctuelles. Supprimer un programme natif conserve ses conversations.

Choisissez **Plus d'actions → Modifier la mission sélectionnée**. Le formulaire de création reprend le titre, l’objectif, les notes, la mission parente, le playbook, les agents, les modèles et les niveaux de réflexion. Vous pouvez ajouter, modifier ou retirer la programmation. Entre deux passages, **Démarrer automatiquement** active les prochains lancements. Le coordinateur conserve sa conversation. Cliquez sur **Enregistrer** pour mettre à jour la même mission.

Arrêtez le travail avant de le supprimer. **Supprimer la mission sélectionnée…** demande confirmation, puis retire une Mission ponctuelle ; **Ne plus demander** saute la question jusqu’à ce que vous réactiviez **Confirmer avant de supprimer une mission** dans **Paramètres → Général**. Supprimer un programme ferme d’abord ses futurs lancements.

Pour retirer aussi les conversations de tâches admissibles, activez **Supprimer une mission supprime aussi les conversations de ses tâches** dans **Paramètres → Missions**. Les conversations de coordinateurs, partagées ou réutilisées, et celles dont le propriétaire ne peut pas être établi sont conservées. **Nettoyage des conversations** affiche le nettoyage restant et les commandes de nouvelle tentative. Retirer une configuration enregistrée conserve la mission.
