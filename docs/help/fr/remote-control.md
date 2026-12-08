# Contrôle à distance

Le Contrôle à distance permet à un navigateur ou client de bureau appairé d’utiliser votre backend CodeNomad actif sans ouvrir de port réseau entrant. Il ne nécessite ni mot de passe serveur, ni `--host` hors boucle locale, ni VPN. C’est un chemin d’accès distinct des [connexions directes](remote-access.md).

## Serveur sans écran {#headless-server}

```sh
codenomad-rs serve --remote-control
```

Utilisez `codenomad-rs` comme dans l’exemple s’il figure dans le `PATH`. Si vous avez extrait l’archive vous-même, exécutez plutôt `./codenomad-rs` sous macOS ou Linux, ou `.\codenomad-rs.exe` dans PowerShell, depuis le dossier extrait.

Au démarrage, le lien d’appairage à usage unique et son code QR s’affichent lorsque la sortie standard est un terminal. Sinon, le serveur indique la commande à exécuter dans un terminal. Pour créer un nouveau lien par appareil, exécutez `codenomad-rs pair` dans un terminal sur l’hôte, sous le compte du serveur. Reprenez la configuration de `serve`, y compris `--config <path>` ou `CLI_CONFIG` s’ils sont utilisés.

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

## Appairer en HTTPS direct {#direct-https}

