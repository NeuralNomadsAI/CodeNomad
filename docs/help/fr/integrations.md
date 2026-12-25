# Intégrations

Une intégration donne de nouveaux outils aux agents d’OpenCode, alors qu’une [extension](extensions.md) ajoute un panneau à CodeNomad.

## Ce que vous pouvez ajouter {#integration-scopes}

| Pour obtenir | Ajoutez-le | Utilisez-le |
| --- | --- | --- |
| Le contrôle d’une application, par exemple Blender | [**Ajouter une intégration…**](#integration-rows) | **Statut → Plugins** |
| Un plugin OpenCode | [**Ajouter un plugin…**](#plugin-sources) | **Statut → Plugins** |
| Les outils d’un serveur MCP | [La configuration d’OpenCode](#mcp) | **Statut → Serveurs MCP** |
| Vos propres skills et commandes | La configuration d’OpenCode | [`@`](#skills) et [`/`](#commands) dans le champ de message |

Contrairement aux extensions, ils ne sont pas isolés : ils s’exécutent sur l’ordinateur où tourne OpenCode, avec vos droits, sous réserve des permissions d’OpenCode.

## Ajouter une intégration {#integration-rows}

1. Dans **Statut → Plugins**, ouvrez **+** et choisissez **Ajouter une intégration…**.
2. Prenez-en une dans la liste vérifiée, choisissez la portée et sélectionnez **Installer**. Certaines ne fonctionnent qu’en **Global**.
3. Si sa ligne propose **Installer dans Blender**, ou le nom d’une autre application, [installez la partie application](#application-installation).
4. Avec un document ouvert dans l’application, choisissez **Rattacher…** pour y relier la conversation.

Le menu **…** de l’intégration montre sa connexion, sa documentation, ses mises à jour et sa suppression. Pour détacher la conversation, sélectionnez le document rattaché : l’application reste ouverte et les autres conversations gardent leur lien.

## Installer la partie application {#application-installation}

Certaines intégrations ont aussi besoin d’un composant à l’intérieur de l’application. Choisissez **Installer dans l’application…**, **Mettre à jour l’application…** ou **Réinstaller dans l’application…** dans le menu **…**, puis confirmez.

Il est installé sur l’ordinateur où tourne OpenCode, qui n’est pas forcément le vôtre. C’est impossible quand OpenCode tourne dans WSL.

Si le résultat est incertain, vérifiez l’application avant de recommencer.

## Ajouter ou retirer un plugin {#plugin-sources}

1. Dans **Statut → Plugins**, ouvrez **+** et choisissez **Ajouter un plugin…**.
2. Saisissez un paquet npm, comme `name` ou `name@1.2.3`, ou un dépôt Git, comme `github:owner/repo`.
3. Gardez **Global**, ou choisissez **Projet** pour ce dossier seulement, puis sélectionnez **Ajouter**.

Le code d’un plugin s’exécute avec vos droits à l’intérieur d’OpenCode : n’ajoutez que du code auquel vous faites confiance. Un plugin **Projet** s’exécute chaque fois que ce dossier est ouvert dans OpenCode.

Pour ajouter un plugin local, déclarez-le dans le fichier de configuration d’OpenCode.

Pour en retirer un, ouvrez le menu à côté de son nom et choisissez **Retirer de Global** ou **Retirer de Projet**. Le retrait peut interrompre les conversations qui l’utilisent, et un retrait **Global** touche aussi les autres projets.

## Activer ou désactiver un plugin {#plugins}

Dans **Statut → Plugins**, utilisez l’interrupteur **Global** ou **Projet**. Un réglage de projet l’emporte sur le réglage global.

Le menu à côté d’un plugin installé depuis un paquet propose **Vérifier les mises à jour de …**, puis **Mettre à jour …**. Une mise à jour s’applique à tous les projets qui utilisent le paquet.

Si l’état semble faux, utilisez **Actualiser les contrôles des plugins**. Survoler le nom montre d’où vient le plugin et pourquoi il a échoué.

## Serveurs MCP {#mcp}

1. Ajoutez le serveur à la configuration d’OpenCode, comme le décrit la [documentation MCP d’OpenCode](https://opencode.ai/v2/docs/mcp-servers/).
2. Ouvrez **Statut → Serveurs MCP** et utilisez son interrupteur pour le connecter ou le déconnecter.

Le déconnecter ne supprime ni ne désinstalle le serveur. Les autres clients qui travaillent dans le même dossier voient le changement.

Pour un serveur marqué **Connexion requise**, choisissez **Se connecter** et terminez dans votre navigateur. Pour **Enregistrement client requis**, corrigez la configuration du serveur.

## Joindre des skills {#skills}

Tapez `@` et choisissez un skill pour le joindre à votre prochain message ; retirez-le avant d’envoyer si vous changez d’avis. La liste contient les skills qu’OpenCode trouve pour le dossier de la conversation. Pour en écrire un, voir [les skills d’OpenCode](https://opencode.ai/v2/docs/skills/).

## Commandes personnalisées {#commands}

Tapez `/`, choisissez votre commande et ajoutez ses arguments. Pour en écrire une, voir [les commandes d’OpenCode](https://opencode.ai/v2/docs/commands/). Si un nouveau skill ou une nouvelle commande manque, [rechargez la configuration](opencode.md#maintenance) : cela peut interrompre le travail en cours.
