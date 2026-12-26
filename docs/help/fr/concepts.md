# Qu’est-ce que CodeNomad ?

CodeNomad est une application pour faire travailler des agents de code : vous les voyez tous, de tous vos projets, sur votre ordinateur ou depuis votre téléphone. [OpenCode](https://opencode.ai/v2/docs/) fait tourner les agents et CodeNomad vous donne l’endroit où travailler avec eux.

## CodeNomad et OpenCode {#codenomad-and-opencode}

| | Son rôle |
| --- | --- |
| **OpenCode** | Fait tourner les agents : il parle au modèle, lit et modifie des fichiers, lance des commandes, conserve les conversations et les connexions aux fournisseurs. |
| **Serveur CodeNomad** | Relie l’application à OpenCode. Il exécute aussi les Missions, ouvre l’accès depuis votre téléphone et relie vos applications de discussion. L’application de bureau l’inclut. |
| **Application CodeNomad** | Ce que vous voyez, sur ordinateur, dans un navigateur ou sur un téléphone. |

Comme OpenCode conserve les conversations, vous retrouvez les mêmes dans CodeNomad et dans votre terminal. Les fichiers de vos projets restent sur l’ordinateur qui exécute le serveur CodeNomad. Le fournisseur de modèles que vous choisissez reçoit ce que l’agent lui envoie, comme avec OpenCode seul. Une application de discussion ou un fournisseur vocal que vous connectez reçoit ce qui passe par lui.

## Quatre mots à connaître {#four-words}

{{concept-map}}

### Projet {#project}

Un dossier que vous avez ouvert dans un onglet de CodeNomad. Vous pouvez en garder plusieurs ouverts, même d’autres ordinateurs. Voir [Projets](projects.md).

### Conversation {#conversation}

Là où vous demandez quelque chose à un agent et suivez son travail. Elle a son agent, son modèle et son brouillon, et travaille dans un seul dossier. L’application l’appelle aussi une session. Quand l’agent confie une partie du travail à un autre agent, celui-ci reçoit une sous-session, affichée sous la conversation. Voir [Conversations](conversations.md).

### Worktree {#worktree}

Une seconde copie des fichiers d’un dépôt Git, dans son propre dossier et sur sa propre branche. Donnez un worktree à chaque conversation et deux agents peuvent modifier le même projet sans se gêner. Vous relisez et fusionnez ensuite comme d’habitude. Voir [Donner à chaque conversation son worktree](projects.md#select-create-worktree).

### Mission {#mission}

Un objectif qui demande plus d’un agent. Un coordinateur le découpe en tâches, les distribue et vous rend compte. Une Mission peut démarrer tout de suite, à heures fixes ou quand quelque chose change. Voir [Missions](missions.md).

## De quoi ai-je besoin ? {#choose}

| Vous voulez | Utilisez |
| --- | --- |
| Poser une question ou changer une chose | Une conversation |
| Mener deux tâches à la fois dans le même dépôt | Deux conversations, chacune dans son worktree |
| Confier un objectif et revenir quand le résultat est prêt | Une Mission |
| N’être sollicité que quand c’est nécessaire | [Le Fil direct](direct.md), ou [votre téléphone](remote-control.md) |

Prêt ? [Obtenez votre première réponse](index.md#read-this-first).