Appairez le navigateur avec une adresse IP HTTPS hors bouclage annoncée par le serveur. Établissez d’abord la [confiance du certificat](remote-access.md#tls) dans le navigateur. Le tunnel peut rester arrêté.

1. Sur l’hôte, ouvrez **Paramètres → Accès distant → Contrôle à distance**.
2. Sous **Appairage HTTPS direct**, choisissez **Créer un lien d’appairage HTTPS** sur la ligne de l’adresse à utiliser.
3. Ouvrez le lien sur l’appareil, comme un lien de tunnel. Vous pouvez cliquer dessus depuis une autre page.

Le lien est valable cinq minutes, utilisable une fois et remplace le lien inutilisé. Les essais erronés répétés sont limités.

L’appareil utilise l’adresse HTTPS affichée sous son nom dans **Appareils appairés**, indépendamment du tunnel. Si le droit expire ou est révoqué, ou si cette adresse change, appairez de nouveau. Voir [Surfaces disponibles et indisponibles](#remote-surface).

## Gérer les appareils appairés {#paired-devices}

1. Sur l’hôte, revenez à **Paramètres → Accès distant → Contrôle à distance**.
2. Vérifiez **Appareils appairés** et leur heure **Dernière activité**. Chaque appareil porte le nom de la plateforme et du navigateur qui l’ont appairé, par exemple `iPhone · Safari`.
3. Choisissez **Révoquer** pour un appareil qui ne doit plus se connecter. Si **Révocation en attente** s’affiche, choisissez de nouveau **Révoquer** avant de redémarrer l’hôte.

La révocation termine les connexions HTTP/SSE actuelles de cet appareil ainsi que son accès futur. Appairez-le à nouveau avec un nouveau lien pour rétablir l’accès. Un appareil expire après **30 jours sans utilisation**. À la **limite de 32 appareils**, un lien d’appairage standard remplace l’appareil vu le moins récemment et ferme ses connexions. Le serveur refuse les invitations tant que vous n’avez pas révoqué l’accès d’un appareil.

Effacer les données de site, changer de profil navigateur ou utiliser la navigation privée peut nécessiter un nouvel appairage.

Changer le mot de passe d’accès direct ne révoque **pas** les appareils. **Arrêter le contrôle à distance** déconnecte le tunnel mais conserve la liste des appareils ; utilisez **Révoquer** pour retirer une autorisation.

### Réappairer sans perdre sa place {#re-pair}

1. Si le navigateur affiche **Appairer à nouveau cet appareil**, gardez la page ouverte. Dans l’application, ouvrez le formulaire de connexion depuis la ligne du serveur enregistré ou du projet.
2. Sur l’hôte, choisissez **Créer un nouveau lien d’appairage** pour le tunnel. En HTTPS direct, ouvrez **Appairage HTTPS direct** et choisissez **Créer un lien d’appairage HTTPS** sur la ligne de l’adresse d’origine.
3. Ouvrez le lien dans le même profil de navigateur, puis revenez à la page en attente et choisissez **Vérifier la connexion**. Dans le formulaire de connexion du serveur enregistré, collez le lien dans **Nouveau lien d’appairage** et choisissez **Se connecter**. Si l’application Android affiche **Adresse ou lien du serveur**, vous pouvez aussi scanner le nouveau code QR avec le bouton à côté de ce champ.

La récupération préserve la page ouverte et les brouillons ; elle ne rejoue pas une action échouée. Vérifiez si un envoi, une réponse ou une suppression a pris effet avant de réessayer. Un mot de passe d’accès direct ne peut pas récupérer un appairage de Contrôle à distance.

## Disponibilité et durée de vie {#lifetime}

| Action/état | Effet |
| --- | --- |
| Démarrer le contrôle à distance | Connecte ce backend et mémorise le choix pour les prochains lancements. |
| Fermer le navigateur distant | N’arrête pas le backend hôte et ne révoque pas l’appareil. |
| Arrêter le contrôle à distance | Déconnecte l’accès par le tunnel et efface la reprise automatique au lancement ; conserve les appareils enregistrés. |
| Arrêt du backend / fermeture de la dernière fenêtre de bureau et sortie de l’application | Le Contrôle à distance passe hors ligne. Le service OpenCode partagé peut rester actif, mais ne peut pas servir cette interface via un backend arrêté. |
| Relance après activation du contrôle à distance | Reconnexion en arrière-plan. Pour un serveur sans interface, utilisez les [commandes d’appairage dans un terminal](#headless-server). |

Utilisez un seul serveur par dossier de configuration pour la reprise automatique. Pour garder le contrôle à distance disponible après la fermeture de l’application, lancez un [serveur autonome](server.md) et laissez-le en fonctionnement.

## Surfaces disponibles et indisponibles {#remote-surface}

Les appareils appairés peuvent utiliser les API ordinaires de projet/conversation, envoyer des prompts, inspecter les fichiers et répondre aux permissions/Forms sous les mêmes contrôles de propriété. L’appairage donne un accès puissant, pas un lien de partage en lecture seule. Il n’accorde jamais les privilèges de boucle locale, même si le tunnel transfère le trafic en interne sur l’hôte.

| Surface | Via le Contrôle à distance |
| --- | --- |
| Interface authentifiée normale, espaces de travail, conversations et SSE | Disponible à un appareil appairé. |
| Accès de l’appareil | Appairez l’appareil pour vous connecter. Sur l’hôte, utilisez **Révoquer** pour retirer son accès. Effacez les données du site dans ce navigateur pour retirer l’identifiant local. L’administration des mots de passe et l’initialisation par jeton utilisent le bouclage HTTP. |
| État du Contrôle à distance | Lisible par un appareil appairé ; la gestion est indisponible. Démarrage/arrêt, création d’appairage, liste et révocation des appareils restent sur le chemin d’accès de l’hôte. |
| Serveurs enregistrés et relais | Les navigateurs appairés peuvent utiliser et gérer les [serveurs enregistrés](remote-access.md#saved-servers) lorsque l’hôte l’autorise. |
| Contenu et WebSockets SideCar | Utilisez le bouclage HTTP. Les SideCars de serveurs enregistrés peuvent s’ouvrir en [aperçu web](browser-sidecars.md#register-sidecar) si la connexion le permet. |
| Enregistrement des SideCars (`/api/sidecars`) | Disponible aux appareils appairés. |
| Contenu des aperçus web | [Ouvrir un navigateur de session](browser-sidecars.md#session-browser) |
| Pont d’automatisation | Utilisez l’écoute HTTP de bouclage de l’hôte pour `/api/opencode-plugin/`. |
| Mises à niveau WebSocket | Disponibles pour les aperçus web et, sur les appareils appairés, pour les [conversations vocales en direct](voice.md#conversation). |

L’accès HTTPS direct garde les mêmes restrictions pour les mots de passe, les SideCars et la gestion du contrôle à distance.

## Relais et confidentialité {#relay-privacy}

CodeNomad utilise [OpenTunnel](https://github.com/anomalyco/opentunnel) et réserve une route aléatoire sur l’identité de tunnel par défaut partagée de la machine.

TLS se termine dans le backend CodeNomad. Le relais transfère du texte chiffré et ne peut pas lire le contenu applicatif, mais peut observer les noms d’hôte, horaires de connexion et volumes de trafic. Le certificat/la clé privée du tunnel restent sur l’hôte. Protégez le stockage du tunnel et la configuration CodeNomad comme des identifiants ; une adresse impossible à deviner n’est pas une autorisation.

`CODENOMAD_REMOTE_CONTROL_API` sélectionne une API OpenTunnel auto-hébergée ; non définie, elle utilise le service hébergé. Cela change le déploiement du tunnel, pas les exigences d’appairage ni les surfaces bloquées. Voir [Sécurité](security.md) pour le traitement des identifiants et diagnostics.

## Politique de l’administrateur {#administrator-policy}

Définissez `CODENOMAD_REMOTE_CONTROL=disabled` à l’échelle de la machine, puis redémarrez CodeNomad pour désactiver le tunnel, l’appairage et l’accès des appareils appairés, aussi bien par le tunnel qu’en HTTPS direct. Les réglages affichent **Désactivé par l’administrateur**. Les appareils déjà appairés restent listés pour révocation. Une valeur absente ou vide n’applique aucune politique. Pour une valeur non vide, le serveur retire les espaces aux extrémités, puis compare le résultat à `disabled` sans tenir compte de la casse. Toute valeur qui échoue à cette comparaison, y compris une valeur composée uniquement de blancs, empêche le démarrage du serveur.
