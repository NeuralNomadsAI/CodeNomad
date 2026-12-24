# Historique, recherche et nettoyage

L’historique enregistré, ce que la transcription affiche actuellement et le contexte compacté du modèle sont distincts. Préférez la navigation ou le filtrage avant toute suppression.

La lecture de l’historique et le nettoyage exigent que CodeNomad tourne sur le même système qu’OpenCode. Si OpenCode tourne dans WSL ou sur un autre ordinateur, exécutez-y aussi CodeNomad.

## Rechercher dans tout l’historique {#full-history-search}

1. Ouvrez **Rechercher dans l'historique du chat** dans l’en-tête de conversation, ou utilisez son raccourci configuré (**Ctrl/Cmd+F** par défaut).
2. Sélectionnez **Session entière** ou **Workspace entier** et saisissez un terme.
3. Activez **Inclure les outils et réflexions** si vous avez besoin du contenu technique en plus du texte lisible.
4. Sélectionnez un extrait. Dans **Session entière**, les résultats les plus récents s’affichent en premier. Utilisez **Résultats suivants** pour voir les résultats plus anciens.

**Session entière** recherche une expression littérale sans tenir compte de la casse dans l’historique enregistré. **Workspace entier** classe les résultats de l’arborescence et des worktrees autorisés du projet ouvert à partir de six termes au maximum et affiche les 40 meilleurs dans une liste. Le meilleur résultat de chaque conversation apparaît d’abord, avec son titre et son worktree actuel dans l’ordre du classement. Les termes sont surlignés dans les extraits et dans la conversation après **Ouvrir dans la session**. Le contenu recherché comprend le texte lisible et, en option, les outils et réflexions.

Les pages de conversation affichent **Cette page : … résultats · … messages parcourus** à mesure que les lots arrivent. Le projet affiche **Meilleurs résultats : …** et des avis compacts pour les analyses partielles ou les dossiers exclus. Si le classement est indisponible dans cet environnement, utilisez **Session entière**. Les messages ignorés sont signalés ; relancez la recherche pour inclure les nouveaux messages.

L’analyse commence par les 16 384 messages enregistrés les plus récents au maximum par emplacement. **Chercher plus loin dans le passé** remplace la liste par les meilleurs résultats de la fenêtre précédente. La note indique la plage examinée, du plus récent au plus ancien dans chaque emplacement du projet. Le classement porte uniquement sur cette fenêtre. Modifier la requête, la portée ou **Inclure les outils et réflexions**, fermer la recherche ou quitter la session réinitialise la fenêtre. Une nouvelle recherche inclut les nouveaux messages.

Si une fenêtre de recherche expire ou si son historique change, **Relancer la recherche** repart des messages les plus récents avec la même requête et les mêmes options.

## Ouvrir les résultats et utiliser la chronologie {#timeline-navigation}

1. Choisissez un résultat de la session actuelle pour atteindre le passage qui l’entoure.
2. Choisissez un résultat d’une autre session pour ouvrir un aperçu distinct de ce message ; utilisez **Ouvrir dans la session** pour aller à cette conversation, à l’emplacement du résultat.
3. Dans **Chronologie des messages**, survolez ou focalisez un marqueur pour un extrait, puis sélectionnez-le pour naviguer : son bloc passe en haut et le marqueur reste en surbrillance jusqu’à ce que vous fassiez défiler, après quoi la surbrillance suit le bloc en haut de la conversation. Utilisez les flèches premier/dernier message pour revenir aux extrémités de l’historique enregistré. Elles flottent sur la conversation ; si **Placer les flèches premier/dernier message sous la chronologie** est activé dans **Général**, elles se placent dans l’angle sous la chronologie, à droite de **Envoyer le message**, et la flèche de l’extrémité où vous vous trouvez est estompée.

La chronologie représente toute la structure de session même si la transcription ne contient qu’un passage borné. Les sauts chargent la destination sans récupérer tous les messages intermédiaires. Les aperçus de résultats d’autres sessions ne chargent pas leur transcription entière et ne les sélectionnent pas ; seul **Ouvrir dans la session** change de conversation.

Les marqueurs d’outils suivent **Contenu des messages** : un type d’outil masqué là n’a pas de marqueur (aucun avec **Rien**), sauf un outil en attente d’une autorisation. Une étape qui n’a exécuté que des outils n’affiche que ses marqueurs d’outils, sans marqueur d’agent vide.

