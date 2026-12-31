# Aperçus web et SideCars

Voyez votre application web à côté de la conversation, laissez les agents la tester et ouvrez vos propres outils web dans des onglets.

## Ouvrir un aperçu web {#session-browser}

1. Dans l’en-tête d’une conversation, choisissez **Ouvrir l’aperçu web**.
2. Saisissez une adresse `http` ou `https` dans **URL de l’aperçu**, puis choisissez **Aller**.
3. Si un lien ou un bouton ouvre une page dans le même aperçu, utilisez **Retour** pour revenir à la page précédente. **Fermer l’aperçu** ramène à la conversation. Rouvrir l’aperçu recharge la même adresse.

Sur ordinateur, **Fenêtre flottante** et **Rattacher à la conversation** déplacent la même page sans la recharger. Fermer la fenêtre ferme l’aperçu. Enregistrez vos saisies avant de recharger la page ou de fermer l’aperçu ou son onglet.

CodeNomad Web garde les quatre derniers aperçus ouverts en arrière-plan. Les pages plus anciennes peuvent se recharger à votre retour. **Retour** et **Suivant** peuvent aussi recharger la page active.

### Choisir où ouvrir les liens {#links}

Dans les applications installées, un clic ou un toucher sur un lien d’une conversation ouvre la page ou le fichier dans CodeNomad. Ctrl+clic (Cmd+clic sur Mac) ou le clic du milieu l’ouvre à l’extérieur. Pour inverser les deux, activez **Paramètres → Général → Ouvrir les liens hors de CodeNomad par défaut**. Un clic droit ou un appui long permet de choisir la destination ou de copier le lien. Sur iPhone et iPad, un fichier s’ouvre à l’extérieur par le menu de partage.

Dans CodeNomad Web, le navigateur gère le clic et le clic droit sur les liens web. Le réglage est sans effet ici.

Dans l’aperçu, `localhost` désigne l’ordinateur du projet ; dans votre navigateur, l’appareil que vous utilisez. Pour joindre l’ordinateur du projet, collez l’adresse dans **URL de l’aperçu**.

### Montrer quoi changer {#preview-comments}

Sur ordinateur et dans un navigateur, activez **Mode commentaire**, sélectionnez un élément, écrivez votre remarque et choisissez **Ajouter le commentaire**. Elle s’ajoute à votre brouillon.

### Changer la taille de l’écran {#templates}

Sur ordinateur et dans un navigateur, **Taille du viewport** propose :

- **Viewport responsive** : tout l’espace disponible
- **Viewport bureau (1440 x 900)**
- **Viewport tablette (768 x 1024)** et **Tablette paysage (1024 x 768)**
- **Viewport mobile (390 x 844)** et **Mobile paysage (844 x 390)**

Dans l’application de bureau, avec les tailles mobiles, la page croit aussi avoir affaire à un téléphone. Passer à ces tailles, ou les quitter, la recharge. Dans un navigateur, seule la taille change. Les claviers et les barres système d’un téléphone ne sont pas simulés.

### Détails et limites {#preview-details}

- Si une notification de CodeNomad masque l’aperçu, fermez-la pour retrouver la page.
- Pour un projet situé sur un autre serveur, `localhost` désigne ce serveur, même avec une redirection de port. Les service workers y sont désactivés.
- Sur ordinateur, Android, iPhone et iPad, les sites publics s’ouvrent directement sur votre appareil. La barre d’adresse se met à jour quand vous changez de site.
- Sur Android, iPhone et iPad, les fenêtres de connexion s’ouvrent en plein écran, une à la fois. Si vous changez d’onglet avant l’ouverture, la fenêtre peut répondre à la page même quand ses animations sont en pause. Vous la verrez à votre retour si elle est encore ouverte. La barre affiche l’adresse du site ou celle du projet pour ses propres pages. Fermez la fenêtre pour revenir à la page. Les liens ordinaires vers un nouvel onglet restent dans l’aperçu.
- Dans l’application de bureau, les aperçus partagent les connexions et le stockage des sites entre projets et conversations. Vous déconnecter d’un site dans l’un vous déconnecte dans les autres.
- Depuis un autre appareil, le bouton d’aperçu ouvre la page que l’application CodeNomad affiche pour cette conversation sur l’ordinateur du serveur, s’il y en a une. La page est chargée séparément : ce que vous saisissez d’un côté n’apparaît pas de l’autre, et les connexions ne suivent pas.
- Les adresses avec un nom d’utilisateur ou un mot de passe sont refusées. La caméra, le micro, la géolocalisation et les notifications sont bloqués. Sur ordinateur, les téléchargements vont dans votre dossier Téléchargements sans écraser de fichiers.
- Dans un navigateur, un site qui refuse d’être affiché à l’intérieur d’une autre page doit s’ouvrir dans son propre onglet.
- Sous Linux, l’aperçu de bureau a besoin d’une fenêtre X11, pas d’une fenêtre Wayland.
- Depuis un appareil appairé, les aperçus fonctionnent tant que **Aperçus web** est activé dans **Paramètres → Accès distant → Contrôle à distance** sur l’hôte. C’est le cas par défaut. Gardez privée l’adresse interne d’un aperçu. S’il est désactivé, l’aperçu le dit et **Accès distant** ouvre le réglage.

