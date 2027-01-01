# Missions

Une Mission sert au travail trop grand pour une seule conversation. Vous donnez un objectif, un agent coordinateur le découpe en tâches pour d’autres agents, et il rend compte quand le travail est fait.

Par exemple, une Mission « Ajouter le mode hors ligne » a mené dix tâches, dont quatre en parallèle. Elle a demandé une permission, pour lancer `npm run preview`, et a ajouté une tâche de correction quand la revue a trouvé un bug.

## Créer une Mission {#create}

1. Dans le panneau droit, ouvrez **Missions** et choisissez **Créer une mission**.
2. Dans **Objectif**, écrivez le résultat voulu et la façon de le vérifier.
3. Activez **Démarrer automatiquement**, puis choisissez **Créer**.

Tout le reste a une valeur par défaut. Vous pouvez aussi [régler des options](#mission-instructions) ou [la programmer](#daily-schedules).

Vous pouvez aussi demander à un agent, dans n’importe quelle conversation du projet, de créer une Mission. Elle démarre aussitôt, sauf si elle a un horaire : demandez à l’agent de ne pas la démarrer si vous voulez la vérifier d’abord. Elle reçoit sa propre conversation, ou utilise celle en cours si vous le demandez. Les agents peuvent aussi lister, modifier, mettre en pause, reprendre, arrêter et supprimer les Missions du projet.

## La démarrer {#automatic-start}

Si **Démarrer automatiquement** est désactivé, ce qui est le cas par défaut, la Mission attend avec l’état **Préparée**. Vérifiez-la, sélectionnez-la et choisissez **Démarrer**.

Si CodeNomad ne peut pas confirmer une création, choisissez **Vérifier l’état** avant de réessayer.

## La suivre {#tracking}

La liste montre les Missions les plus récentes d’abord ; utilisez **Filtrer les missions** pour en trouver une. Cliquez sur une Mission pour voir ses tâches. Une fois sélectionnée :

- **Résumé** montre ce qui a été accompli, les obstacles et le rapport final du coordinateur.
- **Vue nodale**, en haut du résumé, affiche la Mission, les tâches, les boucles et les sous-Missions dans un graphe zoomable et déplaçable (glisser, **Zoom par zone** avec Maj+glisser, **Recadrer**). L’en-tête permet de **Copier Mermaid** ou d’**Exporter SVG**. Les boucles à plusieurs tours passent de **Repliée** à **Dépliée** ; les sous-Missions se déplient sur place ou s’ouvrent avec fil d’Ariane. Cliquez sur un nœud pour lire état, verdict, profil et message d’assignation exact dans le tiroir latéral ou inférieur, modifier une étape à venir (titre, consigne et rôle), répondre aux demandes en attente (**Répondre**), débloquer et reprendre avec un message, relancer une étape terminée ou en échec, ou envoyer une consigne au coordinateur ; Entrée ou double-clic ouvre la page complète de la tâche.
- **Ouvrir la conversation** montre le coordinateur. Vous pouvez lui écrire à cet endroit.
- Pour une tâche, choisissez **Ouvrir la conversation de la tâche**.

Dans la vue nodale, une tâche en cours affiche « Assignée ». « À venir » peut démarrer, « En attente » dépend d’une autre tâche et « Retirée » a été enlevée du plan.

Si la liste ne se charge pas, choisissez **Réessayer**.

## Lui répondre {#questions}

Une Mission ne vous pose pas de questions en cours de route, sauf si son **Objectif** ou ses **Notes** le demandent. Le coordinateur décide, puis vous signale les choix importants à la fin.

Ses agents peuvent quand même avoir besoin d’une [permission](permissions.md). Sélectionnez la Mission ou la tâche qui attend pour ouvrir la demande, puis répondez-y.

Avec le **Mode sans surveillance** (dans l’éditeur de Mission ou de programmation), une permission ou un formulaire en cours met la Mission en attente de réponse sans interrompre ses agents et la reprend dès que vous répondez (sauf pause manuelle). Quand il ne reste que des tâches bloquées, elle attend votre décision dans le tiroir via **Débloquer et reprendre**.

Une tâche de décision indique si c’est vous ou le coordinateur qui avez décidé. Sélectionnez-la pour lire le résultat et les éléments à l’appui.

## La mettre en pause ou l’arrêter {#controls-recovery}

Utilisez les boutons au-dessus de la liste :

- **Pause** laisse finir le travail en cours et ne lance rien de nouveau. Choisissez **Reprendre** pour continuer.
- **Interrompre maintenant**, sous **Plus d’actions**, arrête aussitôt les conversations en cours. Vérifiez ce qu’elles ont laissé à moitié fait.
- **Arrêter définitivement la mission** met fin à la Mission après votre confirmation. Une Mission programmée arrêtée pendant une exécution ne se relance pas.
- **Arrêter définitivement la programmation**, entre deux exécutions, met fin à la programmation. La Mission reste dans la liste.

Mettre en pause ou arrêter une Mission met aussi en pause ou arrête les sous-missions qu’elle a lancées.

Si une action n’est pas confirmée, choisissez **Vérifier l’état** au lieu de créer une remplaçante. Une Mission qui a échoué peut proposer **Reprendre la mission interrompue**.

## Régler les options {#mission-instructions}

- **Titre** : facultatif, 60 caractères au plus. Sans titre, la liste montre la première phrase de l’objectif.
- **Notes** : le contexte pour le coordinateur. Une limite que toutes les tâches doivent respecter se met dans l’**Objectif**.
- **Mission parente** : fait de celle-ci une [sous-mission](playbooks.md#sub-missions).

Pour modifier une Mission plus tard, choisissez **Plus d’actions → Modifier la mission sélectionnée**, puis **Enregistrer**.

### Choisir un scénario {#playbooks}

**Scénario** est la manière de travailler du coordinateur : **Mission flexible** par défaut, **Débogage**, **Exploration**, **Livraison produit** ou **Comparer deux modèles**. Voir [Scénarios](playbooks.md).

Les tâches reçoivent la consigne de ne pas faire de commit ni de push, de ne pas ouvrir de pull request et de ne pas modifier de tickets, sauf si l’**Objectif** le demande. C’est une consigne, pas un verrou : ce sont les [permissions](permissions.md) qui décident de ce que les agents peuvent faire.

### Choisir les agents et les modèles {#agents-models}

Ouvrez **Agents et modèles** pour régler l’**Agent**, le **Modèle** et le niveau de **Réflexion** de chaque rôle. Son en-tête affiche la sélection active et, en édition, `actuel → suivant` dès que l’enregistrement la met à jour.

- Réglez vos valeurs par défaut dans **Paramètres → Missions**, pour **Global** ou pour un scénario. Les champs sur **Hériter** suivent le scénario puis **Global** ; cliquez sur **Figer les choix** pour copier les valeurs résolues dans cette Mission.
- Enregistrer une Mission éditée met à jour les prochaines tâches et, si le coordinateur utilise sa propre conversation dédiée, cette conversation au repos. Une conversation partagée garde sa sélection.
- **Comparer deux modèles** demande deux modèles différents, et **Modèle A** et **Modèle B** ne reprennent pas le modèle global. Le juge à l’aveugle utilise le modèle du coordinateur, sauf si vous en choisissez un autre.

### Enregistrer une configuration {#saved-briefs}

**Enregistrer la configuration** garde l’objectif, les notes, le scénario, les agents et **Démarrer automatiquement**, pas l’horaire. **Choisir une configuration** remplit le formulaire avec l’une d’elles.

Pour en mettre une à jour, enregistrez sous le même nom et choisissez **Remplacer**. Supprimez-les dans **Paramètres → Missions**.

### Limiter la profondeur des sous-agents {#profiles}

Dans **Paramètres → Missions**, **Profondeur des sous-agents** règle le nombre de niveaux de sous-agents que les agents peuvent lancer. Cela s’applique à toutes les conversations OpenCode du projet, pas seulement aux Missions.

Choisissez **Hériter** ou un nombre jusqu’à 10. Le choix est enregistré aussitôt et les conversations en cours ne changent pas. Un nombre permet aussi aux sous-agents General de lancer les leurs jusqu’à cette profondeur, même là où un autre fichier de configuration l’interdit. Le bouton d’information montre la profondeur en vigueur et les fichiers concernés.

## La programmer {#daily-schedules}

Une Mission peut se relancer encore et encore, ou quand quelque chose change dans un projet.

1. Dans le formulaire, choisissez **Horaire** sous **Lancer quand**. Au départ, il est réglé sur tous les jours à 09:00.
2. Modifiez l’horaire, activez **Démarrer automatiquement**, puis choisissez **Créer**.

Si **Démarrer automatiquement** est activé, la Mission attend sa première date. S’il est désactivé, elle est créée en pause.

Elle reste une seule ligne dans la liste et garde une seule conversation de coordinateur. Sélectionnez-la pour voir le prochain lancement, **Exécutions passées** (les 20 dernières, avec la raison d’un échec), **Pause**, **Reprendre** et **Modifier la mission sélectionnée**.

L’ordinateur et le serveur CodeNomad doivent être en marche. Voir [ce qui continue de tourner](#lifetime).

### Choisir quand elle se lance {#native-scheduling}

Les choix sont **Tous les jours**, **Toutes les N heures**, **Toutes les N minutes**, **Certains jours de la semaine**, **Un jour de chaque mois**, **Une fois, à une date** et **Avancé (cron)**.

- Vérifiez **Fuseau enregistré (IANA)** : il est d’abord réglé sur votre fuseau local.
- **Un jour de chaque mois** saute les mois qui n’ont pas ce jour.
- **Une fois, à une date** ne peut pas être combiné avec un événement.
- **Ajouter un critère** ajoute un autre horaire ou un événement.

### La lancer sur un événement {#scheduling-conditions}

Dans le type d’un critère, choisissez un événement :

- **Modification de fichiers explicites** : des fichiers du projet, un chemin par ligne, jusqu’à 128.
- **Nouveaux commits sur une branche locale** ou **Nouveaux commits sur une branche distante**.
- **Activité du dépôt** : une pull request (merge request) nouvelle ou fusionnée, ou un nouveau ticket, sur GitHub, GitLab ou Gitea.
- **Nouvelle pull request GitHub**, **Nouvelle issue GitHub**, **Nouvelle notification GitHub** ou **Nouvelle alerte Dependabot**.

Les événements seuls sont vérifiés toutes les 15 minutes. Un événement placé après un horaire en est la condition (« si ») : à chaque date, la Mission ne se lance que si quelque chose a changé. Les critères de même nature sont reliés par « ou ».

La première vérification ne fait que noter la situation : les changements antérieurs ne lancent rien.

Pour lire une forge, CodeNomad utilise `gh`, `glab` ou `tea` sur l’ordinateur qui exécute le serveur. Les dépôts publics de github.com, gitlab.com, codeberg.org et gitea.com peuvent être lus sans eux. Les notifications GitHub et les alertes Dependabot demandent un `gh` connecté qui y a accès.

### Exécutions, attente et limites {#scheduling-limits}

Sous **Session du coordinateur**, **Nouvelle session** donne à la Mission sa propre conversation. **Session existante** en utilise une du projet, qui garde son historique, son modèle et ses permissions. Les Missions qui partagent une conversation passent à tour de rôle.

- Les exécutions ne se chevauchent jamais. Un lancement prévu pendant que la Mission travaille ou est en pause attend la fin de cette exécution.
- Les lancements manqués pendant que le serveur était arrêté ont lieu une fois. Les dates passées pendant que vous l’aviez mise en pause sont sautées, sauf pour un lancement unique.
- Chaque lancement replanifie le travail et garde les tâches restées inachevées.

Un horaire que le formulaire ne peut pas montrer apparaît comme **Politique de lancement enregistrée** et reste tel quel jusqu’à ce que vous le remplaciez.

## Comprendre les repères {#status-colours}

La ligne d’une Mission dit où elle en est : « En cours », « En pause », « Préparée », « En attente programmée », « Interrompue », « Terminée », « Échouée » ou « Arrêtée ». Une Mission programmée a une icône de répétition.

Pour effacer le repère d’une tâche terminée, sélectionnez-la ou choisissez **Marquer comme lu**.

## Lire les rapports {#briefings}

**Résumé** liste les réalisations notées, les obstacles signalés et le rapport final. Une Mission programmée ajoute **Exécutions passées**.

## Quand une Mission se met en pause d’elle-même {#coordinator-goal}

Le nombre de tours n’est pas limité. CodeNomad met une Mission en pause quand vous interrompez son coordinateur, ou après cinq tours sans progrès. Après un tour en échec, il réessaie 1, 4, 16 et 64 minutes plus tard, puis met la Mission en pause. Choisissez **Reprendre** pour continuer.

## Lui donner le contexte antérieur {#context-flow}

Une nouvelle Mission ne connaît pas vos autres conversations. Mettez ce qui compte dans **Objectif** ou **Notes**.

### Demander aux agents de chercher dans les anciennes conversations {#context-search}

Tant que CodeNomad tourne, les agents peuvent chercher dans les conversations enregistrées du projet. Demandez-le quand des conclusions antérieures comptent.

## Ce qui continue de tourner {#lifetime}

Les Missions continuent quand vous fermez un projet ou toutes les fenêtres, tant que l’ordinateur reste allumé. **Paramètres → Général → Garder l’ordinateur éveillé tant que CodeNomad tourne** l’empêche aussi de se mettre en veille entre deux exécutions programmées.

Quand le serveur CodeNomad s’arrête, un agent déjà au travail finit son tour. La Mission continue quand le serveur revient, et ce que vous aviez mis en pause ou arrêté le reste. Pour revenir à une version antérieure, voir [Mises à jour](updates.md).

## Supprimer une Mission {#cleanup}

Sélectionnez-la et choisissez **Supprimer la mission sélectionnée…**, puis confirmez. Cela arrête son travail et retire aussi ses sous-missions. **Ne plus demander** saute la question jusqu’à ce que vous réactiviez **Confirmer avant de supprimer une mission** dans **Paramètres → Général**.

Ses conversations sont conservées. Pour supprimer celles que CodeNomad a créées pour elle, sous-sessions comprises, activez **Supprimer une mission supprime aussi les conversations de ses tâches** dans **Paramètres → Missions**. Une conversation que vous avez choisie vous-même, ou qu’une autre Mission inachevée utilise, est conservée.

## Afficher ou masquer les Missions {#activation}

Dans **Personnaliser le panneau droit**, désactivez **Missions** et confirmez. Cela désactive les Missions sur le serveur : rien n’est lancé et les agents perdent les outils de Mission. Rien n’est supprimé. Réactivez-les pour reprendre là où vous en étiez.