La chronologie est masquée si la conversation est trop étroite (moins de 420 pixels CSS) ; utilisez alors la recherche et les commandes de transcription. Sa préférence de visibilité enregistrée n’est pas effacée par cette adaptation.

Un groupe d’outils replié a un seul repère dans la chronologie, avec l’icône du premier outil. Dépliez le groupe pour voir l’icône de chaque outil.

## Choisir la bonne opération sur l’historique {#operation-reference}

La recherche déplie le résultat sélectionné. S’il est masqué, affichez son type ou les entrées des outils dans **Contenu des messages**, puis sélectionnez-le de nouveau. Un résultat masqué dans une autre session vous laisse dans la conversation actuelle.

| Opération | Où | Portée et conséquence |
| --- | --- | --- |
| Filtrage d’affichage | **Contenu des messages** | Préférences d’affichage de transcription partagées ; masque/replie le contenu sans le supprimer |
| Compactage | Palette **Compacter la session** | Résumé/compactage natif du contexte de la session sélectionnée, pas une suppression des sorties techniques |
| Nettoyage d’une réponse | Message **Plus d'actions → Supprimer les outils et raisonnements de cette réponse** | Retire définitivement les parties techniques terminées admissibles ; conserve le texte final |
| Nettoyage technique de session | Palette **Supprimer les outils et raisonnements de la session** | Supprimer les pensées, les outils ou les anciens messages |
| Supprimer une session | Ligne de session **Supprimer la session**, ou suppression des sessions sélectionnées | Supprime récursivement la conversation native, ses sous-sessions descendantes et leur historique après confirmation ; aucune annulation |
| Nettoyer les sessions | Palette de commandes | Suppression plus large de sessions, pas un réglage d’affichage ou de taille du contexte |

**Contenu des messages** s’applique à toutes les conversations. Choisissez un préréglage (**Rien**, **Minimal**, **Équilibré** ou **Tout**) en haut de cette fenêtre, puis ajustez les lignes individuelles ; le menu de préréglage de **Contenu des messages** affiche alors **Personnalisé**. Choisir un autre préréglage conserve ces lignes : choisissez de nouveau **Personnalisé** pour les retrouver. Masquer les outils ne désactive pas les outils, ne change pas les autorisations et ne retire pas les sorties enregistrées. Pour préserver la fluidité de l’affichage, les messages très volumineux affichent **Afficher … de plus** dans un intervalle omis, et les textes ou sorties d’outils très longs s’arrêtent à une ligne **… caractères de plus masqués** avec **Tout afficher**, ou **Afficher … de plus** lorsqu’il en reste beaucoup, ce qui peut demander plusieurs étapes. Révéler l’un ou l’autre ne concerne que l’affichage et ne récupère pas du contenu supprimé. Faites glisser le pointeur sur ses boutons œil ou chevron pour régler plusieurs lignes d'un coup : le premier bouton que vous quittez bascule, et chaque bouton survolé dans la même colonne prend son nouvel état. La conversation se met à jour quand vous relâchez le bouton.

Dans **Groupes d’outils**, désactivez l’œil pour afficher chaque appel séparément, ou utilisez le chevron pour ouvrir les groupes par défaut. Chaque type d’outil garde son propre réglage de visibilité. **Tout** ouvre les groupes par défaut ; les autres préréglages les laissent réduits.

## Inspecter l’utilisation du contexte {#context-usage}

1. Sélectionnez une conversation active, puis sélectionnez la jauge de contexte dans l’en-tête de la conversation pour ouvrir **Utilisation du contexte**.
2. Utilisez **Actualiser** pour lire un nouvel instantané à la demande, ou **Annuler** pour interrompre une lecture en cours. Appuyez sur **Échap** ou sélectionnez **Fermer l'utilisation du contexte** pour fermer la fenêtre et rendre le focus à la jauge.

CodeNomad ne lit l’utilisation du contexte que lorsque vous ouvrez ou actualisez **Utilisation du contexte** ; aucune lecture en arrière-plan n’a lieu lorsque la fenêtre est fermée.

