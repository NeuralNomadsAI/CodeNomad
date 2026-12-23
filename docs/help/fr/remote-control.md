# Contrôle à distance

Le Contrôle à distance permet à un navigateur ou client de bureau appairé d’utiliser votre backend CodeNomad actif sans ouvrir de port réseau entrant. Il ne nécessite ni mot de passe serveur, ni `--host` hors boucle locale, ni VPN. C’est un chemin d’accès distinct des [connexions directes](remote-access.md).

## Serveur sans écran {#headless-server}

```sh
codenomad-rs serve --remote-control
```

Utilisez `codenomad-rs` comme dans l’exemple s’il figure dans le `PATH`. Si vous avez extrait l’archive vous-même, exécutez plutôt `./codenomad-rs` sous macOS ou Linux, ou `.\codenomad-rs.exe` dans PowerShell, depuis le dossier extrait.

Au démarrage, le lien d’appairage à usage unique et son code QR s’affichent lorsque la sortie standard est un terminal. Sinon, le serveur indique la commande à exécuter dans un terminal. Pour créer un nouveau lien par appareil, exécutez `codenomad-rs pair` dans un terminal sur l’hôte, sous le compte du serveur. Reprenez la configuration de `serve`, y compris `--config <path>` ou `CLI_CONFIG` s’ils sont utilisés.

