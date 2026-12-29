# Historique, recherche et nettoyage

Retrouvez tout ce qui a été dit plus tôt, allez-y directement et faites le ménage. Masquer du contenu, compacter et supprimer sont [trois choses différentes](#operation-reference).

Pour lire l’historique et nettoyer, CodeNomad doit tourner sur le même système qu’OpenCode. Si OpenCode tourne dans WSL ou sur un autre ordinateur, faites-y tourner CodeNomad aussi.

## Chercher dans les anciens messages {#full-history-search}

1. Ouvrez **Rechercher dans l’historique du chat** en haut de la conversation, ou appuyez sur Ctrl+F (Cmd+F sur macOS).
2. Choisissez **Session entière** pour cette conversation ou **Workspace entier** pour le projet.
3. Tapez au moins trois caractères, puis sélectionnez un résultat.

Activez **Inclure les outils et réflexions** pour les chercher aussi. Un résultat d’une autre conversation ouvre un aperçu : choisissez **Ouvrir dans la session** pour y aller.

### Détails et limites {#search-details}

- **Session entière** trouve la phrase exacte, la plus récente d’abord. **Résultats suivants** montre les plus anciennes.
- **Workspace entier** classe jusqu’à 40 résultats du projet et de ses worktrees, avec six mots au plus. La recherche porte sur les 16 384 messages les plus récents de chaque dossier ; **Chercher plus loin dans le passé** examine les plus anciens.
- Si **Relancer la recherche** apparaît, la recherche est périmée : choisissez ce bouton.

## Circuler dans une longue conversation {#timeline-navigation}

La **Chronologie des messages** montre la conversation entière. Survolez un repère pour voir un extrait et cliquez dessus pour y aller. Les flèches mènent au premier et au dernier message.

Les messages utilisateur, le texte de l’assistant et les compactages apparaissent toujours. Dans **Contenu des messages**, utilisez l’icône de chronologie entre l’œil et le chevron pour choisir les autres repères de toutes les conversations. Masquer un contenu dans la conversation désactive sa commande et mémorise votre choix.

Avec **Minimal**, les outils restent repliés dans la conversation. Par défaut, seuls les outils **shell** et **subagent** ont un repère.

Quand vous faites défiler la conversation, la chronologie met en évidence la dernière partie visible au-dessus du champ de saisie. Si cette partie est masquée uniquement dans la chronologie, les repères du message apparaissent jusqu’à la prochaine partie visible.

- Un groupe replié a un repère si au moins un de ses outils figure dans la chronologie. Les outils en attente de réponse restent visibles.
- Désactiver **Afficher la chronologie des messages** désactive toutes les commandes de chronologie dans **Contenu des messages** et conserve vos choix.
- La chronologie est masquée quand la conversation est trop étroite.
- Pour mettre les flèches sous la chronologie, utilisez **Placer les flèches premier/dernier message sous la chronologie** dans **Paramètres → Général**.

## Masquer, compacter ou supprimer {#operation-reference}

| Pour | Utilisez | Ce qui se passe |
| --- | --- | --- |
| Avoir moins à lire | **Contenu des messages** | Masque ou replie. Rien n’est supprimé. |
| Libérer du contexte | [**Compacter la session**](#compact-session) | Résume pour le modèle. Les anciens messages restent lisibles. |
| Retirer le détail technique d’une réponse | **Plus d’actions → Supprimer les outils et raisonnements de cette réponse** | Supprimé pour de bon. Le texte final reste. |
| Nettoyer une conversation entière | [**Supprimer les outils et raisonnements de la session**](#technical-cleanup) | Supprimé pour de bon. |
| Retirer une conversation | [**Supprimer la session**](#delete-scrub) | Supprimé pour de bon. |

**Contenu des messages** s’applique à toutes les conversations. Choisissez **Rien**, **Minimal**, **Équilibré** ou **Tout**, puis ajustez chaque ligne. **Groupes d’outils** rassemble les appels d’outils. Un message ou une sortie très longs sont coupés à l’écran : **Tout afficher** ou **Afficher {count} de plus** les révèle.

## Voir à quel point le contexte est rempli {#context-usage}

Cliquez sur la jauge de contexte en haut de la conversation pour ouvrir **Utilisation du contexte**. **Actualiser** la relit.

- **Fenêtre** : la taille du dernier prompt et la limite du modèle.
- **Répartition estimée** : ce qui remplit le contexte, approximativement.
- **Cache et compaction** : ce qui a été lu depuis le cache.
- **Étapes récentes** : comment la taille a évolué.

Si votre OpenCode ne fournit pas ces chiffres, la fenêtre le dit.

## Compacter une conversation {#compact-session}

Ouvrez la palette de commandes et lancez **Compacter la session**, ou tapez `/compact`. L’agent continue à partir d’un résumé. On peut toujours chercher dans les messages précédents. Si **Échec du compactage** apparaît, lisez pourquoi avant de réessayer.

## Supprimer les outils et les raisonnements {#technical-cleanup}

Cela allège une conversation lourde en supprimant des données pour de bon. On ne peut pas revenir en arrière.

1. Lancez **Supprimer les outils et raisonnements de la session** depuis la palette de commandes.
2. Laissez **Raisonnements** et **Outils** cochés, ou décochez l’un des deux.
3. Choisissez **Supprimer**.

**Tous les messages au-delà des 64 Mo les plus récents** est désactivé par défaut. L’activer supprime aussi les échanges plus anciens, vos prompts compris. Vérifiez le nombre de messages avant de confirmer.

Les réponses finales restent. Les messages inachevés, modifiés ou très volumineux (plus de 16 Mo) sont ignorés. Ce dont OpenCode a besoin pour garder son résumé reste, il peut donc subsister plus de 64 Mo. Si une étape suivante échoue, ce qui a déjà été supprimé le reste.

## Supprimer et nettoyer des conversations {#delete-scrub}

**Supprimer la session** retire une conversation et ses sous-sessions après votre confirmation. On ne peut pas revenir en arrière. Pour seulement la sortir de la liste, [archivez-la](conversations.md#archive).

Pour retirer les conversations vides, lancez **Nettoyer les sessions** depuis la palette de commandes. Seules les conversations vides, inactives et sans sous-sessions sont supprimées, et les favoris restent. CodeNomad le fait aussi quand vous créez une conversation ; vous pouvez le désactiver dans les [Paramètres](settings.md#advanced).

Si une conversation contenant du texte non envoyé est nettoyée, vous retrouvez le texte et les fichiers dans le champ de message d’une nouvelle conversation.

Supprimer des conversations n’annule ni les commits ni les changements de fichiers. Pour revenir en arrière, voir [annuler](conversations.md#fork-errors).
