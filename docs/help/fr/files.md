# Fichiers et Git

Lisez et modifiez les fichiers de votre projet, vérifiez ce que les agents ont changé et validez-le dans Git. Ouvrez **Fichiers** dans le panneau droit : **Espace de travail** montre les fichiers, **Changements** ce qui n’est pas encore validé, **Commits** l’historique.

## Parcourir les fichiers {#browse-workspace}

1. Choisissez **Espace de travail** et ouvrez des dossiers.
2. Choisissez le bouton en forme d’œil d’un fichier pour le lire à côté de la conversation. Choisissez-le de nouveau pour fermer.

Pour lire un autre worktree, sélectionnez-le sous **Worktree à consulter**. La conversation reste où elle est.

Les fichiers et les dossiers ont des actions comme **Copier le chemin**. Dans l’application de bureau, pour un projet de cet ordinateur, vous pouvez aussi les ouvrir avec votre système.

Pour un fichier distant, choisissez **Ouvrir une copie**. Sur ordinateur, la copie va dans **Téléchargements/CodeNomad**. Sur téléphone, le menu de partage s’ouvre. Dans un navigateur, choisissez **Télécharger une copie**. Vos modifications sur la copie laissent l’original intact.

### Détails sur la liste des fichiers {#file-list-details}

- Les changements faits sur le disque apparaissent d’eux-mêmes dans les dossiers ouverts, au plus toutes les cinq secondes. **Actualiser** vérifie tout de suite.
- Les fichiers ignorés par Git sont affichés. Pour les masquer, activez **Paramètres → Avancé → Respecter les fichiers .gitignore**.

## Rechercher du texte dans les fichiers {#search-file-contents}

Dans **Espace de travail**, tapez dans **Rechercher dans les fichiers…** et appuyez sur Entrée. Choisissez un résultat pour ouvrir le fichier à cette ligne. **Retour aux fichiers** garde vos résultats ; **Afficher les résultats** les fait revenir.

La recherche porte sur une ligne de texte exacte, jusqu’à 512 octets, avec **Respecter la casse** si vous voulez. Elle renvoie jusqu’à 100 lignes correspondantes et vous dit quand les résultats sont tronqués.

## Modifier et enregistrer {#edit-save}

1. Ouvrez un fichier texte. Pour du Markdown, du HTML ou du Mermaid (`.mmd`), choisissez **Afficher la source**.
2. Modifiez-le, puis choisissez **Enregistrer** ou appuyez sur Ctrl+S (Cmd+S sur macOS). Voir [les raccourcis](shortcuts.md) pour le changer.

Si le fichier a changé sur le disque entre-temps, CodeNomad demande avant de l’écraser. Choisissez **Annuler** pour garder votre brouillon et laisser le fichier en l’état. Enregistrer n’indexe et ne valide rien.

### Détails sur les brouillons {#file-drafts}

- Dans l’application de bureau, **Fenêtre flottante** permet de lire ou de modifier pendant que vous discutez. **Rattacher à la conversation** ramène le fichier.
- Si **Restaurer l’état précédent** est activé, les brouillons non enregistrés reviennent après un redémarrage, jusqu’à 32 fichiers et 256 Kio au total.
- Si un brouillon ne peut pas être conservé quand vous fermez une fenêtre, une fenêtre à part vous permet de le **Copier**.
- **Actualiser** demande avant d’abandonner un brouillon.

## Afficher les autres fichiers et les diffs {#preview-limits}