Pour un serveur sans écran sur un réseau local sans tunnel, voir [Serveur sans écran sur un réseau local](remote-access.md#headless-local-network). Tant qu’un tunnel est actif, `pair` utilise le tunnel par défaut et `pair --address <address>` crée un lien HTTPS direct. Les invitations (`--invite`, `--invites`, `--revoke-invite`) exigent un tunnel actif.

Exécutez `./codenomad-rs pair --invite --name Ada` dans un terminal pour créer une invitation nommée.

### Inviter quelqu’un {#invite-someone}

Une invitation appaire un appareil via le tunnel et reste valable sept jours par défaut (`--days N` : de 1 à 30). Partagez le lien en privé, comme un mot de passe. La personne invitée peut scanner le QR code ou coller le lien dans CodeNomad. Si 32 appareils sont déjà appairés, révoquez l’accès de l’un d’eux avant d’utiliser l’invitation.

Utilisez `pair --invites` pour voir quelles invitations ont été utilisées et quand. Utilisez `pair --revoke-invite Ada` pour révoquer une invitation ; ajoutez `--with-devices` pour révoquer aussi l’accès de l’appareil qu’elle a appairé.

## Démarrer et appairer {#start-and-pair}

1. Sur l’hôte, ouvrez **Paramètres → Accès distant**.
2. Choisissez **Démarrer le contrôle à distance**. Attendez **Prêt pour les connexions distantes** ; la première utilisation peut demander du temps pour provisionner l’identité de tunnel et le certificat. Choisissez **Arrêter le contrôle à distance** pendant **Connexion en cours…** pour annuler le démarrage.
3. Sous **Connecter un autre appareil**, scannez le QR code ou choisissez **Copier le lien**, puis ouvrez ce lien à usage unique sur l’appareil voulu.
4. Conservez les données de site du navigateur appairé. Rouvrez l’adresse du tunnel pour vous reconnecter tant que le backend est actif.

Le lien est valable **cinq minutes** et réussit **une seule fois**. Traitez-le comme un identifiant : quiconque le consomme peut devenir un appareil appairé. Le code se trouve dans le fragment d’URL, pas dans la chaîne de requête. **Créer un nouveau lien d’appairage** invalide immédiatement le lien inutilisé précédent. La fermeture du backend annule le lien d’appairage en attente ; l’arrêt et une panne du tunnel annulent un lien de tunnel.

Sur un autre CodeNomad de bureau, collez le lien d’appairage dans **Paramètres → Serveurs → Adresse ou lien du serveur**.

Pour refaire l’appairage, collez le nouveau lien dans le formulaire de connexion du serveur ou du projet.

## Ajouter un appareil depuis un appareil appairé {#add-device-from-paired-one}

1. Sur le nouvel appareil, ouvrez l’adresse de Contrôle à distance ou une [adresse HTTPS directe vérifiée](#direct-https) dans un navigateur, ou saisissez-la dans CodeNomad sous **Parcourir → Adresse ou lien du serveur**. Choisissez **Demander l’accès**. Sur l’écran de première connexion de CodeNomad, utilisez **Adresse ou lien du serveur**.
2. Pour approuver ou refuser une demande, utilisez CodeNomad sur l’hôte (application de bureau ou interface web locale en boucle locale) ou sur un appareil appairé et connecté à la même adresse. Ouvrez **Paramètres → Accès distant → Appareils appairés**. Dans **Demande d’accès d’un appareil**, saisissez le **Code d’approbation** affiché sur le nouvel appareil et choisissez **Approuver**. Choisissez **Refuser** pour rejeter la demande. Pour un serveur enregistré, sélectionnez-le dans **Parcourir** avant d’ouvrir les paramètres.

Seuls l’hôte ou un appareil appairé sur la même connexion peuvent approuver la demande : les approbateurs distants doivent utiliser le même tunnel ou la même adresse HTTPS directe que l’appareil demandeur. La demande expire au bout de trois minutes. Choisissez **Annuler** sur la page d’appairage ou dans CodeNomad pour retirer une demande en attente. Gardez CodeNomad ouvert sur l’hôte ou sur un appareil appairé pour voir la notification dans l’application.

## Appairer en HTTPS direct {#direct-https}

Les appareils peuvent s’appairer directement sur le réseau local ou via Tailscale, même si le tunnel est arrêté. Collez le lien dans CodeNomad ou scannez le QR code dans CodeNomad sur Android ou iOS. CodeNomad vérifie le certificat généré à partir du lien. Si le certificat change, refaites l’appairage avec un nouveau lien. Pour un serveur enregistré, sélectionnez-le dans **Parcourir** et collez le lien dans **Nouveau lien d’appairage**. Le navigateur affiche un avertissement s’il ne fait pas confiance au certificat. [Les alias DNS et proxys inverses configurés](remote-access.md#upgrading) utilisent un [TLS de confiance](remote-access.md#tls).

Pour conserver plusieurs appairages dans un même profil de navigateur, utilisez des noms d’hôte différents. Les cookies sont partagés entre les ports d’un même nom d’hôte : un appairage sur un autre port remplace donc le cookie d’appairage précédent de ce navigateur.

1. Sur l’hôte, ouvrez **Paramètres → Accès distant → Contrôle à distance**.
2. Sous **Appairage HTTPS direct**, sélectionnez l’adresse dans **Adresse HTTPS**. L’adresse réseau recommandée apparaît en premier si elle est disponible. Choisissez **Créer un lien d’appairage HTTPS**.
3. Sous **Connecter un autre appareil**, scannez le QR d’appairage ou ouvrez le lien sur l’appareil voulu.

Sur un serveur sans écran, exécutez plutôt `codenomad-rs pair` (ou `codenomad-rs pair --address <address>`) dans un terminal sur l’hôte ; voir [Serveur sans écran sur un réseau local](remote-access.md#headless-local-network).

Le lien suit les mêmes règles de cinq minutes et d’usage unique, et remplace tout lien inutilisé ; les codes erronés répétés sont limités.

Un tel appareil se connecte uniquement par son adresse HTTPS, jamais par le tunnel, et **Appareils appairés** affiche cette adresse sous son nom. Arrêter le Contrôle à distance n’annule pas le lien et ne déconnecte pas ces appareils ; **Révoquer**, 30 jours sans utilisation, la limite de 32 appareils ou le retrait de l’adresse de la configuration mettent fin à leur accès. Le HTTPS direct exige un appareil appairé. Si son identifiant expire, est révoqué ou est effacé avec les données du site, appairez-le à nouveau avec un nouveau lien.

Voir les [fonctions disponibles](#remote-surface), dont l’exception HTTPS directe pour le contenu SideCar. L’appairage ne donne aucun privilège de boucle locale, même via un proxy sur l’hôte.

## Gérer les appareils appairés {#paired-devices}

1. Sur l’hôte, revenez à **Paramètres → Accès distant → Contrôle à distance**.
2. Vérifiez **Appareils appairés** et leur heure **Dernière activité**. Les applications natives transmettent le nom de l’appareil ou de l’ordinateur, les navigateurs utilisent la plateforme et le navigateur comme `iPhone · Safari`, et **Renommer** permet de modifier le nom de n’importe quel appareil appairé.
3. Choisissez **Révoquer** pour un appareil qui ne doit plus se connecter. Si **Révocation en attente** s’affiche, choisissez de nouveau **Révoquer** avant de redémarrer l’hôte.

La révocation termine les connexions HTTP/SSE actuelles de cet appareil ainsi que son accès futur. Appairez-le à nouveau avec un nouveau lien pour rétablir l’accès. Un appareil expire après **30 jours sans utilisation**. À la **limite de 32 appareils**, un lien d’appairage standard remplace l’appareil vu le moins récemment et ferme ses connexions. Révoquez l’accès d’un appareil avant d’utiliser une invitation ou d’approuver un nouvel appareil.

Effacer les données de site, changer de profil navigateur ou utiliser la navigation privée peut nécessiter un nouvel appairage.

La modification du mot de passe local ne révoque pas les appareils appairés. **Arrêter le contrôle à distance** déconnecte le tunnel mais conserve la liste ; utilisez **Révoquer** pour retirer l’accès.

### Réappairer sans perdre sa place {#re-pair}

1. Si le navigateur affiche **Appairer à nouveau cet appareil**, gardez la page ouverte. Dans l’application, ouvrez le formulaire de connexion depuis la ligne du serveur enregistré ou du projet.
2. Sur l’hôte, choisissez **Créer un nouveau lien d’appairage** pour le tunnel. Pour HTTPS direct, sélectionnez l’**Adresse HTTPS** d’origine sous **Appairage HTTPS direct**, puis choisissez **Créer un lien d’appairage HTTPS**.
3. Ouvrez le lien dans le même profil de navigateur, puis revenez à la page en attente. Elle revérifie la connexion automatiquement lorsqu’elle reprend le focus ou redevient visible ; **Vérifier la connexion** permet aussi de vérifier manuellement. Dans le formulaire de connexion du serveur enregistré, collez le lien dans **Nouveau lien d’appairage** et choisissez **Se connecter**. Si l’application Android ou iOS affiche **Adresse ou lien du serveur**, vous pouvez aussi scanner le nouveau code QR avec le bouton à côté de ce champ.

La récupération préserve la page ouverte et les brouillons ; elle ne rejoue pas une action échouée. Vérifiez si un envoi, une réponse ou une suppression a pris effet avant de réessayer.

## Disponibilité et durée de vie {#lifetime}

| Action/état | Effet |
| --- | --- |
| Démarrer le contrôle à distance | Connecte ce backend et mémorise le choix pour les prochains lancements. |
| Fermer le navigateur distant | N’arrête pas le backend hôte et ne révoque pas l’appareil. |
| Arrêter le contrôle à distance | Déconnecte l’accès par le tunnel et efface la reprise automatique au lancement ; conserve les appareils enregistrés. |
| Arrêt du backend, ou **Fichier → Quitter complètement** sur ordinateur | Le Contrôle à distance passe hors ligne. Le service OpenCode partagé peut rester actif, mais ne peut pas servir cette interface via un backend arrêté. |
| Relance après activation du contrôle à distance | Reconnexion en arrière-plan. Pour un serveur sans interface, utilisez les [commandes d’appairage dans un terminal](#headless-server). |

Utilisez un seul serveur par dossier de configuration pour la reprise automatique. Fermer les fenêtres de bureau laisse le contrôle à distance disponible. Pour l’utiliser sans l’application de bureau, lancez un [serveur autonome](server.md) géré séparément.

## Surfaces disponibles et indisponibles {#remote-surface}

Les appareils appairés peuvent utiliser les API ordinaires de projet/conversation, envoyer des prompts, inspecter les fichiers et répondre aux permissions/Forms sous les mêmes contrôles de propriété. L’appairage donne un accès puissant, pas un lien de partage en lecture seule. Il n’accorde jamais les privilèges de boucle locale, même si le tunnel transfère le trafic en interne sur l’hôte.

| Surface | Via le Contrôle à distance |
| --- | --- |
| Interface authentifiée normale, espaces de travail, conversations et SSE | Disponible à un appareil appairé. |
| Connexion par mot de passe, changements de mot de passe, initialisation locale par jeton | Uniquement via la boucle locale de l’hôte. Les appareils s’authentifient par appairage. |
| État du Contrôle à distance | Les appareils appairés peuvent consulter l’état, la liste des appareils et les demandes d’accès en attente sur leur tunnel ou leur adresse HTTPS directe. Le démarrage et l’arrêt, la création de liens d’appairage et la révocation d’appareils nécessitent un accès à l’hôte. |
| Serveurs enregistrés et relais | Les clients appairés peuvent utiliser et gérer les serveurs enregistrés sur l’hôte si la fonctionnalité et les capacités de l’hôte le permettent. Voir [serveurs enregistrés](remote-access.md#saved-servers). |
| Administration d’un serveur appairé | Depuis CodeNomad Desktop, sélectionnez un serveur appairé dans **Paramètres → Info**, **Paramètres → OpenCode**, **Paramètres → Accès distant** ou **Paramètres → Fichiers de configuration** pour consulter les journaux OpenCode, gérer les appareils appairés (liens d’appairage, renommage, révocation et aperçus, sans arrêter le tunnel), modifier les fichiers de configuration OpenCode ou lancer **Mettre à jour le serveur** sur un serveur autonome. Un navigateur appairé peut ouvrir **Paramètres → OpenCode** pour son propre serveur ; les autres contrôles restent bloqués. |
| Redémarrage du serveur | Depuis un téléphone, un navigateur ou un autre PC connecté au serveur, **Paramètres → Info → Redémarrer le serveur** le redémarre et déconnecte brièvement tous les appareils. |
| Arrêt du serveur | Depuis un téléphone, un navigateur ou un autre PC connecté au serveur, **Paramètres → Info → Arrêter le serveur** l’arrête après confirmation et déconnecte tous les appareils. Relancez CodeNomad sur l’ordinateur du serveur. |
| Fenêtres distantes de bureau et leur proxy | Réservés à l’hôte (`/api/remote-proxy/`). |
| Pages SideCar et WebSockets (`/sidecars/`) | Le tunnel bloque les deux. Un navigateur appairé en HTTPS direct peut y accéder si l’hôte active [**Ouvrir les SideCars en HTTPS**](browser-sidecars.md#register-sidecar) dans **Paramètres → SideCars**. |
| Enregistrement SideCar (`/api/sidecars`) | Disponible aux appareils appairés et aux clients locaux. |
| Contenu des aperçus web | [Ouvrir un navigateur de session](browser-sidecars.md#session-browser) |
| Pont d’automatisation | Utilisez l’écoute HTTP de bouclage de l’hôte pour `/api/opencode-plugin/`. |
| Mises à niveau WebSocket | Disponibles pour les aperçus web et, sur les appareils appairés, pour les [conversations vocales en direct](voice.md#conversation). |

## Relais et confidentialité {#relay-privacy}

CodeNomad utilise [OpenTunnel](https://github.com/anomalyco/opentunnel) et réserve une route aléatoire sur l’identité de tunnel par défaut partagée de la machine.

TLS se termine dans le backend CodeNomad. Le relais transfère du texte chiffré et ne peut pas lire le contenu applicatif, mais peut observer les noms d’hôte, horaires de connexion et volumes de trafic. Le certificat/la clé privée du tunnel restent sur l’hôte. Protégez le stockage du tunnel et la configuration CodeNomad comme des identifiants ; une adresse impossible à deviner n’est pas une autorisation.

`CODENOMAD_REMOTE_CONTROL_API` sélectionne une API OpenTunnel auto-hébergée ; non définie, elle utilise le service hébergé. Cela change le déploiement du tunnel, pas les exigences d’appairage ni les surfaces bloquées. Voir [Sécurité](security.md) pour le traitement des identifiants et diagnostics.

## Politique de l’administrateur {#administrator-policy}

Définissez `CODENOMAD_REMOTE_CONTROL=disabled` à l’échelle de la machine, puis redémarrez CodeNomad pour désactiver le tunnel, l’appairage et l’accès des appareils appairés, aussi bien par le tunnel qu’en HTTPS direct. Les réglages affichent **Désactivé par l’administrateur**. Les appareils déjà appairés restent listés pour révocation. Une valeur absente ou vide n’applique aucune politique. Pour une valeur non vide, le serveur retire les espaces aux extrémités, puis compare le résultat à `disabled` sans tenir compte de la casse. Toute valeur qui échoue à cette comparaison, y compris une valeur composée uniquement de blancs, empêche le démarrage du serveur. Sur ordinateur, redémarrez avec **Fichier → Quitter complètement** : fermer les fenêtres laisse le serveur actif.

## Pont Telegram {#telegram-bridge}

Le pont Telegram natif relie les fils du Fil direct dans les deux sens entre CodeNomad et vos conversations Telegram jumelées.

Utilisez **un bot Telegram dédié par hôte CodeNomad**, distinct de tout autre bot ou relais Telegram : Telegram n’autorise qu’un seul consommateur `getUpdates` actif par jeton de bot, et garder ce bot séparé évite tout conflit de routage.

1. Sur l’hôte ou un appareil appairé, ouvrez **Paramètres → Accès distant → Telegram**.
2. Choisissez **Ouvrir BotFather** pour créer un bot dédié avec `/newbot` (ou réutilisez un bot dédié existant), collez le jeton dans **Jeton du bot**, puis choisissez **Vérifier et enregistrer**. CodeNomad vérifie le jeton auprès de Telegram avant de l’enregistrer (protégé par Windows DPAPI sous Windows, par le Trousseau de session sous macOS ou par des permissions fichier `0600` réservées au propriétaire sous Linux) et efface immédiatement le champ.
3. Choisissez **Créer un code d'appairage**, puis scannez le code QR, choisissez **Ouvrir dans Telegram**, ou envoyez la commande `/pair <CODE>` générée à votre bot depuis un compte Telegram personnel. Chaque code expire après **dix minutes**, autorise **dix tentatives** et ne réussit qu’**une seule fois**.
4. Dans **Fils directs reliés**, choisissez un **Fil direct**, laissez **Créer un sujet Telegram dédié** activé pour isoler chaque agent dans son propre sujet privé nommé, puis choisissez **Relier le fil**. Utilisez **Envoyer un test** pour vérifier la réception et **Ouvrir le sujet** pour ouvrir directement ce sujet dans Telegram ; le pont affiche **Prêt** une fois relié et actif.
5. Facultatif : ouvrez **Avancé** pour mettre en pause ou activer le pont, activer **Refléter automatiquement les nouveaux fils directs**, choisir un **Chat par défaut**, gérer les conversations jumelées, **Remplacer le jeton** ou supprimer le bot.

Chaque conversation jumelée n’accepte de réponses que de l’utilisateur Telegram ayant validé son code de jumelage. Les réponses dans un sujet dédié, les réponses directes (swipe) et les boutons de choix reviennent vers la session propriétaire ; les réponses croisées entre sujets et les messages simples ambigus échouent en sécurité tant que vous ne répondez pas à un message précis.

Répondez à la question d’un agent depuis Telegram avec ses boutons ou en écrivant un message ; une question avec un lien ou des champs conditionnels vous invite à ouvrir CodeNomad. Les permissions et jalons humains Wayfinder restent dans CodeNomad et ne peuvent pas être validés depuis Telegram. Ouvrez **Avancé** puis choisissez **Désappairer** sur une conversation ou **Supprimer le bot** pour révoquer l’accès immédiatement.

## Pont Discord {#discord-bridge}

Le pont natif Discord reflète de façon bidirectionnelle les fils du Fil direct entre CodeNomad et des messages privés ou salons privés Discord appairés via Discord Gateway v10, sans aucun point de terminaison webhook public.

1. Sur l’hôte ou un appareil appairé, ouvrez **Paramètres → Accès distant → Discord**.
2. Choisissez **Ouvrir le portail développeur Discord** pour créer un bot Discord dédié, collez son jeton dans **Jeton du bot**, puis choisissez **Vérifier et enregistrer**. CodeNomad vérifie le jeton auprès de Discord avant de l’enregistrer (Windows DPAPI, trousseau de session macOS ou permissions `0600` sous Linux) et vide immédiatement le champ.
3. Choisissez **Créer un code d'appairage**, copiez la commande `!pair <CODE>` générée avec **Copier la commande**, puis envoyez-la en message privé ou dans un salon privé avec le bot. Chaque code expire après **dix minutes**, autorise **dix essais** et ne sert **qu’une fois**.
4. Sous **Fils directs reliés**, choisissez un **Fil direct**, puis **Relier le fil**. Utilisez **Envoyer un test** pour vérifier la remise ; le pont affiche **Prêt** une fois relié et actif.
5. Facultatif : ouvrez **Avancé** pour mettre en pause ou activer le pont, activer **Refléter automatiquement les nouveaux fils directs**, choisir un **Salon par défaut**, gérer les salons appairés, **Remplacer le jeton** ou choisir **Supprimer le bot**.

Répondez à la question d’un agent depuis Discord avec ses boutons ou en écrivant un message ; une question avec un lien ou des champs conditionnels vous invite à ouvrir CodeNomad. Les permissions et jalons humains Wayfinder restent dans CodeNomad et ne peuvent pas être validés depuis Discord. Ouvrez **Avancé** puis choisissez **Désappairer** ou **Supprimer le bot** pour révoquer l’accès immédiatement.

## Pont Slack {#slack-bridge}

Le pont natif Slack reflète de façon bidirectionnelle les fils du Fil direct entre CodeNomad et des messages privés Slack appairés via Socket Mode, sans aucun webhook public ni port exposé.

1. Sur l’hôte ou un appareil appairé, ouvrez **Paramètres → Accès distant → Slack**.
2. Choisissez **Ouvrir Slack Apps** pour créer une application Slack avec Socket Mode activé, collez son **Jeton du bot (xoxb-)** et son **Jeton d'application (xapp-)**, puis choisissez **Vérifier et enregistrer**. CodeNomad vérifie les deux jetons auprès de Slack avant de les enregistrer (Windows DPAPI, trousseau de session macOS ou permissions `0600` sous Linux) et vide immédiatement les deux champs.
3. Choisissez **Créer un code d'appairage**, copiez la commande `pair <CODE>` générée avec **Copier la commande**, puis envoyez-la en message privé à l’application Slack. Chaque code expire après **dix minutes**, autorise **dix essais** et ne sert **qu’une fois**.
4. Sous **Fils directs reliés**, choisissez un **Fil direct**, laissez **Créer un fil Slack dédié** activé pour isoler chaque agent dans son propre fil Slack, puis choisissez **Relier le fil**. Utilisez **Envoyer un test** pour vérifier la remise ; le pont affiche **Prêt** une fois relié et actif.
5. Facultatif : ouvrez **Avancé** pour mettre en pause ou activer le pont, activer **Refléter automatiquement les nouveaux fils directs**, choisir un **Message privé par défaut**, gérer les messages privés Slack appairés, **Remplacer les jetons** ou choisir **Supprimer l'app**.

Répondez à la question d’un agent depuis Slack avec ses boutons ou en écrivant un message ; une question avec un lien ou des champs conditionnels vous invite à ouvrir CodeNomad. Les permissions et jalons humains Wayfinder restent dans CodeNomad et ne peuvent pas être validés depuis Slack. Ouvrez **Avancé** puis choisissez **Désappairer** ou **Supprimer l'app** pour révoquer l’accès immédiatement.
