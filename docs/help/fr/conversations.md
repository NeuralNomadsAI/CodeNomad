# Conversations

Une conversation sert à demander quelque chose à un agent et à suivre son travail. Elle appartient à un dossier et garde son agent, son modèle et son brouillon. L’application l’appelle aussi une session.

## Commencer ou reprendre une conversation {#navigate-conversations}

- Pour en commencer une, choisissez **Nouvelle session**. Elle démarre avec votre agent et vos permissions par défaut.
- Pour en reprendre une, sélectionnez-la sous **Sessions**. Si la liste est longue, utilisez **Rechercher des sessions…**. Quand vous revenez à une conversation, vous retrouvez le passage que vous lisiez.

Une conversation lancée dans ce dossier par une Mission ou depuis un autre appareil apparaît automatiquement dans la liste. Si elle manque, elle peut appartenir à un autre dossier ou à un autre worktree, ou être [archivée](#archive).

Si **Restaurer l’état précédent** est activé, l’application rouvre la conversation là où vous en étiez, sur ordinateur comme sur mobile. Si le message a disparu, vous retrouvez les derniers messages.

## Écrire et joindre {#drafts-attachments}

Écrivez dans le champ de message et appuyez sur Entrée pour envoyer. Maj+Entrée va à la ligne. Votre brouillon reste avec sa conversation quand vous en changez.

- **Fichiers et images de cet appareil** : collez-les, déposez-les sur le champ du message (dans un navigateur aussi), ou choisissez **Plus d’actions → Joindre un fichier…**. Jusqu’à 10 fichiers et 20 Mio au total.
- **Fichiers du projet** : tapez `@` et une partie du nom. Ajoutez `#10-25` pour ne joindre que ces lignes.
- **Un agent ou un skill** : tapez `@` et son nom.
- **Une partie d’un message** : sélectionnez le texte, faites un clic droit, puis choisissez **Ajouter en citation** ou **Ajouter en code**.

Vérifiez les pièces jointes au-dessus de votre texte avant d’envoyer. Si un fichier est refusé, un message dit pourquoi et les autres restent.

### Détails sur les brouillons et les fichiers {#draft-details}

- Les brouillons restent sur cet appareil. Si **Restaurer l’état précédent** est activé, leurs fichiers et leurs images reviennent aussi après un redémarrage de l’application ou un rechargement de l’onglet du navigateur.
- `@` trouve aussi les images, sons et vidéos déjà joints au brouillon, et insère un repère comme `[Image #1]` pour dire de laquelle vous parlez.
- Après `@fichier#10-25`, **Tab** complète seulement le nom, et **Maj+Entrée** insère le chemin sans le texte. Un fichier peut être lu jusqu’à 5 Mio.
- Cliquez sur **Agrandir l’image** pour la voir en grand. Les flèches affichent la suivante et **Échap** ferme.
- **Plus d’actions → Effacer le texte du prompt** vide le brouillon.

## Changer d’agent, de modèle ou de réflexion {#agent-model-thinking}

Utilisez les sélecteurs sous le champ de message, y compris dans un dossier sans conversation. Vous pouvez en changer à tout moment : avant votre premier message le choix s’applique à la nouvelle conversation, et dans une conversation existante il vaut dès votre prochain message tout en gardant son historique.

- **Agent** : sa façon de travailler. Plan et Build, par exemple, sont des agents.
- **Modèle** : seuls apparaissent ceux que vous avez gardés visibles dans [Fournisseurs](providers.md#models).
- **Réflexion** : le temps que le modèle passe à raisonner, quand il laisse le choix. Les nouveaux sous-agents reprennent ce niveau, sauf s’ils ont leur propre modèle.

## Écrire pendant que l’agent travaille {#follow-ups}

Inutile d’attendre. Un message envoyé pendant le travail s’affiche avec la mention **Injection en cours** : l’agent en tient compte en cours de route.

Pour qu’il soit traité après le travail en cours, choisissez **Plus d’actions → Mettre le message en file d’attente**, ou appuyez sur Alt+Entrée (Cmd+Maj+Retour sur macOS). Pour que ce soit toujours le cas, activez **Mettre les prompts envoyés en file d’attente** dans **Paramètres → Général** ; le même raccourci sert alors à injecter le message dans le travail en cours.

Tant qu’un message attend, vous pouvez le copier, le modifier, le retirer ou le faire passer d’un mode à l’autre.

Pour arrêter l’agent, appuyez deux fois sur Échap ou choisissez **Arrêter la session**. Ce qu’il a déjà fait reste fait. Si un message affiche encore **Injection en cours**, l’agent le traite ensuite.

## Annuler, rétablir ou bifurquer {#fork-errors}

- **Annuler** revient avant l’un de vos messages. Choisissez **Annuler les changements jusqu’ici (supprime les messages)** sur ce message, ou tapez `/undo` pour le dernier. Son texte revient dans le champ de message pour que vous puissiez le corriger.
- **Rétablir** remet ce que vous avez annulé, tant que vous n’avez pas envoyé de nouveau message : choisissez **Rétablir le dernier message** ou tapez `/redo`. Les fichiers reviennent aussi à leur état d’avant l’annulation : ce que vous y avez changé depuis est perdu.
- **Bifurquer** ouvre une nouvelle conversation à partir du point choisi, sans toucher à l’originale. Choisissez **Bifurquer après ce message**.

**Annuler remet aussi les fichiers.** Tout fichier modifié pendant que l’agent travaillait après ce message, quel que soit l’auteur de la modification, revient à son état d’avant. Ce que vous, ou une autre conversation, y avez changé depuis est perdu aussi. Pour revenir en arrière sans toucher aux fichiers, bifurquez.

Il faut pour cela un dépôt Git. Dans un dossier sans Git, les fichiers restent tels quels. Ceux que Git ignore et les nouveaux fichiers de plus de 2 Mio aussi.

Bifurquer copie la conversation, pas les fichiers : les deux conversations travaillent dans le même dossier. Pour séparer leurs fichiers, utilisez un [worktree](projects.md#select-create-worktree).

## Quand une réponse échoue ou s’arrête {#failed-reply}

- **Nouvelle tentative**, avec un compte à rebours : OpenCode réessaie tout seul. Attendez, ou arrêtez la session.
- **Échec de l’envoi** : votre texte est toujours dans le champ de message. Lisez l’erreur, puis renvoyez.
- **Reconnexion** : CodeNomad rattrape son retard. Rien n’est envoyé deux fois.
- **Garder en brouillon** : CodeNomad n’a pas pu confirmer l’arrivée de votre message. Choisissez ce bouton pour vérifier. Vous pourrez renvoyer le message une fois que CodeNomad aura confirmé qu’OpenCode ne l’a jamais reçu.

Un agent qui a échoué peut avoir déjà modifié des fichiers. Regardez dans [Fichiers](files.md) avant de redemander.

## Utiliser les commandes {#commands-shell}

Tapez `/` pour voir les commandes disponibles :

- `/compact` : résume la conversation pour libérer du contexte. Les messages précédents restent lisibles.
- `/undo` et `/redo` : reviennent en arrière, puis en avant.
- `/btw` : [pose une question à part](#side-question).
- `/goal` et `/automation` : [continuent jusqu’au résultat](#goal), ou [se lancent plus tard](#automations), si votre OpenCode les propose.
- Vos propres [commandes](integrations.md).

### Lancer vous-même une commande shell {#shell-mode}

Tapez `!` dans le champ de message vide, puis votre commande. Elle s’exécute aussitôt dans le dossier de la conversation, et son résultat s’y ajoute. Appuyez sur Échap pour sortir sans rien lancer.

### Poser une question à part avec /btw {#side-question}

Envoyez `/btw` et votre question pendant que l’agent travaille. La réponse s’ouvre dans sa propre fenêtre et n’entre pas dans la conversation. Le modèle répond à partir de la conversation, mais ne peut ni utiliser d’outils ni modifier de fichiers. Copiez ce que vous voulez garder : la fenêtre se vide quand vous passez à une autre conversation.

## Travailler jusqu’à un objectif {#goal}

Envoyez `/goal` et le résultat voulu, par exemple `/goal Tous les tests passent`. L’agent continue, tour après tour, jusqu’à ce qu’OpenCode juge l’objectif atteint.

**Statut** montre l’objectif, son avancement et les boutons pour le mettre en pause, le reprendre ou l’effacer. OpenCode le met aussi en pause quand vous arrêtez la session, quand une exécution échoue ou n’avance plus, quand le nombre maximal de tours est atteint, ou quand OpenCode redémarre. Reprenez-le pour continuer.

Pour un travail plus long partagé entre plusieurs agents, utilisez une [Mission](missions.md).

## Lancer quelque chose plus tard ou régulièrement {#automations}

Demandez-le à l’agent, ou utilisez `/automation`, par exemple pour vérifier une compilation toutes les heures. Le résultat arrive dans cette conversation.

**Statut** liste les automatisations de la conversation. Vous pouvez y lancer l’une d’elles tout de suite, la mettre en pause, la modifier ou la supprimer. Celles qui lancent une commande ou attendent un événement se modifient en passant par l’agent.

Une automatisation appartient à une seule conversation. Pour un travail régulier qui demande un plan et plusieurs agents, utilisez une [Mission planifiée](missions.md#daily-schedules).

## Voir ce qui tourne en arrière-plan {#background-jobs}

Ouvrez **Statut** dans le panneau de droite :

- **Tâches en arrière-plan** : les sous-agents, images et vidéos en cours pour cette conversation. Sélectionnez une tâche pour ses détails, ou choisissez **Arrêter**.
- **Shells en arrière-plan** : les commandes qui tournent encore dans ce dossier, comme un serveur de développement. Cliquez sur l’une d’elles pour lire sa sortie. **Arrêter et supprimer** y met fin.

Pour libérer un agent bloqué par une longue commande, appuyez sur Ctrl+B (Cmd+B sur macOS) : la commande continue en arrière-plan.

## Ouvrir les fichiers cités par un agent {#open-files-from-replies}

Cliquez sur un fichier dans une réponse pour le lire dans CodeNomad. Les fichiers hors du projet sont en lecture seule. Sur ordinateur, les dossiers locaux et les fichiers que CodeNomad ne sait pas afficher s’ouvrent avec le système.

[L’ouverture externe](browser-sidecars.md#links) utilise le fichier original s’il est local. Pour un fichier distant, seule cette action crée une copie : dans **Téléchargements/CodeNomad** sur ordinateur, via le menu de partage sur téléphone ou, dans un navigateur, avec **Télécharger une copie** dans le menu du lien. Modifier la copie laisse l’original intact.

## Organiser ses conversations {#organize}

### Lire la liste {#session-list}

Un agent peut confier une partie de son travail à un sous-agent, qui reçoit sa propre conversation, rangée sous la première. Cliquez sur le chevron pour afficher ou masquer ces sous-sessions.

- Les conversations marquées **En cours**, et celles en cours de compactage, sont occupées.
- Une conversation qui attend votre réponse passe en tête de liste.
- **Inactif** : l’agent a terminé depuis votre dernier passage. Ouvrir la conversation efface le badge.
- **Interrompu** : le travail s’est arrêté avant la fin. Cliquez sur le badge pour l’effacer.

Pour effacer plusieurs badges, glissez dessus avec la souris, ou faites un clic droit sur un chevron et choisissez **Marquer comme lu**.

Vous pouvez filtrer par worktree ou par **Sessions principales** et **Sous-sessions**, et trier par **Activité**, **Création**, **Nom** ou **Worktree**. Le tri choisi reste actif une fois la barre de filtre fermée. Dans les résultats de recherche, glissez sur les cases pour sélectionner plusieurs conversations. **Retour** et **Avancer** vous ramènent à celles que vous avez visitées.

Les sous-sessions s’affichent dans la liste quand elles se mettent au travail. Pour les garder repliées, désactivez **Déplier automatiquement les sous-sessions** dans **Paramètres → Général**.

### Favoris {#favorites}

Survolez une conversation et choisissez l’étoile. Les favoris passent en tête de liste, et le nettoyage les garde.

### Archiver {#archive}

Choisissez **Archiver la session** pour retirer une conversation de la liste sans rien supprimer. Pour la retrouver, ouvrez **Rechercher des sessions…**, choisissez **Sessions archivées**, puis **Restaurer la session**.

### Exporter {#export-conversation}

Ouvrez la palette de commandes et choisissez **Exporter la conversation (JSON)**. **Masquer une partie des données sensibles** est activé : l’option masque beaucoup, mais pas tout. Relisez le fichier avant de le partager. Une réponse encore en cours n’y figure pas.

### Importer {#import-conversation}

Choisissez **Importer une conversation…** dans la palette de commandes, puis le fichier exporté. Elle s’ouvre dans le projet actuel avec vos permissions, votre agent et votre modèle. Les fichiers sont limités à 32 Mio dans les deux sens.

## Ce que montrent les messages {#message-display}

Les réponses affichent du texte mis en forme, du code, des diffs, des images et des formules. La réflexion et les outils indiquent leur durée. Pour voir plus ou moins de détails, utilisez **Contenu des messages** : il masque, il ne supprime jamais. Son préréglage **Tout** ajoute les tokens et le coût de chaque réponse.

Sélectionnez une ligne de réflexion ou d’outil pour la déplier ; les réflexions groupées affichent la durée totale et le nombre d’étapes. Sur ordinateur, survoler ou donner le focus à une ligne d’outil remplace son statut et sa durée par ses boutons d’action (un outil en cours garde son action de mise en arrière-plan visible). Sur écran tactile, étroit ou lorsqu’un panneau flotte, appuyez sur **⋯** en fin de ligne pour accéder aux actions tout en gardant le statut et la durée visibles. Sur écran compact, les lignes terminées ou en cours affichent seulement leur icône et leur durée ; les erreurs et les attentes gardent leur libellé.

### Diagrammes {#mermaid}

Les agents peuvent dessiner des diagrammes avec Mermaid. Choisissez **Afficher la source** pour lire le texte d’un diagramme. Le dessin se fait sur votre appareil. Les très grands diagrammes, et les types architecture, kanban et packet, montrent seulement leur source.
