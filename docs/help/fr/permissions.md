# Questions et permissions

Un agent s’arrête quand il a besoin de votre réponse : une question, un formulaire à remplir ou une permission à accorder. La demande apparaît juste au-dessus du champ de message.

## Trouver une demande {#request-dock}

1. Sélectionnez une conversation marquée **Entrée requise** ou **Autorisation requise**, ou cliquez sur les demandes en attente du projet.
2. Lisez ce qui est demandé, et quelle conversation le demande.
3. Répondez. S’il y a plusieurs demandes, utilisez **Demande précédente** et **Demande suivante**.

Une demande venue d’une autre conversation est d’abord repliée : dépliez-la pour y répondre sans quitter la vôtre, ou choisissez **Voir la conversation** pour y aller. **Replier les demandes** ne fait que la masquer : rien n’est répondu ni refusé.

## Répondre à une question ou à un formulaire {#answer-questions-forms}

1. Remplissez les champs ou choisissez une réponse. Certains choix vous laissent taper la vôtre.
2. Choisissez **Envoyer**. **Annuler** indique à l’agent que vous ne répondrez pas.

Les questions apparaissent aussi dans **Fil direct**, et dans Telegram, Discord ou Slack s’ils sont [connectés](direct.md#chat-apps). Répondre à un endroit ferme la question partout. Une question posée pendant que le serveur CodeNomad était déconnecté reste seulement dans CodeNomad. Certains formulaires proposent **Ouvrir le formulaire externe**, qui continue dans votre navigateur.

### Raccourcis clavier et détails {#question-keys}

- En dehors d’un champ de texte, les touches `1` à `9` choisissent une option. Pour une question unique à un seul choix, cela envoie la réponse.
- `Shift+Enter` sélectionne sans envoyer. `Enter` passe à la suite, ou envoie une fois que tout est rempli.
- Dans votre propre réponse, `Enter` va à la ligne et `Ctrl+Enter` (`Cmd+Enter` sur macOS) envoie.
- Juste après l’apparition d’une question, les touches d’envoi attendent un instant, pour que vous ne répondiez pas par accident.
- Avec plusieurs choix possibles, séparez vos propres valeurs par des virgules.

## Accorder ou refuser une permission {#permission-decisions}

Vous ne pouvez pas accorder une permission depuis un Fil direct ou une application de discussion.

1. Lisez la commande ou l’action, et le **Diff demandé** pour une modification de fichier.
2. Choisissez **Autoriser une fois** ou **Refuser**. Avec **Refuser**, vous pouvez écrire quoi faire à la place.

| Choix | Ce qu’il fait |
| --- | --- |
| **Autoriser une fois** | N’approuve que cette demande. |
| **Toujours autoriser** | Approuve aussi les demandes correspondantes par la suite, telles qu’OpenCode les enregistre. Proposé seulement quand c’est possible. Lisez ce que cela couvre. |
| **Refuser** | Refuse cette demande. Cela n’annule pas ce qui a déjà été fait. |

Quand la demande a le focus, `y` autorise une fois, `Shift+A` autorise toujours, et `n` ou `Esc` refuse.

Un long diff a plusieurs pages : lisez jusqu’à la dernière, ou copiez-le en entier, avant de pouvoir approuver. Si une réponse échoue, attendez que la demande s’actualise avant de répondre de nouveau.

### Tâches programmées et publications {#protected-permission-details}

Certaines demandes ne montrent qu’un résumé : celles d’une tâche programmée qui s’exécute sans surveillance, et celles qui publient un artifact. Choisissez **Charger les détails**, puis vérifiez :

- pour une tâche programmée, son horaire et la commande ou le code exact avec ses outils ;
- pour une publication, sa **Visibilité** (**Local**, **Privé** ou **Public**), son titre, le fournisseur et la destination.

Vous pouvez approuver une fois les détails chargés, et après avoir atteint la dernière page d’une longue commande. S’ils sont indisponibles, vous ne pouvez que **Refuser**.

## Revoir les décisions passées {#permission-receipts}

Cherchez **Décisions d’autorisation** à côté de la réponse concernée, ou **Décisions d’autorisation de la session** pour les autres. Choisissez **Charger d’autres décisions** tant que le bouton est affiché.

Quand vous revenez à une conversation, CodeNomad garde votre place pendant le chargement des décisions. Si vous faites défiler la conversation, il conserve votre nouvelle position.

Ces enregistrements servent seulement à la lecture. La recherche, la copie et l’export les laissent de côté, et supprimer la conversation les efface. Des décisions prises quand CodeNomad ne tournait pas peuvent manquer.

## Choisir quand demander {#conversation-mode}

Ouvrez **Statut → Permissions** et choisissez un mode pour la conversation :

- **Autonome** : suit les règles de permission d’OpenCode.
- **Supervisé** : demande aussi avant que l’agent modifie des fichiers ou lance des commandes shell.

Le mode Supervisé n’est pas un bac à sable. La lecture de fichiers, l’accès hors du projet et les outils MCP gardent leurs propres règles, les règles de refus s’appliquent toujours, et les approbations **Toujours autoriser** enregistrées comptent encore.

Le mode vaut aussi dans le terminal d’OpenCode. Vos fichiers de configuration OpenCode ne changent pas.

- Les sous-agents partagent le mode de leur conversation principale. Ceux déjà en cours gardent leurs règles.
- Une bifurcation a son propre mode.
- Si le mode n’est pas confirmé, choisissez **Recharger les permissions**.

Pour régler le mode des nouvelles conversations, voir les [Paramètres](settings.md#new-conversation-permissions).

## Voir vos règles Toujours autoriser {#saved-rules}

Dans **Statut → Permissions**, ouvrez **Règles Toujours autoriser** pour lire ce que vous avez approuvé pour le projet. La liste ne se modifie pas à cet endroit. **Recharger les règles enregistrées** la relit. Elle fonctionne sans conversation ouverte, et suit le worktree de celle que vous avez.

## Quand une demande manque {#request-recovery}

1. Vérifiez que CodeNomad est connecté au même serveur et au même projet.
2. Attendez : CodeNomad redemande de lui-même les demandes en attente à OpenCode.
3. Si **Des questions en attente peuvent manquer** apparaît, redémarrez CodeNomad.

Les demandes vivent dans OpenCode : le redémarrer ou le recharger peut les annuler. Voir [Dépannage](troubleshooting.md).
