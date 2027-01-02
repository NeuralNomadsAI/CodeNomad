# Projets et worktrees

- Un projet est un dossier que vous avez ouvert dans un onglet de CodeNomad. Ses conversations lisent et modifient les fichiers de ce dossier.
- Un worktree est une seconde copie des fichiers d’un dépôt Git, dans son propre dossier et sur sa propre branche. Des conversations dans des worktrees différents peuvent travailler en même temps sans toucher aux fichiers les unes des autres.

## Ouvrir un projet {#open-project}

Dans un onglet vide, au choix :

- Sous **Parcourir**, choisissez l’ordinateur, prenez un dossier et choisissez **Ouvrir**.
- Choisissez un projet sous **Onglets récents**.
- Choisissez **Cloner un dépôt** pour en copier un depuis une adresse Git.
- Choisissez **Onglet temporaire** pour [essayer quelque chose sans dossier](#temporary-workspaces).

Pour obtenir un onglet vide, choisissez **+** ou appuyez sur Ctrl+N (Cmd+N sur macOS).

Quand vous choisissez un serveur sous **Parcourir**, vous voyez ses dossiers, pas ceux de votre appareil. Voir [Ouvrir un projet distant dans un onglet](remote-access.md#remote-project-tabs). **Cloner un dépôt** et **Onglet temporaire** agissent alors aussi sur ce serveur.

### Retrouver une conversation déplacée {#moved-conversation}

Si un agent déplace la conversation vers un projet déjà ouvert ou l’un de ses worktrees, choisissez **Ouvrir la conversation** pour la reprendre dans l’onglet de ce projet. Si vous voyez **Parcourir les dossiers**, ouvrez le dossier de destination lui-même, puis sélectionnez la conversation. Votre brouillon et ses pièces jointes restent dans l’onglet d’origine.

### Cloner un dépôt {#clone-repository}

Saisissez l’**URL du dépôt**, vérifiez le **Dossier de destination** que CodeNomad propose, puis choisissez **Cloner**.

L’option **Supprimer d’abord le dossier de destination s’il existe déjà.** efface tout ce que contient ce dossier. Laissez l’option désactivée si vous n’êtes pas sûr.

### Détails sur les onglets récents {#recent-details}

- **Rechercher dans les onglets récents** filtre par nom ou par chemin. La liste garde les 200 derniers.
- **Onglets récents** met à jour la date d’un projet quand vous l’ouvrez, créez ou ouvrez une conversation, ou envoyez un message.
- Pour un projet déjà ouvert, cliquez sur sa ligne pour ouvrir un second onglet, ou choisissez **Ouvrir** pour aller au premier.
- **Ouvert ailleurs** signifie que le projet est aussi ouvert hors de cette fenêtre.
- **Actions du projet** propose **Renommer l’espace de travail** et **Retirer des récents**. Le retrait ne supprime aucun fichier ni aucune conversation.

## Utiliser le lanceur de nouvel onglet {#new-instance-launcher}

Pour ouvrir un projet récent ou un SideCar sans quitter votre onglet, faites un clic droit ou un appui long sur **+**, ou cliquez sur la petite flèche dans son coin. Au clavier, placez le focus sur **+** et appuyez sur Alt+Flèche bas. Tapez pour filtrer, utilisez les flèches, puis Entrée. Échap ferme le lanceur. Dans un onglet d'un serveur enregistré, il affiche les projets et les SideCars de ce serveur et les y ouvre.

## Donner à chaque conversation son worktree {#select-create-worktree}

Faites-le avant de laisser deux agents modifier le même dépôt.

1. Choisissez **Nouvelle session**.
2. Près du champ de message, ouvrez le sélecteur de worktree. **Espace de travail** est votre dossier d’origine.
3. Choisissez **+ Créer un worktree**, saisissez un **Nom**, puis **Créer et utiliser le worktree**.
4. Envoyez votre demande. Recommencez pour chaque tâche menée en parallèle.

Pour utiliser un worktree existant, choisissez-le dans la même liste.

### Détails et limites {#worktree-details}

- Le nom est aussi celui de la branche. Une nouvelle branche part du dernier commit du worktree actuel de la conversation : le dépôt doit donc avoir au moins un commit. Une branche existante est utilisée telle quelle, sauf si elle est déjà extraite ailleurs.
- Les changements non validés restent où ils sont ; le nouveau worktree ne les reçoit pas.
- Les nouveaux worktrees vont dans `.codenomad/worktrees` à l’intérieur du dépôt.
- Une conversation se déplace avec ses sous-sessions, et seulement quand aucune d’elles ne travaille.
- Si votre projet est un dossier à l’intérieur d’un dépôt, Git doit suivre ce dossier avant que vous puissiez créer un worktree.
- **Worktree à consulter** dans [Fichiers](files.md#browse-workspace) change seulement ce que vous lisez, pas l’endroit où travaille une conversation.

## Supprimer un worktree {#remove-worktree}

1. Dans le sélecteur de worktree, choisissez **Supprimer le worktree** sur sa ligne.
2. Laissez **Forcer la suppression (jeter les modifications locales)** désactivé, sauf si vous acceptez de les perdre.
3. Confirmez.

Le dossier est supprimé, y compris les fichiers que Git ignore comme `.env`, et on ne peut pas revenir en arrière. Ses conversations reviennent dans **Espace de travail**.

La suppression est refusée tant que le worktree a des changements non validés (sauf suppression forcée), a une conversation au travail ou un terminal en marche, ou est ouvert dans un autre onglet. Si un programme utilise encore le dossier, fermez les éditeurs, les terminaux et les outils qui surveillent les fichiers, puis réessayez. **Copier l’erreur expurgée** copie l’erreur pour la partager ; relisez-la d’abord.

## Fermer un onglet de projet {#close-stop}

Choisissez le bouton de fermeture de l’onglet, ou appuyez sur Ctrl+W (Cmd+W sur macOS). Vos conversations continuent et vos fichiers restent. Rouvrez le dossier pour les retrouver. Pour arrêter un agent, utilisez **Arrêter la session** dans sa conversation.

Le texte et les pièces jointes non envoyés reviennent quand vous rouvrez le dossier dans la même fenêtre, pour les 16 derniers projets fermés.

## Restaurer des onglets distants {#restore-remote-tabs}

Si **Restaurer l’état précédent** est activé, les onglets d’autres serveurs reviennent avec vos brouillons.

- Si un serveur ne répond pas, son onglet attend. Choisissez **Réessayer** quand il est de retour.
- Si l’appairage a expiré, collez un nouveau lien dans **Nouveau lien d’appairage**, puis choisissez **Se connecter**.
- **Serveur introuvable** signifie que le serveur enregistré n’existe plus.

Avant de renvoyer quelque chose, regardez la conversation : le premier envoi est peut-être arrivé.

## Onglets temporaires {#temporary-workspaces}

Choisissez **Onglet temporaire** pour travailler dans un dossier vide que CodeNomad crée, sans Git. Quand vous le fermez, choisissez :

| Choix | Ce qui se passe |
| --- | --- |
| **Garder** | Le dossier et les conversations restent, et le projet rejoint les **Onglets récents**. |
| **Jeter** | Ses conversations, ses fichiers et ses brouillons sont supprimés. On ne peut pas revenir en arrière. |
| **Annuler** | L’onglet reste ouvert. |

Un onglet temporaire que vous n’avez jamais utilisé est jeté sans rien demander. **Garder comme projet**, dans le menu de l’onglet, le conserve à tout moment. **Jeter** est refusé tant qu’une conversation travaille ou que le dossier est ouvert ailleurs.

## Initialiser Git ou travailler sans {#initialize-git}

Sans Git, ou dans un dossier qui n’est pas un dépôt, vous pouvez quand même parler aux agents, et lire et modifier des fichiers. Les worktrees, les changements et les commits exigent à la fois Git et un dépôt : voir [Initialiser Git](files.md#initialize-git).