| Fichier | Ce que vous voyez |
| --- | --- |
| Markdown | Une page mise en forme. Vous pouvez [choisir où ouvrir les liens](browser-sidecars.md#links) comme dans une conversation. |
| HTML | Sur ordinateur et dans un navigateur, une page affichée hors ligne : elle ne charge aucun autre fichier et ses liens n’en sortent pas. |
| Mermaid | Un diagramme, avec les [mêmes limites que dans les réponses](conversations.md#mermaid). |
| Image | **+** et **-** zooment, faites glisser pour déplacer, **Ajuster à la fenêtre** réinitialise. |
| Vidéo | Ouvrez le fichier depuis une réponse ou la liste des fichiers. Choisissez **Lire**, déplacez le curseur ou coupez le son. Les formats pris en charge dépendent de votre appareil. |
| Autre fichier binaire | Pas d’aperçu. |

Les vidéos se chargent au fil de la lecture, même depuis un autre ordinateur. Après une coupure, si la vidéo est inchangée, vous la retrouvez en pause au même endroit. Les autres aperçus sont limités à 5 Mio.

Si la lecture échoue, choisissez **Actualiser** ou, pour un fichier local, **Ouvrir avec l'application par défaut**. Sous Linux, l’application utilise GStreamer. Pour lire un MP4 en H.264 et AAC sous Ubuntu, installez `gstreamer1.0-plugins-base`, `gstreamer1.0-plugins-good` et `gstreamer1.0-libav`.

## Vérifier et valider les changements {#stage-commit}

**Changements** et **Commits** demandent une conversation ouverte.

1. Choisissez **Changements**, puis le bouton en forme d’œil d’un fichier pour lire son diff.
2. Choisissez **Indexer le fichier** pour le mettre dans le prochain commit, ou faites-le glisser vers **Changements indexés**. **Retirer de l’index** le sort sans perdre votre modification.
3. Écrivez un message en haut de **Changements indexés** et choisissez **Valider**. Seul le contenu indexé est validé.

Pour jeter un changement, ouvrez le menu du fichier et choisissez **Annuler les modifications**. C’est irréversible, et un nouveau fichier est supprimé. Sur un fichier indexé, cela jette aussi ses autres modifications ; la confirmation le précise.

Vérifiez les fichiers indexés avant de valider, surtout pendant que des agents travaillent.

### Détails et limites {#commit-details}

- Sélectionnez plusieurs fichiers avec Ctrl ou Maj et un clic (Cmd sur macOS) pour les indexer ensemble.
- **Remplacer** modifie le dernier commit de la branche affichée à côté. Cela saute les hooks Git et demande une branche, pas un HEAD détaché.
- Une longue liste montre 200 fichiers, puis **Afficher 200 de plus**. Les actions groupées ne portent que sur les fichiers que vous voyez.
- Chaque worktree garde son propre message de commit.
- Si votre projet est un dossier à l’intérieur d’un dépôt, **Valider** est refusé tant que des fichiers extérieurs à ce dossier sont indexés. Ouvrez le dépôt entier pour les valider.

## Lire l’historique des commits {#commit-history}

Choisissez **Commits**, sélectionnez un commit, puis le bouton en forme d’œil d’un de ses fichiers. Chaque fichier est comparé au premier parent du commit. Rien n’est extrait dans votre dossier.

**Filtrer les commits chargés…** ne cherche que dans les commits déjà listés. **Charger les commits précédents** en ajoute, et **Actualiser** montre les nouveaux.

## Espaces et fins de ligne {#whitespace-line-endings}

**Paramètres → Avancé → Masquer les changements d’espaces** est activé. **Changements** laisse alors de côté les fichiers non indexés qui ne diffèrent que par les espaces ou les fins de ligne, et les diffs ignorent l’indentation et les espaces en fin de ligne. Désactivez-le pour les voir. Les fichiers indexés, nouveaux, supprimés, renommés et binaires sont toujours listés, et les commits prennent toujours le contenu réel.

Les diffs ne mettent jamais en évidence les fins de ligne ni la marque d’ordre des octets. Quand rien d’autre n’a changé, une note le dit.

## Initialiser Git {#initialize-git}

Dans un dossier qui n’est pas un dépôt, ouvrez **Changements** ou **Commits** et choisissez **Initialiser Git**. L’action s’exécute aussitôt, dans le dossier que vous avez ouvert, et ne crée pas de premier commit.

Il faut pour cela que [Git soit installé](install.md#requirements) sur l’ordinateur qui contient votre projet.
