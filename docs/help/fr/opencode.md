# Configuration d’OpenCode

## Sélectionner ou installer la CLI {#select-cli}

1. Utilisez l’application de bureau ou ouvrez la **Local Connection URL** affichée dans un navigateur sur le serveur. Un navigateur [jumelé en HTTPS](remote-control.md) convient aussi. Ouvrez **Paramètres → OpenCode** et sélectionnez **Cet ordinateur** si le sélecteur de serveur est visible. Choisissez l’exécutable dans la carte **Binaire OpenCode**, sous **Version d’OpenCode**.
2. Conservez la sélection automatique ou dépliez **Choisir un autre binaire…**, saisissez le chemin de l’exécutable et choisissez **Ajouter**.
3. Utilisez **Vérifier l’état et les mises à jour**. Si OpenCode manque, choisissez **Installer et démarrer OpenCode** ; vérifiez d’abord l’hôte et la portée d’installation.
4. Si la configuration propose **Connecter et continuer**, utilisez-le après résolution du problème signalé.

**Installer pour l’utilisateur et configurer le PATH** change la configuration du terminal de cet utilisateur ; ouvrez ensuite un nouveau terminal. Dans un navigateur, saisissez un chemin d’exécutable sur le serveur ; **Afficher les journaux OpenCode** n’y est disponible que par la connexion locale de l’hôte.

Lorsqu’un OpenCode plus ancien apparaît en premier dans le PATH, l’action proposée dépend de son mode d’installation. Pour OpenCode 1.x installé avec npm, **Remplacer OpenCode {version} par OpenCode 2** demande une confirmation, retire ce paquet npm et installe OpenCode 2 dans le même dossier npm ; le dossier de données d’OpenCode est conservé, et OpenCode 2 importe lui-même les conversations 1.x. Un OpenCode plus ancien ou inutilisable installé autrement (winget, Homebrew, manuellement) n’est jamais modifié : **Installer OpenCode 2 pour CodeNomad** installe OpenCode 2 dans le dossier npm de l’utilisateur à côté de lui, et CodeNomad utilise ensuite cette copie. Si cette ancienne commande se trouve elle-même dans le dossier npm de l’utilisateur (par exemple un lien dans `~/.local/bin`), ou si ce dossier n’est pas accessible en écriture, la configuration en indique la raison au lieu de proposer l’action : déplacez ou renommez la commande, ou corrigez les droits du dossier, puis choisissez **Vérifier l’état et les mises à jour**. La commande `opencode` d’un terminal peut encore lancer l’ancienne version. Un exécutable personnalisé explicitement sélectionné n’est jamais remplacé.

La carte **Version d’OpenCode** affiche **Service en cours** séparément quand sa version diffère de **Version installée** ou est inconnue. **Détails des versions** indique la version minimale et, si elle diffère, la version recommandée.

## Versions requises, recommandées et non vérifiées {#versions}

| Classification | Exigence actuelle | Signification |
| --- | --- | --- |
| Minimum | OpenCode **2.4.2** | Requis pour cette version de CodeNomad. Les conversations enregistrées par les versions antérieures restent lisibles après la mise à jour. |
| Recommandée | Voir **Détails des versions**. | Recommandation du serveur CodeNomad connecté. |
| Non vérifiée | Version plus récente ou personnalisée non entièrement validée | Non rejetée simplement parce que non testée ; les contrats API réels du service connecté sont vérifiés. |

## Hôte, WSL et portée du service partagé {#execution-host}

Sous Windows, le service partagé exige un exécutable Windows et la carte **Binaire OpenCode** refuse les chemins WSL. Sur un [serveur autonome](server.md), **Lancer au démarrage** peut exécuter un binaire WSL dans sa distribution si son chemin est déjà renseigné dans `server.opencodeBinary`.

Fermer un onglet de projet le détache aussitôt et CodeNomad tente de supprimer en arrière-plan son enregistrement d’espace de travail sur le serveur. **Restaurer l’état précédent** rouvre les onglets à partir de l’état enregistré côté client ; quitter la page du navigateur peut libérer les anciens enregistrements. Le service OpenCode partagé reste actif même si le serveur CodeNomad s’arrête. Rouvrez le projet pour retrouver ses sessions. Voir [Projets](projects.md).

## Lancer au démarrage {#login-start}

Dans **Paramètres → OpenCode**, **Lancer au démarrage** demande au système de démarrer le serveur CodeNomad (et OpenCode) en arrière-plan à l’ouverture de session, même lorsque la fenêtre CodeNomad est fermée. L’option est désactivée par défaut, prend effet à la prochaine ouverture de session et s’applique à votre compte sur la machine exécutant le serveur CodeNomad. Une mise à jour de CodeNomad actualise l’enregistrement automatiquement. Sur un [serveur autonome](server.md), seul OpenCode démarre, et Windows ne le relance pas après un plantage.

| Système | Ce qui démarre CodeNomad | Après un plantage |
| --- | --- | --- |
| Windows | Une tâche planifiée masquée pour votre compte, sans mot de passe ni droits administrateur. | Relancé avec temporisation. |
| macOS | Un LaunchAgent. | Relancé par macOS. |
| Linux | Un service utilisateur systemd lancé à la connexion, sans activer lingering. | Relancé par systemd. |

