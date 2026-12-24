# Aperçus navigateur et SideCars

Les aperçus iframe et les SideCars refusent les connexions aux adresses et ports d'écoute de CodeNomad, y compris via des alias DNS. Utilisez le port distinct du serveur de votre application.

## Ouvrir un navigateur de session {#session-browser}

1. Dans la barre d’outils d’une conversation, choisissez **Ouvrir l'aperçu web**.
2. Dans la barre d’outils de l’aperçu, saisissez une adresse `http://` ou `https://` sans identifiants dans **URL de l'aperçu**, puis choisissez **Aller** ou appuyez sur Entrée. Utilisez **Retour**, **Suivant** et **Actualiser** dans la barre d’outils.
3. Choisissez **Fermer l'aperçu** pour revenir à la conversation. Rouvrez l’aperçu dans le même onglet et la même conversation pour charger l’URL enregistrée.

Les service workers restent désactivés dans les aperçus distants.

Cliquer sur un lien `localhost` ou `127.0.0.1` dans une conversation l’ouvre dans le navigateur système, où l’adresse désigne votre appareil. Pour l’afficher sur le serveur du projet, choisissez **Ouvrir l'aperçu web** et saisissez-y l’URL.

Enregistrez vos saisies, y compris les formulaires non envoyés, avant de fermer l’aperçu ou de choisir **L’ouvrir ici**. Le transfert d’un aperçu flottant, un changement de serveur ou la reconnexion d’un aperçu distant peuvent recharger la page.

Sur ordinateur, choisissez **Fenêtre flottante** dans la barre d’outils de l’aperçu pour détacher l’aperçu de la session dans une fenêtre flottante tout en gardant le chat visible dans la fenêtre principale. Choisissez **Rattacher à la conversation** ou le bouton d’aperçu dans l’en-tête de la conversation pour le rattacher ; fermer la fenêtre flottante ferme l’aperçu. Les agents peuvent utiliser l’aperçu même si la fenêtre flottante est réduite. **Mode commentaire** et le sélecteur **Taille du viewport** restent disponibles lorsque l’aperçu est rattaché. Le détachement et le rattachement conservent la page en cours, les formulaires non envoyés, les fichiers sélectionnés et l’onglet de l’agent.

Si la restauration au démarrage est activée, sélectionner un onglet dont l’aperçu était ouvert peut recharger la page dès que la conversation se reconnecte. CodeNomad conserve la position dans l’historique et jusqu’à 64 URL par session, dans la limite de l’espace partagé par la fenêtre. Enregistrez vos formulaires avant de fermer la page : elle sera rechargée à neuf.

L’aperçu distant passe par le serveur du projet et affiche l’URL de l’application. Fermer l’aperçu ou l’onglet, déconnecter le serveur ou quitter ferme la page. Les saisies non enregistrées sont perdues. Gardez les adresses internes privées.

Fermer l’aperçu conserve l’adresse et l’historique de cette session sur ce serveur. Fermer l’onglet pendant que l’aperçu est ouvert les efface, sauf si un autre onglet a aussi sélectionné cet aperçu. Si une adresse enregistrée n’est associée à aucun serveur, saisissez-la à nouveau sur le serveur voulu.

**Ouvrir l'aperçu web** reste visible dans une conversation active. L’accès aux aperçus distants dépend de la politique de l’hôte.

Sur ordinateur, les aperçus distants se comportent comme les aperçus locaux : menus contextuels, presse-papiers, glisser de liens et téléchargements fonctionnent, ainsi que l’impression et les dialogues de page sous Windows et Linux. Une adresse interne copiée depuis un lien ou imprimée avec une page ne s’ouvre que sur cet ordinateur, tant que l’aperçu est ouvert. Caméra, micro, position et notifications restent refusés. Enregistrez le travail de la page avant de fermer.

Pour le contrôle à distance, **Aperçus web** est activé par défaut dans **Paramètres → Accès distant → Contrôle à distance** sur l’hôte. Le désactiver bloque l’accès et met fin aux aperçus actifs et à leurs WebSockets. Le bouton **Ouvrir l'aperçu web** reste visible. Se déconnecter d’un navigateur appairé efface son cookie d’appareil et révoque l’accès aux aperçus pour cet appareil. Vous pouvez aussi couper l’accès de l’appareil avec [**Révoquer** sur l’hôte](remote-control.md#paired-devices).