## Ce que les agents peuvent faire {#signins-automation}

Demandez à un agent de tester votre application, par exemple : « Ouvre http://localhost:3000 et vérifie le formulaire d’inscription. » Il utilise l’aperçu de sa conversation, même pendant que vous travaillez ailleurs. Il faut pour cela l’application de bureau, Android, iPhone ou iPad avec le projet ouvert, et les outils de navigateur d’OpenCode (2.6.7 ou plus récent).

| Action de l’agent | Windows | macOS et Linux | Android, iPhone et iPad |
| --- | --- | --- | --- |
| Ouvrir des pages, les lire, choisir dans des listes déroulantes | Oui | Oui | Oui |
| Remplir ou vider des champs de texte | Oui | Oui | Oui |
| Capturer l’aperçu à sa position de défilement actuelle | Oui | Oui | Oui |
| Cliquer, survoler et faire défiler | Oui | Oui | Oui |
| Appuyer sur des touches | Oui | Non | Non |
| Lire les messages de la console et du réseau | Oui | Non | Non |
| Joindre des fichiers à un formulaire | Oui | Non | Non |
| Exécuter du JavaScript | Oui, sauf sur les pages propres à un serveur distant | Non | Non |

- Sur Android, iPhone et iPad, clics et défilement sont simulés par script : les menus ouverts seulement par le `:hover` CSS restent fermés et certaines pages ignorent ces clics. Les cadres d’un autre site sont hors d’atteinte.
- Une pièce jointe vient de l’ordinateur qui exécute OpenCode : jusqu’à 8 fichiers et 5 Mio au total, avec la permission de les lire.
- Pour garder la page et le formulaire en cours, demandez à l’agent d’afficher l’aperçu sans préciser d’adresse.
- Vous pouvez continuer à écrire dans un autre onglet pendant que l’agent clique, fait défiler la page ou la capture. Sur Mac, vous pouvez laisser une fenêtre flottante au-dessus de CodeNomad. Si le délai expire, vérifiez la page avant de réessayer : l’action a pu avoir lieu.
- Les animations d’un aperçu masqué peuvent s’arrêter entre deux actions de l’agent. Gardez l’aperçu visible pour les suivre en continu. Sur téléphone ou tablette, changer d’application peut aussi suspendre l’aperçu.
- Sur ordinateur, les fenêtres ouvertes par un site ou un agent sont limitées à huit par conversation. Dans un projet sur un autre serveur, cela vaut aussi pour les sites publics. Sur les pages propres à ce serveur, un site peut ouvrir une fenêtre de connexion, mais l’agent reste sur la page principale. Les SideCars gardent une seule vue.
- Sur ordinateur, une fenêtre de connexion peut répondre à un aperçu masqué sans interrompre votre saisie. Revenez dans l’aperçu pour la voir si elle est encore ouverte.
- Sous Windows et Linux, si un site vous demande de confirmer une action de l’agent, revenez dans l’onglet concerné pour répondre dans l’aperçu.
- Un agent utilise l’aperçu de l’onglet d’où vient votre dernier message. Sinon, il préfère celui que vous avez sous les yeux, puis celui qu’il utilise déjà, puis celui de l’ordinateur qui exécute CodeNomad.
- Vous pouvez demander une page sur un autre ordinateur ou téléphone, par exemple votre PC pendant que vous écrivez depuis votre téléphone, ou l’inverse. Le projet doit y être ouvert dans CodeNomad. La page s’y ouvre dans l’aperçu de cette conversation, sans changer la conversation affichée.