La désactivation retire uniquement cette tâche, ce LaunchAgent ou ce service ; le serveur CodeNomad et OpenCode en cours d’exécution continuent de tourner. **Indisponible sur ce système.** s’affiche lorsque le serveur CodeNomad tourne dans WSL ou sur un système sans démarrage de session.

## Mettre à jour, redémarrer ou recharger {#maintenance}

1. Dans **Paramètres → OpenCode**, choisissez **Serveur** lorsque des serveurs distants sont configurés (**Cet ordinateur** par défaut), puis choisissez **Vérifier l’état et les mises à jour**.
2. Pour remplacer les fichiers CLI installés, choisissez **Mettre à jour vers OpenCode {version}** si proposé. Attendez la fin.
3. Vérifiez l’état du service actif. Utilisez **Redémarrer le service partagé** seulement pour activer volontairement l’installation sélectionnée pour tous les clients connectés.
4. Pour redémarrer le processus sans rien installer, développez **Dépannage** et choisissez **Redémarrer le service OpenCode** pour redémarrer immédiatement.

Sélectionnez un **Serveur** distant enregistré pour gérer son moteur OpenCode, ses mises à jour, son service partagé et **Lancer au démarrage**. Pour choisir l’exécutable, ouvrez CodeNomad sur cet hôte et utilisez sa carte **Binaire OpenCode**. Le niveau de journalisation et les journaux se gèrent également sur cet hôte.

CodeNomad transmet le niveau de journalisation enregistré en démarrant le service OpenCode partagé. Le niveau enregistré par OpenCode lui-même est prioritaire.

| Action | Portée et effet |
| --- | --- |
| Mettre à jour la CLI | Change l’exécutable installé pris en charge ; ne redémarre pas implicitement le démon actif. |
| Redémarrer le service | Remplace le processus partagé et interrompt le travail actif de tous les clients OpenCode connectés ; l’historique reste. |
| Recharger la configuration OpenCode | Conserve le processus. Annule les demandes d’autorisation et formulaires en attente, ferme les terminaux interactifs et peut interrompre le travail actif de tous les clients connectés. Les commandes Shell en arrière-plan continuent de s’exécuter. |

Utilisez **Recharger la configuration OpenCode**, sous **Dépannage** lorsque le service actif le prend en charge, lorsqu’une configuration enregistrée ou un plugin installé reste indisponible. L’action démarre immédiatement et peut interrompre le travail actif de tous les clients connectés. CodeNomad n’utilisera pas une CLI sélectionnée plus ancienne pour rétrograder un démon actif plus récent.

## Environnement de session {#session-environment}

1. Ouvrez **Paramètres → Avancé** et développez **Variables d'environnement**.
2. Ajoutez des remplacements, ou sélectionnez une variable enregistrée pour modifier sa valeur puis choisissez **Enregistrer**, ou retirez-la. Les noms enregistrés sont en lecture seule.
3. Envoyez le prochain prompt, commande personnalisée ou demande shell de session via CodeNomad pour appliquer l’environnement courant à cette conversation.

C’est un réglage de profil de configuration. Simplement ouvrir/lire une conversation ou enregistrer les paramètres ne modifie pas une session native. Retirer un remplacement restaure la valeur héritée de l’hôte d’exécution, ou la supprime si elle y est absente.

L’environnement contrôle les lancements shell locaux suivants de cette session native. Les processus déjà actifs gardent leur environnement. Il ne reconfigure **pas** les fournisseurs, serveurs MCP/LSP, terminaux indépendants ni shells en arrière-plan propres à une Location. Les prompts en file ne capturent pas chacun leur environnement, et un autre client OpenCode peut remplacer celui de la même session. Ne supposez pas que les sessions enfants créées entièrement dans OpenCode reçoivent une mise à jour CodeNomad au moment de l’envoi.

Les variables autorisées sont aussi transmises au démarrage d’un service arrêté ; se connecter à un démon existant ne change pas son environnement de processus. Si le serveur CodeNomad tourne dans WSL, les valeurs sont combinées avec l’environnement Linux.

## Modifier les fichiers de configuration natifs {#configuration-files}

1. Ouvrez **Paramètres → Fichiers de configuration** et sélectionnez **Fichier**.
2. Vérifiez le chemin affiché, modifiez, puis choisissez **Enregistrer**.
3. Utilisez **Recharger** pour relire le fichier ; ce n’est pas **Recharger la configuration OpenCode**.

L’éditeur de configuration ouvre `opencode.json` et `opencode.jsonc` dans le répertoire global indiqué par le service OpenCode connecté. Vérifiez la cible à l’aide du chemin affiché.

Enregistrer écrit le fichier comme texte ; cela ne valide pas toute la configuration native et ne redémarre/recharge pas OpenCode. Coordonnez vos modifications avec les autres clients : cette interface ne propose pas de fusion des changements externes. Gardez une copie avant de remplacer une configuration importante. Changer de fichier ou recharger un brouillon modifié demande s’il faut l’abandonner.

Consultez [Intégrations](integrations.md), [Fournisseurs](providers.md), [Missions](missions.md) et la [documentation OpenCode](https://opencode.ai/v2/docs/) pour les procédures propres à la configuration.