- **Fenêtre** affiche le **Dernier prompt mesuré** issu du dernier tour du modèle, les jetons de sortie et de raisonnement, ainsi que le seuil de compaction ou la réserve éventuels. Lorsque le modèle n’indique pas de limite, **Limite de contexte** affiche **Inconnue**.
- **Répartition estimée** regroupe les parts approximatives de jetons par catégorie et affiche le total estimé. Les jetons mesurés du dernier prompt et la répartition estimée suivent deux calculs distincts et peuvent différer.
- **Cache et compaction** résume les lectures et écritures du cache, l’entrée hors cache, les défauts de cache et l’état de compaction.
- **Étapes récentes** trace l’évolution bornée de la taille du prompt et les variations signées par étape, y compris les baisses négatives après compaction ou réduction.

Aucun texte de prompt, chemin de fichier ou contenu d’outil n’est chargé par cette vue. Lorsque le moteur OpenCode ou le serveur connecté ne prend pas en charge l’utilisation du contexte, **Utilisation du contexte** distingue cette capacité absente d’une session vide.

## Compacter une session {#compact-session}

1. Sélectionnez la conversation voulue.
2. Exécutez **Compacter la session** depuis la palette de commandes.
3. Attendez le résultat du compactage natif ou consultez **Échec du compactage** avant de décider de réessayer.

Le compactage modifie le contexte qu’OpenCode utilise pour poursuivre la session. Les messages antérieurs enregistrés restent accessibles via la recherche dans tout l’historique et le nettoyage technique.

## Retirer les outils et raisonnements {#technical-cleanup}

Le nettoyage conserve les mises à jour d’instructions actives et les échanges nécessaires à OpenCode pour reconstituer le contexte d’un résumé conservé. L’historique restant peut donc dépasser 64 Mo.

1. Choisissez l’action d’une seule réponse, ou exécutez **Supprimer les outils et raisonnements de la session** pour la session sélectionnée.
2. Pour une session, **Pensées** et **Outils** sont cochées par défaut. Vous pouvez décocher l’une ou les deux cases.
3. La case **Tous les messages au-delà des 64 Mo les plus récents** est décochée par défaut. Si vous la cochez, les anciens échanges sont supprimés en premier, questions et réponses comprises. Les 64 Mo sont mesurés sur les messages et leurs contenus enregistrés avant nettoyage. L’échange à cheval sur la limite reste entier. Vérifiez le nombre de messages, puis confirmez avec **Supprimer**.

Dans l’historique restant, même avant compactage, seuls les éléments terminés sélectionnés sont supprimés. Le texte final reste intact. Les messages incomplets, modifiés ou de plus de 16 Mo à la lecture par OpenCode (pièces jointes comprises) sont ignorés ou refusés.

La suppression est irréversible. Si un lot échoue, les suppressions précédentes restent effectives.

## Supprimer et nettoyer les sessions {#delete-scrub}

Supprimer une session parente supprime aussi ses sous-sessions descendantes et leur historique. Inspectez la famille avant de confirmer. Le nettoyage des spécialistes d’une Mission est différent : il conserve les sessions qui ont des enfants.

1. Préférez **Supprimer la session** sur une ligne précise lorsque vous savez exactement quelle conversation doit disparaître.
2. Pour une maintenance plus large, exécutez **Nettoyer les sessions** et lisez la confirmation **Nettoyage approfondi des sessions**.

Le nettoyage automatique et **Nettoyer les sessions** suppriment uniquement les sessions vérifiées comme vides, inactives et sans sous-session. Les favoris et leurs ancêtres sont préservés même s’ils sont marqués dans un autre dossier.

Supprimer une session ferme son aperçu web. Les aperçus des autres serveurs restent ouverts, même si deux sessions ont le même identifiant.

Si une conversation disparaît pendant le nettoyage, retrouvez son texte non envoyé et ses pièces jointes dans le composeur de nouvelle conversation du projet. La récupération fonctionne aussi à la réouverture du projet.

La suppression retire des conversations, pas des commits Git, et n’annule pas les effets sur le système de fichiers ou les services externes. Si le nettoyage ne réussit qu’en partie, les sessions déjà supprimées le restent. Vérifiez la liste restante et les erreurs avant de réessayer. Voir [Conversations](conversations.md) pour les bifurcations/annulations et [Projets](projects.md) pour supprimer des dossiers temporaires ou worktrees.