## Connexions partagées et limites d’automatisation {#signins-automation}

Le redémarrage automatisé du bureau (`codenomad.act`, `restart`) relance le même exécutable avec le profil et la configuration inspectés. Il réinspecte la fenêtre d’origine si elle est restaurée ; sinon, il signale son absence sans inspecter d’autre fenêtre. Une inspection réussie pendant la reconnexion reste prioritaire.

Si le redémarrage est annulé, listez les fenêtres ouvertes avec `codenomad.inspect` et `targets: true`, puis inspectez la fenêtre voulue avec son `target`.

Les aperçus natifs partagent cookies, connexions et stockage de site entre projets/sessions dans le même moteur de bureau et périmètre profil/configuration, séparément du moteur de rendu de confiance CodeNomad. Se déconnecter d’un site dans un aperçu affecte les autres qui utilisent ce stockage. Documents, formulaires, stockage de session, historiques de navigation et rattachements d’automatisation appartiennent à chaque session.

Chaque fenêtre de bureau accepte au plus un aperçu natif par session. Si un onglet en double affiche **Aperçu ouvert dans un autre onglet**, choisissez **Y aller** pour le retrouver ou **L’ouvrir ici** pour le déplacer vers cet onglet. Sur le même serveur, un aperçu direct ancré conserve la page en cours. Un aperçu flottant se rouvre ancré à l’adresse enregistrée. Fermer l’onglet propriétaire ferme la page et libère l’aperçu pour un autre onglet.

Si plusieurs fenêtres ont un aperçu de la même session, l’automatisation privilégie d’abord une page disponible, puis un aperçu actif, puis la fenêtre qu’elle a utilisée en dernier.

Tant que le projet est connecté dans l’application de bureau, ses agents peuvent ouvrir l’aperçu de leur session, y naviguer et en prendre un instantané avec les outils de navigateur d’OpenCode (2.6.7 ou ultérieur). L’aperçu conserve la même page quand vous changez de projet ou de conversation. Sous Windows, la saisie et la capture PNG fonctionnent aussi en arrière-plan ; si WebView2 refuse une opération sur un aperçu masqué, affichez l’aperçu et inspectez la page avant de réessayer. Dans un aperçu local, `localhost` désigne cet ordinateur, même si OpenCode tourne dans WSL. L’aperçu d’un projet distant enregistré passe par le serveur de ce projet : `localhost` y désigne le serveur distant.

L’agent prend un instantané avant d’agir sur l’aperçu ou de le capturer. Si l’aperçu change, la commande s’arrête au lieu de viser un autre aperçu.

Sous Windows, un agent peut joindre des fichiers à un formulaire dans l’aperçu intégré avec `browser.files.upload`, sans ouvrir le sélecteur de fichiers. L’outil accepte jusqu’à huit fichiers de la machine où tourne OpenCode (5 Mio au total) et nécessite l’autorisation de les lire.

| Client | Implémentation de l’aperçu | Automatisation navigateur par agent | Préréglages mobiles |
| --- | --- | --- | --- |
| Bureau Windows | Aperçu intégré WebView2 ; téléchargements, dialogues et impression | Ouverture, navigation, instantané, saisie native, capture PNG et envoi de fichiers via un champ. JavaScript (`browser.evaluate`) est disponible dans les aperçus directs. | Émulation d’identité Android/Chromium, tactile et densité de pixels |
| Bureau macOS et Linux | Aperçu intégré WKWebView (macOS) ou WebKitGTK (Linux, fenêtre X11 requise) ; téléchargements ; dialogues et impression sous Linux | Ouverture, navigation, instantané et sélection par script. Pas d’entrée native à la souris ou au clavier, de capture PNG, d’envoi de fichiers ni d’évaluation JavaScript. | Identité mobile WebKit et viewport CSS ; limites natives de densité/saisie |
| Application Android | Aperçu intégré Android WebView | Aucune cible locale de bureau | S’adapte à la zone d’aperçu disponible |
| Navigateur web / vue distante | Iframe de repli | Aucune cible locale de bureau | Dimensions seules |

Activez le **Mode commentaire** dans la barre d’outils de l’aperçu (disponible dans les aperçus de bureau et web), sélectionnez un élément sur la page, saisissez votre note, puis choisissez **Ajouter le commentaire** pour l’insérer dans le brouillon de la conversation. Pour les sites bloquant l’iframe dans une vue navigateur, ouvrez-les dans un navigateur externe.

