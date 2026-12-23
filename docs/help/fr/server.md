# Serveur autonome

Exécutez `codenomad-rs` là où se trouvent vos projets et outils, puis connectez-vous depuis un espace de travail navigateur WebAssembly, l’application Android ou iOS, ou un client de bureau.

L’accès par navigateur ou mobile ne déplace pas l’exécution hors de l’hôte.

## Préparer l’hôte {#prerequisites}

1. Extrayez l’archive complète du serveur ou [compilez-le depuis les sources](support.md#build-from-source) et placez les dossiers `public/` (interface WebAssembly) et `plugins/` (extensions OpenCode fournies) à côté de `codenomad-rs`. Aucun environnement Node.js n’est requis sur l’hôte pour exécuter `codenomad-rs`.
2. Placez Git dans le **PATH du processus backend**. Git dans WSL seul ne suffit pas pour un backend Windows.
3. Installez ou sélectionnez OpenCode : **2.4.2** est le minimum requis (**2.6.7** recommandée). Consultez la [configuration d’OpenCode](opencode.md).
4. Choisissez le dossier depuis lequel démarrer le serveur, ou passez explicitement `--workspace-root`.

Sans Git, les conversations restent disponibles uniquement dans le dossier physique explicitement ouvert ; les opérations Git et worktree échouent. Installez Git et redémarrez le backend après une modification de PATH. Une racine d’espace de travail limite l’ouverture/la navigation, pas l’exécution de l’agent : voir [Sécurité](security.md).

## Exécuter ou installer {#run}

Pour utiliser un serveur sans écran avec des appareils appairés, consultez [Contrôle à distance](remote-control.md#headless-server) ou [Serveur sans écran sur un réseau local](remote-access.md#headless-local-network).

Depuis votre répertoire de travail, lancez le binaire extrait par son chemin complet, avec un jeton d’initialisation locale à usage unique. Remplacez le chemin d’exemple ci-dessous ; dans Windows PowerShell, utilisez `& "C:\path\to\codenomad-rs.exe"` :

```sh
"/path/to/codenomad-rs" serve --generate-token
```

Par défaut, `codenomad-rs` sert le paquet d’interface WebAssembly depuis `public/` à côté du binaire (ou `Contents/Resources/public` dans un paquet `.app` macOS). Passez `--ui-dir <path>` pour cibler un autre répertoire de paquet d’interface.

1. Dans un navigateur sur l’hôte, ouvrez `<Local Connection URL>/auth/token#<token>`. Utilisez la **Local Connection URL** affichée et remplacez `<token>` par la valeur affichée après `CODENOMAD_BOOTSTRAP_TOKEN:`. Puis [enregistrez un mot de passe serveur permanent](security.md).
2. Aux démarrages suivants, omettez `--generate-token` ; sinon, fournissez `CODENOMAD_SERVER_PASSWORD` à chaque démarrage.
3. Utilisez le même chemin vers le binaire avec `--help` pour consulter ses options.

`codenomad-rs` s’exécute au premier plan. Fermer le terminal ou envoyer Ctrl+C arrête ce backend et sa connexion de Contrôle à distance. Pour une disponibilité sans surveillance, exécutez la même commande sous le gestionnaire de processus/services de votre système, avec une configuration, un répertoire de travail, un environnement et une politique de redémarrage explicites. Ne mettez pas de secrets dans les journaux du service ou un fichier d’unité public.

Fermer le navigateur laisse le serveur autonome en fonctionnement. Fermer un onglet de projet le détache aussitôt et CodeNomad tente de supprimer en arrière-plan son enregistrement d’espace de travail sur le serveur. **Restaurer l’état précédent** rouvre les onglets à partir de l’état enregistré côté client. Quand vous quittez la page du navigateur, CodeNomad peut enregistrer cet état et demander en arrière-plan la suppression des anciens enregistrements. Les sessions OpenCode continuent même si le serveur CodeNomad s’arrête. Les fonctions qui dépendent du serveur restent indisponibles jusqu’à son retour ; voir [Missions](missions.md) pour le cycle de vie indépendant de la planification native.

## Adresses et ports {#addresses}

Le démarrage affiche **Local Connection URL** et **Remote Connection URL**. En mode HTTP seul, **Remote Connection URL** est un alias `localhost` de l’écoute sur la boucle locale. Utilisez le protocole et le port affichés. Les adresses de boucle locale ne sont accessibles que sur l’hôte ; les adresses LAN nécessitent un routage et un accès autorisé par le pare-feu.

HTTPS privilégie le port **9898**. L’écoute HTTP privée utilise par défaut un port attribué par le système et privilégie **9899** uniquement si HTTP est activé explicitement. Sans port imposé, si le port préféré est occupé, le système en attribue un autre. Un port explicite non nul n’a pas de solution de repli ; `0` demande un port attribué par le système. Les ports acceptent les entiers de 0 à 65535.

Consultez [Accès distant direct](remote-access.md) pour l’écoute, les certificats et l’appairage d’un autre appareil. Pour accéder sans port entrant, utilisez le [Contrôle à distance](remote-control.md).

## Référence CLI publique {#cli-reference}

Vous lancez l’application de bureau (`CodeNomad`) ? Voir [Arguments de lancement de l’application](desktop.md#desktop-cli) pour `--new-window`, les profils de bureau et des exemples d’exécutables. Le tableau ci-dessous concerne le binaire du serveur autonome `codenomad-rs`.

Les options remplacent leurs équivalents d’environnement. Les options à valeur acceptent `--flag <value>` ou `--flag=<value>` ; les commutateurs ne prennent pas de valeur. Les valeurs HTTPS/HTTP reconnaissent `1`, `true`, `yes`, `y` et `on` comme activées, sans distinction de casse ; utilisez explicitement `true`/`false` pour plus de clarté.

**Les variables d’environnement booléennes strictes** (`CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` et `CODENOMAD_SKIP_AUTH`) activent leur commutateur avec `1`, `true`, `yes` ou `on`, sans tenir compte de la casse ni des espaces autour. `0`, `false`, `no`, `off`, une valeur vide ou composée uniquement d’espaces, ou une variable non définie laissent le commutateur désactivé. Toute autre valeur empêche le serveur de démarrer, même avec l’option CLI correspondante. L’option CLI active le commutateur malgré une valeur valide de désactivation ; sinon, les valeurs par défaut `false` ci-dessous s’appliquent.

| Option ou commande | Environnement | Valeur par défaut et effet |
| --- | --- | --- |
| `-h, --help` | — | Affiche l’aide et quitte. |
| `-v, --version` | — | Affiche la version du serveur et quitte. |
| `--host <host>` | `CLI_HOST` | `127.0.0.1` ; `localhost` est normalisé en boucle locale IPv4. Doit être une adresse IP ; les identifiants de zone IPv6 sont refusés. HTTP écoute toujours uniquement sur `127.0.0.1`. |
| `--https <enabled>` | `CLI_HTTPS` | `true` ; écoute HTTPS. Au moins l’un des deux protocoles, HTTPS ou HTTP, doit être activé. |
| `--http <enabled>` | `CLI_HTTP` | `false`, ou `true` avec `--http-port` ; utilisez `true` pour pouvoir choisir le port HTTP de la boucle locale. Sinon, le système attribue un port à l’écoute privée. |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898` préféré ; `0` automatique. |
| `--http-port <number>` | `CLI_HTTP_PORT` | Définit le port HTTP de la boucle locale et active HTTP, sauf avec `--http=false` ; `9899` préféré, `0` automatique. Une valeur invalide empêche le démarrage même avec `--http=false`. |
| `--tls-key <path>` | `CLI_TLS_KEY` | Non défini ; clé privée PEM, nécessite `--tls-cert`. |
| `--tls-cert <path>` | `CLI_TLS_CERT` | Non défini ; certificat PEM, nécessite `--tls-key`. |
| `--tls-ca <path>` | `CLI_TLS_CA` | Non défini ; chaîne d’AC PEM facultative pour les certificats fournis. |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | Non défini ; noms DNS/IP supplémentaires séparés par des virgules pour les certificats générés. |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | Répertoire de travail du processus ; répertoire local absolu utilisé comme racine pour ouvrir les espaces de travail. |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false` ; autorise la navigation sur tout le système de fichiers. Ce n’est pas un réglage de bac à sable pour l’agent. |
| `--config <path>` | `CLI_CONFIG` | Valeur active résolue par défaut : `~/.config/codenomad/config.yaml`. Accepte un répertoire ou un fichier YAML pour un emplacement explicite. |
| `--log-level <level>` | `CLI_LOG_LEVEL` | Niveau minimum du journal serveur : `trace`, `debug`, `info` (par défaut), `warn`, `error`. |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | Fichier journal du serveur ; par défaut, `logs/server.log` dans le répertoire de configuration sélectionné par `--config`. `stdout` désactive la journalisation dans un fichier. |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad` ; nom d’utilisateur d’authentification à l’exécution. Un fichier d’authentification conserve son nom enregistré quand aucun mot de passe d’exécution ne le remplace. |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | Non défini ; mot de passe limité à l’exécution, prioritaire sur le fichier d’authentification géré. |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session` ; les caractères autres que lettres, chiffres, `_` et `-` deviennent `_`. |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false` ; affiche un jeton d’initialisation locale à usage unique valable 60 secondes. |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false` ; démarre le Contrôle à distance sans mot de passe. Affiche un lien d’appairage à usage unique et un QR code lorsque la sortie standard est reliée à un terminal. |
| `pair [--address <address>] [--config <path>]` | `CLI_CONFIG` | Affiche dans un terminal un nouveau lien d’appairage à usage unique et un QR code sur la machine qui héberge le serveur, sous le compte du serveur. Utilise le tunnel de Contrôle à distance actif par défaut, ou l’adresse HTTPS directe recommandée lorsqu’aucun tunnel n’est actif ; `--address` choisit une adresse HTTPS directe et force un lien direct même quand un tunnel fonctionne. Utilisez la même configuration que `serve`. |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | Affiche dans un terminal un lien d’invitation de tunnel à usage unique et un QR code. Par défaut : 7 jours ; de 1 à 30. |
| `pair --invites` | `CLI_CONFIG` | Liste les noms, les dates de création et d’expiration, l’état et la dernière utilisation des invitations. |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | Révoque une invitation. Ajoutez `--with-devices` pour révoquer aussi l’accès de l’appareil qu’elle a appairé. |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false` ; contourne l’authentification par mot de passe uniquement en HTTP sur la boucle locale. L’accès HTTPS direct et OpenTunnel exigent toujours un appareil appairé. Voir [Sécurité](security.md). |
| `--ui-dir <path>` | `CLI_UI_DIR` | `public/` à côté du binaire (ou `Contents/Resources/public` dans un paquet `.app` macOS) ; un remplacement explicite sert ce paquet d’interface WebAssembly. |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | Non défini ; relaie l’interface via l’écoute HTTP locale. Pour le développement, utilisez `--https=false --http=true` ; l’écoute HTTPS ne relaie pas l’interface de développement. |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | Acceptées pour la compatibilité CLI ; `codenomad-rs` sert directement son interface intégrée ou celle indiquée par `--ui-dir`. |

`codenomad-rs` refuse `--launch` (`CLI_LAUNCH`) et renvoie une erreur si cette option est passée. Utilisez `--upgrade [stable|preview|alpha]` (ou `codenomad-rs upgrade [stable|preview|alpha] [--check]`) pour un serveur extrait d’une archive portable. La mise à jour remplace le binaire, `public/` et `plugins/` dans le répertoire du binaire. Vous pouvez lancer `--check` pendant que le serveur tourne. Arrêtez le serveur avant d’appliquer la mise à jour, puis relancez-le. Les deux modes nécessitent la clé publique de mise à jour intégrée à la compilation (`TAURI_UPDATER_PUBKEY`) ; un binaire compilé depuis les sources ou une Preview non signée dépourvue de cette clé quitte avant la vérification. La signature détachée du manifeste `latest-rune.json.sig` est obligatoire pour les versions stables et vérifiée si elle est présente pour les préversions. La signature de l’archive est vérifiée avant l’installation sur tous les canaux.

### Environnement de déploiement supplémentaire {#deployment-environment}

| Variable | Valeur par défaut et portée |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | `NeuralNomadsAI/CodeNomad` ; dépôt interrogé pour les versions proposées. |
| `CODENOMAD_REMOTE_CONTROL_API` | Non défini : API OpenTunnel hébergée. Définissez une origine `http`/`https` pour un déploiement de relais auto-hébergé. |
| `CODENOMAD_REMOTE_CONTROL` | Non définie ou vide : aucune politique administrateur. `disabled` désactive le contrôle à distance ([politique](remote-control.md#administrator-policy)) ; la casse et les espaces en début ou fin de valeur sont ignorés. Toute autre valeur, y compris une valeur composée uniquement d’espaces, empêche le démarrage. |
| `CODENOMAD_LOCKED_HOST` | Non définie ou vide : aucune adresse imposée ; une valeur composée uniquement d’espaces empêche le démarrage. L’adresse imposée prime sur `--host`, `CLI_HOST` et le réglage de l’écoute ([politique](remote-access.md#administrator-policy)). L’écoute HTTP reste sur `127.0.0.1` ; une adresse imposée hors boucle locale, comme `0.0.0.0`, empêche le serveur autonome de démarrer en mode HTTP seul. |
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
| Extensions de panneau HTML installées et reçus d’autorisation | `panel-extensions.json` et `permission-receipts/` sous cette base. |
| Conversations, messages, enregistrement du service et connexions fournisseurs OpenCode | Stockage global propre à OpenCode sur l’hôte d’exécution, pas le répertoire d’instance CodeNomad. |
| État de restauration du bureau | `<localData>/CodeNomad/rune/` (`%LOCALAPPDATA%\CodeNomad\rune` sous Windows, `~/Library/Application Support/CodeNomad/rune` sur macOS, `~/.local/share/CodeNomad/rune` sous Linux) ; voir [Bureau](desktop.md) pour la portée profil/fenêtre. |

L’environnement de démarrage n’affecte qu’un démon nouvellement lancé. Séparément, l’environnement complet configuré pour les sessions est appliqué avant chaque prompt, commande personnalisée ou demande shell de session, pas lors de la simple consultation ou modification des préférences. Voir [Configuration d’OpenCode](opencode.md).

## Événements et reconnexions {#events}

Une reconnexion n’autorise pas à répéter un envoi, une suppression, une réponse ou une autre modification dont la réponse a été perdue. Vérifiez d’abord l’état résultant. Les demandes connues en attente et les brouillons sont conservés si la récupération est incomplète ; voir [Autorisations](permissions.md) et [Dépannage](troubleshooting.md).

## Maintenance et mises à jour {#maintenance}

Utilisez un répertoire distinct pour `--config` afin d’isoler les données CodeNomad. Des fichiers YAML de noms différents dans le même répertoire partagent `state.yaml`, `instances/`, `auth.json` et `remote-control-devices.json`. Le stockage d’OpenCode reste partagé. **Paramètres → Info → Mises à jour → Flux de mises à jour** contrôle les mises à jour proposées dans l’application. La commande autonome `upgrade` utilise d’abord son argument de canal, puis une valeur valide de `CODENOMAD_UPDATE_FEED`, puis le libellé de la version installée.

Pour mettre à jour manuellement un serveur portable, arrêtez le processus en cours. Remplacez ensemble le binaire `codenomad-rs` et ses dossiers `public/` et `plugins/` par ceux de la même version, ou reconstruisez les trois à partir de la même révision des sources. Relancez le serveur avec la configuration et les options prévues. Le service OpenCode partagé continue de tourner dans sa version actuelle. Pour une [installation signée en service utilisateur](../../../packages/server-rs/install/README.md), suivez la procédure de mise à jour du service, qui installe les versions côte à côte. Gardez intactes la version active et la version de repli : ne faites pas de mise à jour sur place ni de remplacement manuel dans ces répertoires.

Consultez [Mises à jour](updates.md) pour la maintenance sur ordinateur et Android, [Compiler depuis les sources](support.md#build-from-source) pour les commandes de compilation, et [Fournisseurs](providers.md) pour l’utilisation des forfaits fournisseurs.
