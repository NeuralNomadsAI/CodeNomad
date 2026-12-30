# Configuration d’OpenCode

CodeNomad fait travailler vos agents avec OpenCode, installé sur l’ordinateur qui exécute le serveur CodeNomad. Toutes ses applications partagent un même service OpenCode.

## Choisir ou installer la ligne de commande {#select-cli}

1. Ouvrez **Paramètres → OpenCode**. Choisissez **Cet ordinateur** si une liste **Serveur** s’affiche.
2. Regardez **Version d’OpenCode**. S’il manque OpenCode, choisissez **Installer et démarrer OpenCode**.
3. Choisissez **Vérifier l’état et les mises à jour**, puis **Connecter et continuer** si c’est proposé.

Pour utiliser une autre installation, ouvrez **Choisir un autre binaire…** sous **Binaire OpenCode**, saisissez son chemin sur cet ordinateur et choisissez **Ajouter**. Cela fonctionne dans l’application de bureau, dans un navigateur sur cet ordinateur et dans un [navigateur appairé](remote-control.md).

**Installer pour l’utilisateur et configurer le PATH** modifie la configuration de votre terminal ; ouvrez ensuite un nouveau terminal.

### Un OpenCode plus ancien passe en premier {#older-opencode}

| Action proposée | Ce qu’elle fait |
| --- | --- |
| **Remplacer OpenCode {version} par OpenCode 2** | Pour une version 1.x installée avec npm. Après votre confirmation, elle la supprime et installe OpenCode 2 au même endroit. Vos données OpenCode sont conservées, et OpenCode 2 importe les conversations 1.x. |
| **Installer OpenCode 2 pour CodeNomad** | Pour une copie plus ancienne installée autrement. Elle reste intacte ; votre terminal peut continuer à la lancer. |

Si aucune des deux n’est possible, CodeNomad indique quelle commande ou quel dossier corriger ; choisissez ensuite **Vérifier l’état et les mises à jour**. Un exécutable personnalisé que vous avez sélectionné n’est jamais remplacé.

## Mettre à jour, redémarrer ou recharger {#maintenance}

1. Dans **Paramètres → OpenCode**, choisissez **Vérifier l’état et les mises à jour**.
2. Choisissez **Mettre à jour vers OpenCode {version}** quand c’est proposé, et attendez. Le service en cours n’est pas redémarré.
3. Pour utiliser la nouvelle version, choisissez **Redémarrer le service partagé**.

| Action | Effet |
| --- | --- |
| **Redémarrer le service partagé**, ou **Redémarrer le service OpenCode** sous **Dépannage** | Agit sur toutes les applications connectées à cet OpenCode et interrompt leur travail. L’historique des conversations reste. |
| **Recharger la configuration OpenCode** sous **Dépannage** | Garde le processus. Annule les demandes de permission et les questions en attente, ferme les terminaux interactifs et peut interrompre le travail, dans toutes les applications connectées. Les commandes en arrière-plan continuent. |

Rechargez quand un réglage enregistré ou un plugin installé n’apparaît pas. **Redémarrer le service OpenCode** et **Recharger la configuration OpenCode** démarrent tous deux dès le clic.

Choisissez un serveur enregistré dans **Serveur** pour gérer son OpenCode d’ici.

## Versions requise, recommandée et non vérifiées {#versions}

- Requise : OpenCode 2.6.7 ou plus récent. Les conversations enregistrées par des versions antérieures restent lisibles.
- Recommandée : affichée sous **Détails des versions** quand elle diffère de la version requise.
- Versions plus récentes ou personnalisées : acceptées tant qu’elles offrent ce dont CodeNomad a besoin.

**Service en cours** apparaît à côté de **Version installée** quand les deux diffèrent.

## Lancer au démarrage {#login-start}

**Paramètres → OpenCode → Lancer au démarrage** démarre le serveur CodeNomad et OpenCode quand vous ouvrez une session sur votre ordinateur, même quand CodeNomad est fermé. L’option est désactivée par défaut et prend effet à votre prochaine ouverture de session. Sur un [serveur autonome](server.md), seul OpenCode démarre.

| Système | Ce qui le démarre | Après un plantage |
| --- | --- | --- |
| Windows | Une tâche planifiée masquée, sans droits d’administrateur | Relancé, sauf l’OpenCode d’un serveur autonome |
| macOS | Un LaunchAgent | Relancé |
| Linux | Un service utilisateur systemd, démarré à votre ouverture de session | Relancé |

La désactiver retire cette entrée ; ce qui tourne continue de tourner. **Indisponible sur ce système.** apparaît là où ce n’est pas pris en charge, par exemple dans WSL.

## Environnement des conversations {#session-environment}

Définissez des variables pour les commandes que les agents lancent.

1. Ouvrez **Paramètres → Avancé → Variables d’environnement**.
2. Ajoutez une variable, ou changez une valeur et choisissez **Enregistrer**.
3. Envoyez votre prochain message. La conversation utilise les nouvelles valeurs à partir de là.

Supprimer une variable rétablit la valeur propre à l’ordinateur. Les processus en cours gardent les valeurs avec lesquelles ils ont démarré. Ces variables ne configurent ni les fournisseurs, ni les serveurs MCP ou LSP, ni les terminaux à part, ni les commandes en arrière-plan. Elles s’appliquent aussi quand CodeNomad démarre un service OpenCode arrêté, pas à un service déjà en marche.

## Modifier les fichiers de configuration natifs {#configuration-files}

1. Ouvrez **Paramètres → Fichiers de configuration** et choisissez un **Fichier** : le `opencode.json` ou `opencode.jsonc` global. Par défaut, CodeNomad sélectionne le fichier présent (`opencode.jsonc` si les deux existent ou si aucun n'existe encore) et mémorise le dernier fichier choisi.
2. Vérifiez le chemin affiché, modifiez, puis choisissez **Enregistrer**.

Gardez une copie avant de gros changements. Une erreur de syntaxe est signalée avec sa ligne mais n’empêche pas d’enregistrer, et les changements faits ailleurs ne sont pas fusionnés. Si un enregistrement signale un conflit ou une écriture partielle, votre brouillon reste : copiez vos modifications avant de choisir **Recharger**, qui relit le fichier sans recharger OpenCode.

## Windows et WSL {#execution-host}

Sous Windows, CodeNomad a besoin d’un OpenCode pour Windows : il ne peut pas en lancer un installé dans WSL. Pour travailler dans WSL, lancez-y le [serveur CodeNomad](server.md).

La seule exception : un serveur autonome Windows peut démarrer un exécutable WSL avec **Lancer au démarrage**, si `server.opencodeBinary` contient déjà son chemin.

Voir aussi [Fournisseurs](providers.md), [Intégrations](integrations.md) et la [documentation d’OpenCode](https://opencode.ai/v2/docs/).
