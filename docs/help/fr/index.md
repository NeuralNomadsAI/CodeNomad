# CodeNomad

CodeNomad est une application pour travailler avec les agents d’OpenCode. Gardez plusieurs projets et conversations ouverts côte à côte, sur votre ordinateur, dans un navigateur ou depuis votre téléphone.

[Télécharger CodeNomad](download.md)

{{tour-video}}

## Obtenir une première réponse {#read-this-first}

1. [Installez CodeNomad](install.md) et ouvrez-le. S’il manque OpenCode, installez-le depuis **Paramètres → OpenCode**.
2. Dans l’onglet vide, choisissez **Parcourir** et le dossier de votre projet.
3. Ouvrez **Paramètres → Fournisseurs** et [connectez un fournisseur de modèles](providers.md#connect).
4. De retour dans le projet, choisissez **Nouvelle session**, puis un modèle sous le champ de message.
5. Écrivez ce que vous voulez et appuyez sur Entrée.

L’agent travaille dans le dossier ouvert : il peut y lire et modifier des fichiers, et y lancer des commandes. Pour approuver d’abord les modifications et les commandes, passez la conversation en mode [Supervisé](permissions.md#conversation-mode).

## Vous utilisez déjà OpenCode ? {#from-opencode}

Ouvrez le même dossier : vos conversations, vos fournisseurs et votre configuration y sont déjà. CodeNomad utilise le même service OpenCode que votre terminal. Une conversation commencée dans l’un continue donc dans l’autre. Il faut OpenCode 2.6.7 ou une version plus récente. Pour choisir l’installation utilisée, voir [Configuration d’OpenCode](opencode.md).

## Trouver ce qu’il vous faut {#explore-by-task}

- **Parler à un agent** : [conversations, modèles, annulation et commandes](conversations.md)
- **Répondre à ses demandes** : [permissions et questions](permissions.md)
- **Vérifier son travail** : [fichiers, modifications et commits](files.md), [aperçu web](browser-sidecars.md)
- **Faire travailler plusieurs agents sans conflit** : [projets et worktrees](projects.md)
- **Retrouver ou nettoyer d’anciennes conversations** : [historique](history.md)
- **Connecter des modèles et des outils** : [fournisseurs](providers.md), [MCP, plugins et skills](integrations.md), [extensions](extensions.md)
- **Adapter CodeNomad** : [paramètres](settings.md), [raccourcis](shortcuts.md), [voix](voice.md)
- **L’installer sur un serveur** : [serveur autonome](server.md), [réseau et TLS](remote-access.md), [sécurité](security.md)
- **Régler un problème** : [dépannage](troubleshooting.md), [signaler un bug](support.md)

## Confier un long travail aux Missions {#missions}

Décrivez le résultat une fois. Un coordinateur découpe le travail en tâches, les confie à d’autres agents et vous rend compte. Une Mission peut être lancée une fois, à heures fixes ou quand quelque chose change dans votre projet. Voir [Missions](missions.md) et [Scénarios](playbooks.md).

## Continuer depuis votre téléphone {#phone-access}

Scannez un QR code pour relier un téléphone, une tablette ou un autre ordinateur au CodeNomad qui tourne sur le vôtre. Vous suivez les conversations, répondez aux questions et envoyez de nouvelles demandes, pendant que le travail reste sur votre ordinateur. Voir [Contrôle à distance](remote-control.md) et [Accès mobile](mobile.md).

## Se repérer dans les longs historiques {#large-histories}

Cherchez dans tout ce qui a été dit dans une conversation ou dans le projet entier, et rejoignez n’importe quel moment avec la chronologie. Voir [Historique](history.md).

## Ce qui continue quand vous fermez {#state-and-scope}

- **Un onglet** : ses conversations continuent. Rouvrez le dossier pour les retrouver.
- **La fenêtre** : les conversations, les Missions et les téléphones connectés continuent.
- **Tout** : choisissez **Paramètres → Info → Dépannage → Arrêter le serveur** pour arrêter aussi le serveur CodeNomad, puis quittez. Les Missions et l’accès depuis le téléphone attendent alors le prochain lancement. OpenCode, lui, continue de tourner.

## Choisir où l’utiliser {#choose-your-client}

- **Application de bureau** : elle fait tout, sur l’ordinateur où se trouvent vos projets.
- **Navigateur** : il se connecte à un ordinateur où tourne CodeNomad, sans rien installer sur le vôtre.
- **Téléphone** : l’[application Android ou iPhone](mobile.md), ou son navigateur, se connecte de la même façon.