Sur ordinateur, les nouveaux onglets s’ouvrent dans le même aperçu. **Retour** revient à la page précédente. Dans un aperçu Web direct, les popups comme les fenêtres de connexion ainsi que les URL supplémentaires ouvertes par un agent s’ouvrent dans des fenêtres enfants flottantes séparées (jusqu’à huit par session), chacune avec son propre identifiant d’onglet navigateur : la page d’origine conserve les champs saisis. Fermer l’aperçu principal ferme ses fenêtres enfants. Les aperçus distants et les SideCars restent dans une vue unique. Sous Windows, les popups et nouveaux onglets déclenchés par un site exigent une action de l’utilisateur.

Les adresses saisies/restaurées acceptent HTTP(S) sans identifiants ; les sites peuvent aussi ouvrir des documents vierges et blob de même origine. Les schémas de fichiers et applicatifs sont bloqués. Sur ordinateur, les téléchargements vont dans le dossier de téléchargements, conservent les fichiers existants et s’ouvrent manuellement. Sur Android, les aperçus distants bloquent les téléchargements ; un aperçu sans restriction confie les URL admissibles au système. Caméra, microphone, localisation et notifications sont refusés ; les permissions classifiées demandent un consentement, les requêtes inconnues affichent une erreur. Sous Windows et Linux, les aperçus gèrent les dialogues de page `alert`, `confirm` et `prompt` ainsi que l’impression.

Enregistrez le travail de la page avant de fermer ou recharger la fenêtre CodeNomad qui l’héberge.

## Choisir parmi six modèles de zone d’affichage {#templates}

1. Ouvrez le déclencheur compact **Taille du viewport** dans la barre d’outils de l’aperçu (affiché sous la forme d’une icône d’appareil et d’un chevron).
2. Sélectionnez un préréglage au pointeur ou avec les flèches et Entrée (`Escape` ferme la liste et rend le focus au sélecteur). Choisissez le préréglage portrait ou paysage selon l’orientation voulue.
3. Sur les aperçus de bureau, attendez-vous à un rechargement lors de l’entrée, du changement ou de la sortie de l’émulation mobile.

- **Viewport responsive** utilise l’espace d’aperçu disponible.
- **Viewport bureau (1440 x 900)**
- **Viewport tablette (768 x 1024)**
- **Tablette paysage (1024 x 768)**
- **Viewport mobile (390 x 844)**
- **Mobile paysage (844 x 390)**

Sous Windows, les préréglages mobiles appliquent à l’aperçu son identité Android/Chromium, l’orientation, le tactile et une densité DPR de 2,75. Sous macOS et Linux, ils appliquent l’identité mobile WebKit et ajustent la zone CSS indépendamment du zoom de l’application, avec les limites natives de densité et de saisie. Sur les trois systèmes, la page se recharge à l’activation, au changement ou à la désactivation de l’émulation mobile. Dans l’iframe du navigateur, seules les dimensions changent. Ces préréglages donnent des repères de mise en page, indépendamment du clavier, des barres système et des réglages de texte du mobile. Enregistrez le travail dans la page avant de changer de préréglage.

## Enregistrer un SideCar {#register-sidecar}