## Ajouter un SideCar {#register-sidecar}

Un SideCar est un outil web que vous lancez vous-même, comme un éditeur ou un terminal, et que CodeNomad ouvre dans un onglet.

1. Démarrez l’outil sur l’ordinateur qui exécute CodeNomad, à l’écoute sur `127.0.0.1` et un port.
2. Ouvrez **Paramètres → SideCars**, ou choisissez **SideCars** sous **Parcourir** dans un onglet vide. Saisissez **Nom** et **Port**.
3. Réglez **Protocole** : **HTTPS** est sélectionné, choisissez donc **HTTP** pour un outil simple. Réglez **Mode de préfixe**.
4. Choisissez **Ajouter un SideCar**, puis **Ouvrir l’aperçu**. Par la suite, ouvrez-le depuis le [lanceur de nouvel onglet](projects.md#new-instance-launcher) ou les **Onglets récents**.

N’ajoutez que des outils dont le code vous inspire confiance. Un SideCar n’est pas isolé : sa page peut utiliser CodeNomad avec votre accès connecté. Dans l’application de bureau, un outil du même ordinateur en **HTTP** avec **Retirer le préfixe** s’ouvre à sa propre adresse, sans cet accès.

| Mode de préfixe | Ce que l’outil reçoit pour `/sidecars/<id>/path` |
| --- | --- |
| **Retirer le préfixe** (par défaut) | `/path` |
| **Conserver le préfixe** | `/sidecars/<id>/path`. Réglez le chemin de base de l’outil en conséquence. |

### Détails et limites {#sidecar-details}

- CodeNomad ne démarre ni n’arrête l’outil. Supprimer le SideCar ou fermer son onglet le laisse tourner.
- S’il est injoignable, vérifiez le processus et le port. Si la page s’affiche sans ses styles ou sans mises à jour en direct, vérifiez le chemin de base et le mode de préfixe, puis choisissez **Modifier**.
- Pour utiliser les SideCars depuis d’autres appareils, activez **Ouvrir les SideCars en HTTPS** et utilisez un [navigateur appairé en HTTPS direct](remote-control.md#direct-https). Le [Contrôle à distance](remote-control.md#remote-surface) les bloque.
- Utilisez **Serveur** dans **Paramètres → SideCars** pour gérer ceux d’un autre serveur. Ils s’ouvrent dans des onglets isolés, sans accès à CodeNomad.
- CodeNomad n’envoie jamais ses propres cookies de connexion à l’outil. Les aperçus et les SideCars ne peuvent pas viser les ports de CodeNomad.

## Exemple : OpenVSCode Server {#openvscode}

1. Lancez l’éditeur sur l’ordinateur qui exécute CodeNomad, dans un shell Linux ou macOS :

```sh
docker run -it --init -p 127.0.0.1:8000:3000 -v "${HOME}:${HOME}:cached" -e HOME=${HOME} gitpod/openvscode-server --server-base-path /sidecars/vscode
```

2. Ajoutez un SideCar avec **Nom** `VSCode`, **Port** `8000`, **HTTP** et **Conserver le préfixe**.

Le chemin de base doit être `/sidecars/vscode`, comme dans la commande. Cette commande donne à l’éditeur tout votre dossier personnel ; montez-en un plus petit si cela suffit.

## Exemple : terminal ttyd {#ttyd}

1. Démarrez un terminal sur l’ordinateur qui exécute CodeNomad :

```sh
ttyd --interface 127.0.0.1 --writable --check-origin zsh
```

2. Ajoutez un SideCar avec **Nom** `Terminal`, **Port** `7681`, **HTTP** et **Retirer le préfixe**.

Le terminal a les droits du compte qui a démarré ttyd, et tout programme de cet ordinateur peut s’y connecter. Gardez `--check-origin` : sans cette option, une page web ouverte sur cet ordinateur pourrait aussi s’y connecter. Utilisez un autre shell si vous n’avez pas `zsh`, et protégez votre accès à CodeNomad.
