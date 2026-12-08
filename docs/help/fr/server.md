# Serveur autonome

Exécutez `codenomad-rs` là où se trouvent vos projets et outils, puis connectez-vous depuis un espace de travail navigateur WebAssembly, l’application Android ou un client de bureau.

L’accès par navigateur ou mobile ne déplace pas l’exécution hors de l’hôte.

## Préparer l’hôte {#prerequisites}

1. Compilez ou obtenez le binaire `codenomad-rs` accompagné de son paquet `public/` d’interface WebAssembly (voir [Compiler depuis les sources](support.md#build-from-source)). Aucun environnement Node.js n’est requis sur l’hôte pour exécuter `codenomad-rs`.
2. Placez Git dans le **PATH du processus backend**. Git dans WSL seul ne suffit pas pour un backend Windows.
3. Installez ou sélectionnez OpenCode : **2.4.2** est le minimum requis (**2.4.5** recommandée). Consultez la [configuration d’OpenCode](opencode.md).
4. Choisissez le dossier depuis lequel démarrer le serveur, ou passez explicitement `--workspace-root`.

Sans Git, les conversations restent disponibles uniquement dans le dossier physique explicitement ouvert ; les opérations Git et worktree échouent. Installez Git et redémarrez le backend après une modification de PATH. Une racine d’espace de travail limite l’ouverture/la navigation, pas l’exécution de l’agent : voir [Sécurité](security.md).

## Exécuter ou installer {#run}

Pour utiliser un serveur sans écran avec des appareils appairés, consultez [Contrôle à distance](remote-control.md#headless-server).

Démarrez `codenomad-rs` au premier plan avec un jeton d’initialisation locale à usage unique plutôt que d’inscrire un mot de passe dans l’historique du shell :

```sh
codenomad-rs serve --generate-token
```

Par défaut, `codenomad-rs` sert le paquet d’interface WebAssembly depuis `public/` à côté du binaire (ou `Contents/Resources/public` dans un paquet `.app` macOS). Passez `--ui-dir <path>` pour cibler un autre répertoire de paquet d’interface.

1. Ouvrez la **Local Connection URL** affichée dans un navigateur sur l’hôte. Effectuez l’[initialisation locale](security.md) avec le `CODENOMAD_BOOTSTRAP_TOKEN` affiché, puis enregistrez un mot de passe serveur permanent.
2. Aux démarrages suivants, omettez `--generate-token` ; sinon, fournissez `CODENOMAD_SERVER_PASSWORD` à chaque démarrage.
3. Utilisez `codenomad-rs --help` pour consulter les options du binaire installé.

`codenomad-rs` s’exécute au premier plan. Fermer le terminal ou envoyer Ctrl+C arrête ce backend et sa connexion de Contrôle à distance. Pour une disponibilité sans surveillance, exécutez la même commande sous le gestionnaire de processus/services de votre système, avec une configuration, un répertoire de travail, un environnement et une politique de redémarrage explicites. Ne mettez pas de secrets dans les journaux du service ou un fichier d’unité public.

Fermer un navigateur n’arrête pas un backend autonome exécuté séparément. Fermer un onglet de projet retire la connexion CodeNomad de ce projet, mais les sessions continuent dans OpenCode ; rouvrez le projet pour les retrouver. Fermer une fenêtre entière, quitter ou recharger conserve les connexions de projet pour la restauration. L’arrêt du backend laisse également le service OpenCode actif. Les fonctionnalités dépendant du backend restent indisponibles jusqu’au retour de CodeNomad ; consultez [Missions](missions.md) pour la durée de vie distincte de la planification native.

## Adresses et ports {#addresses}

Le démarrage affiche **Local Connection URL** et **Remote Connection URL**. Utilisez le protocole et le port affichés, pas une adresse supposée. Une URL de boucle locale (`127.0.0.1` / `localhost`) n’est accessible que sur cette machine ; une adresse LAN affichée nécessite encore un routage et un accès autorisé par le pare-feu.

HTTPS privilégie le port **9898** et HTTP le port **9899**. Sans remplacement du port, si le port préféré est occupé, un port attribué par le système est utilisé. Un port explicite non nul n’a pas de solution de repli ; `0` demande un port attribué par le système. Les ports acceptent les entiers de 0 à 65535.

Consultez [Accès distant direct](remote-access.md) pour l’écoute, les certificats et l’appairage d’un autre appareil. Pour accéder sans port entrant, utilisez le [Contrôle à distance](remote-control.md).

## Référence CLI publique {#cli-reference}

Vous lancez l’application de bureau (`codenomad-rune`) ? Voir [Arguments de lancement de l’application](desktop.md#desktop-cli) pour `--new-window`, les profils de bureau et des exemples d’exécutables. Le tableau ci-dessous concerne le binaire du serveur autonome `codenomad-rs`.

Les options remplacent leurs équivalents d’environnement. Les options à valeur acceptent `--flag <value>` ou `--flag=<value>` ; les commutateurs ne prennent pas de valeur. Les valeurs HTTPS/HTTP reconnaissent `1`, `true`, `yes`, `y` et `on` comme activées, sans distinction de casse ; utilisez explicitement `true`/`false` pour plus de clarté.

**Les variables d’environnement booléennes strictes** (`CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` et `CODENOMAD_SKIP_AUTH`) activent leur commutateur avec `1`, `true`, `yes` ou `on`, sans tenir compte de la casse ni des espaces autour. `0`, `false`, `no`, `off`, une valeur vide ou composée uniquement d’espaces, ou une variable non définie laissent le commutateur désactivé. Toute autre valeur empêche le serveur de démarrer, même avec l’option CLI correspondante. L’option CLI active le commutateur malgré une valeur valide de désactivation ; sinon, les valeurs par défaut `false` ci-dessous s’appliquent.

| Option ou commande | Environnement | Valeur par défaut et effet |
| --- | --- | --- |
| `-h, --help` | — | Affiche l’aide et quitte. |
| `-v, --version` | — | Affiche la version du serveur et quitte. |
| `--host <host>` | `CLI_HOST` | `127.0.0.1` ; `localhost` est normalisé en boucle locale IPv4. Doit être une adresse IP ; les identifiants de zone IPv6 sont refusés. HTTP écoute toujours uniquement sur `127.0.0.1`. |
| `--https <enabled>` | `CLI_HTTPS` | `true` ; écoute HTTPS. |
| `--http <enabled>` | `CLI_HTTP` | `false` ; écoute HTTP de boucle locale (`127.0.0.1` uniquement). Au moins une écoute doit être activée. |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898` préféré ; `0` automatique. |
| `--http-port <number>` | `CLI_HTTP_PORT` | `9899` préféré ; `0` automatique. |
| `--tls-key <path>` | `CLI_TLS_KEY` | Non défini ; clé privée PEM, nécessite `--tls-cert`. |
| `--tls-cert <path>` | `CLI_TLS_CERT` | Non défini ; certificat PEM, nécessite `--tls-key`. |
| `--tls-ca <path>` | `CLI_TLS_CA` | Non défini ; chaîne d’AC PEM facultative pour les certificats fournis. |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | Non défini ; noms DNS/IP supplémentaires séparés par des virgules pour les certificats générés. |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | Répertoire de travail du processus ; répertoire local absolu utilisé comme racine pour ouvrir les espaces de travail. |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false` ; autorise la navigation sur tout le système de fichiers. Ce n’est pas un réglage de bac à sable pour l’agent. |
| `--config <path>` | `CLI_CONFIG` | Valeur active résolue par défaut : `~/.config/codenomad/config.yaml`. Accepte un répertoire ou un fichier YAML pour un emplacement explicite. |
| `--log-level <level>` | `CLI_LOG_LEVEL` | Acceptée pour la compatibilité CLI (`trace`, `debug`, `info`, `warn`, `error`). |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | Acceptée pour la compatibilité CLI. |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad` ; nom d’utilisateur d’authentification à l’exécution. Un fichier d’authentification conserve son nom enregistré quand aucun mot de passe d’exécution ne le remplace. |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | Non défini ; mot de passe limité à l’exécution, prioritaire sur le fichier d’authentification géré. |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session` ; les caractères autres que lettres, chiffres, `_` et `-` deviennent `_`. |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false` ; affiche un jeton d’initialisation locale à usage unique valable 60 secondes. |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false` ; démarre le Contrôle à distance sans mot de passe. Affiche un lien d’appairage à usage unique et un QR code lorsque la sortie standard est reliée à un terminal. |
| `pair [--config <path>]` | `CLI_CONFIG` | Affiche un nouveau lien d’appairage du Contrôle à distance et un QR code. Exécutez la commande dans un terminal sur la machine qui héberge le serveur en cours d’exécution, avec le même compte utilisateur et la même configuration que `serve`. |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | Affiche dans un terminal un lien d’invitation à usage unique et un QR code. Par défaut : 7 jours ; de 1 à 30. |
| `pair --invites` | `CLI_CONFIG` | Liste les noms, les dates de création et d’expiration, l’état et la dernière utilisation des invitations. |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | Révoque une invitation. Ajoutez `--with-devices` pour révoquer aussi l’accès de l’appareil qu’elle a appairé. |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false` ; ignore la connexion sur la boucle locale. Le HTTPS direct et le Contrôle à distance exigent l’appairage. Voir [Sécurité](security.md). |
| `--ui-dir <path>` | `CLI_UI_DIR` | `public/` à côté du binaire (ou `Contents/Resources/public` dans un paquet `.app` macOS) ; un remplacement explicite sert ce paquet d’interface WebAssembly. |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | Non défini ; relaie l’interface via l’écoute HTTP locale. Pour le développement, utilisez `--https=false --http=true` ; l’écoute HTTPS ne relaie pas l’interface de développement. |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | Acceptées pour la compatibilité CLI ; `codenomad-rs` sert directement son interface intégrée ou celle indiquée par `--ui-dir`. |

`--launch` (`CLI_LAUNCH`) n’est pas pris en charge par `codenomad-rs` et quitte avec une erreur s’il est passé. Utilisez `--upgrade [stable|preview|alpha]` (ou `codenomad-rs upgrade [stable|preview|alpha] [--check]`) pour mettre à jour une installation autonome de `codenomad-rs` sur place depuis le manifeste signé `latest-rune.json`.

### Environnement de déploiement supplémentaire {#deployment-environment}

| Variable | Valeur par défaut et portée |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | `NeuralNomadsAI/CodeNomad` ; dépôt interrogé pour les versions proposées. |
| `CODENOMAD_REMOTE_CONTROL_API` | Non défini : API OpenTunnel hébergée. Définissez une origine `http`/`https` pour un déploiement de relais auto-hébergé. |
| `CODENOMAD_REMOTE_CONTROL` | Non définie : les utilisateurs peuvent démarrer le contrôle à distance. `disabled` : désactivé par un administrateur ([politique](remote-control.md#administrator-policy)) ; non définie ou vide : aucune politique, toute autre valeur (espaces compris) empêche le démarrage. |
| `CODENOMAD_LOCKED_HOST` | Non définie ou vide : `--host` s’applique ; des espaces seuls empêchent le démarrage. Une adresse IP : le serveur écoute sur celle-ci, quels que soient `--host`, `CLI_HOST` ou l’interrupteur d’écoute ([politique](remote-access.md#administrator-policy)). |
| `CODENOMAD_ALLOWED_ORIGINS` | Origines HTTP(S) exactes séparées par des virgules ; une entrée invalide bloque le démarrage. Seules les origines HTTPS admissibles ajoutent des adresses d’appairage. Voir [Origines autorisées](remote-access.md#upgrading). |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | Entiers positifs en secondes pour l’expiration des sessions directes (par défaut : `86400` d’inactivité, `604800` absolu). |
| `NODE_EXTRA_CA_CERTS` | Fichier d’AC PEM supplémentaire facultatif chargé pour la vérification HTTPS amont des SideCars et transmis au lancement d’un démon OpenCode manquant. Ne modifie pas un démon déjà actif. |

## Propriété de la configuration et du stockage {#storage}

Les chemins par défaut ci-dessous utilisent le dossier personnel de l’utilisateur du backend. Un répertoire `--config` explicite change la base de configuration ; un nom de fichier YAML sélectionne ce fichier avec l’état/le stockage à côté. Choisissez une identité de configuration intentionnelle pour un déploiement et protégez tout le répertoire par les permissions du système.

| Propriétaire/données | Emplacement ou règle par défaut |
| --- | --- |
| Préférences stables CodeNomad | `~/.config/codenomad/config.yaml` |
| État modifiable CodeNomad | `~/.config/codenomad/state.yaml` |
| Métadonnées d’instance CodeNomad | `~/.config/codenomad/instances/` |
| Hachage du mot de passe | `auth.json` à côté de la configuration YAML active ; géré par l’application. |
| Certificats TLS et clés privées générés | `tls/` sous la base de configuration. |
| Route du Contrôle à distance, choix d’activation et hachages d’appareil | `remote-control-devices.json` sous la base de configuration. |
| Registre et dossiers des espaces de travail temporaires | `temporary-workspaces.json` et `temporary-workspaces/` sous cette base. |
| Extensions de panneau installées et reçus d’autorisation | `panel-extensions/` et `permission-receipts/` sous cette base. |
| Conversations, messages, enregistrement du service et connexions fournisseurs OpenCode | Stockage global propre à OpenCode sur l’hôte d’exécution, pas le répertoire d’instance CodeNomad. |
| État de restauration du bureau | `<localData>/CodeNomad/rune/` (`%LOCALAPPDATA%\CodeNomad\rune` sous Windows, `~/Library/Application Support/CodeNomad/rune` sur macOS, `~/.local/share/CodeNomad/rune` sous Linux) ; voir [Bureau](desktop.md) pour la portée profil/fenêtre. |

L’environnement de démarrage n’affecte qu’un démon nouvellement lancé. Séparément, l’environnement complet configuré pour les sessions est appliqué avant chaque prompt, commande personnalisée ou demande shell de session, pas lors de la simple consultation ou modification des préférences. Voir [Configuration d’OpenCode](opencode.md).

## Événements et reconnexions {#events}

Une reconnexion n’autorise pas à répéter un envoi, une suppression, une réponse ou une autre modification dont la réponse a été perdue. Vérifiez d’abord l’état résultant. Les demandes connues en attente et les brouillons sont conservés si la récupération est incomplète ; voir [Autorisations](permissions.md) et [Dépannage](troubleshooting.md).

## Maintenance et mises à jour {#maintenance}

Utilisez un chemin `--config` délibérément distinct si vous souhaitez isoler les paramètres CodeNomad ; exécuter un autre binaire n’isole pas le stockage OpenCode partagé. **Paramètres → Info → Mises à jour → Flux de mises à jour** contrôle les versions proposées, pas l’identité des données du backend ni le binaire installé.

Pour mettre à jour un déploiement autonome de `codenomad-rs`, arrêtez le processus en cours, remplacez le binaire `codenomad-rs` et son paquet `public/` d’interface WebAssembly (ou recompilez-les depuis les sources), puis redémarrez avec votre configuration et vos options prévues. Mettre à jour `codenomad-rs` ne redémarre ni ne met à jour le service OpenCode partagé.

Consultez [Mises à jour](updates.md) pour la maintenance sur ordinateur et Android, [Compiler depuis les sources](support.md#build-from-source) pour les commandes de compilation, et [Fournisseurs](providers.md) pour l’utilisation des forfaits fournisseurs.