1. Démarrez l’outil web séparément sur l’hôte backend CodeNomad, en écoute sur `127.0.0.1:<port>`.
2. Ouvrez **Paramètres → SideCars**. Saisissez **Nom** et **Port** ; vérifiez le **Chemin de base** dérivé (`/sidecars/<id>`).
3. Réglez **Protocole** selon le service amont et choisissez **Mode de préfixe**.
4. Choisissez **Ajouter un SideCar**, puis **Ouvrir l’aperçu** à côté du service en cours d’exécution. [onglets de projet](projects.md#open-project).

Les SideCars apparaissent dans les **Onglets récents** de l’appareil qui les a ouverts, même s’ils sont hébergés sur un serveur enregistré.

| Choix | Effet exact |
| --- | --- |
| HTTPS (défaut du formulaire) | CodeNomad se connecte à l’amont via `https://127.0.0.1:<port>`. |
| HTTP | CodeNomad joint le service sur `http://127.0.0.1:<port>`. La connexion publique de CodeNomad conserve son propre réglage TLS. |
| Retirer le préfixe (défaut) | `/sidecars/<id>/path` est transmis à l’amont comme `/path`. |
| Conserver le préfixe | `/sidecars/<id>/path` est transmis à l’amont inchangé. Configurez le chemin de base du service pour correspondre. |

L’enregistrement est une configuration serveur partagée par ses clients ; il n’installe ni ne démarre le service. Le port est sur l’hôte du backend, pas votre portable ou téléphone. Retirer l’enregistrement n’arrête pas le processus lancé séparément. Fermer son onglet ne l’arrête pas non plus.

Si le service est inaccessible, vérifiez le processus et le port sur le serveur. Si le HTML se charge mais que les ressources ou les WebSockets échouent, vérifiez le chemin de base de l’outil et le mode de préfixe. Dans **Paramètres → SideCars**, choisissez **Modifier** sur la ligne du SideCar existant pour corriger son enregistrement. Laissez le service en amont à l’écoute sur le bouclage. Les applications SideCar peuvent exposer un terminal ou des fichiers avec les droits du compte serveur ; assurez-vous de pouvoir faire confiance à leurs utilisateurs et à leur configuration.

Un SideCar est une extension de confiance de CodeNomad, pas un aperçu en bac à sable : sa page s’exécute avec l’origine même de CodeNomad, si bien que ses scripts peuvent utiliser CodeNomad avec votre accès connecté. N’enregistrez que des services dont vous jugez le code fiable. CodeNomad ne transmet pas ses propres cookies de connexion au service, tandis que les cookies propres au service sont conservés.

Par défaut, les pages SideCar (`/sidecars/`) et leurs WebSockets passent par le bouclage de l’hôte. Pour les ouvrir depuis un autre appareil, activez **Ouvrir les SideCars en HTTPS** dans **Paramètres → SideCars** sur l’hôte et utilisez un [navigateur appairé en HTTPS direct](remote-control.md#direct-https). Le [tunnel de contrôle à distance](remote-control.md#remote-surface) bloque ces pages et WebSockets. Les appareils appairés gardent accès à l’API d’enregistrement (`/api/sidecars`). Les aperçus web (`/previews/`) utilisent leurs propres jetons d’accès et restent disponibles tant qu’ils sont activés.

Dans un onglet vide, **Parcourir → SideCars** ouvre les paramètres sur la machine principale. Utilisez **Serveur** pour changer de machine et y ajouter, modifier ou supprimer des SideCars. Les SideCars distants s’ouvrent dans des onglets d’aperçu isolés, sans accès à CodeNomad ni à ses cookies.

## Recette OpenVSCode Server {#openvscode}

1. Sur l’hôte backend, lancez Docker avec le service lié à la boucle locale :

```sh
docker run -it --init -p 127.0.0.1:8000:3000 -v "${HOME}:${HOME}:cached" -e HOME=${HOME} gitpod/openvscode-server --server-base-path /sidecars/vscode
```

2. Enregistrez **Nom** `VSCode`, **Port** `8000`, **Protocole** `HTTP`, **Mode de préfixe** **Conserver le préfixe**.
3. Vérifiez que le chemin de base affiché est `/sidecars/vscode`, puis ouvrez le SideCar.

Cette recette shell monte votre dossier personnel dans le conteneur ; utilisez un montage plus restreint si l’éditeur ne doit accéder qu’à cela. Le `--server-base-path` du service doit correspondre exactement à l’enregistrement. Arrêtez le conteneur séparément une fois terminé ; supprimer le SideCar ne le retire pas, ni ses fichiers.

## Recette de terminal ttyd {#ttyd}

1. Sur l’hôte backend, démarrez un terminal shell modifiable lié à la boucle locale :

```sh
ttyd --interface 127.0.0.1 --writable zsh
```

2. Enregistrez **Nom** `Terminal`, **Port** `7681`, **Protocole** `HTTP`, **Mode de préfixe** **Retirer le préfixe**.
3. Ouvrez le SideCar au chemin de base `/sidecars/terminal` affiché.

Le terminal utilise les privilèges du compte qui a démarré ttyd. Choisissez un autre shell si `zsh` est indisponible. Utilisez le port réel si vous avez changé celui par défaut de ttyd, et arrêtez ttyd séparément une fois terminé. Authentifiez et protégez l’accès à CodeNomad ; un terminal modifiable n’est pas un bac à sable.
