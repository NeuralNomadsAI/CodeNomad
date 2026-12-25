# Serveur autonome

Faites tourner CodeNomad sur une machine sans l’application de bureau, comme un serveur domestique, et utilisez-le depuis un navigateur, un téléphone ou l’application de bureau. Vos projets et vos agents restent sur cette machine.

## Lancer ou installer {#run}

1. [Installez le serveur](download.md#standalone-server) et vérifiez [ce qu’il lui faut](#prerequisites).
2. Allez dans le dossier qui contient vos projets et démarrez-le :

```sh
codenomad-rs serve --remote-control
```

3. Ouvrez le lien d’appairage qu’il affiche, sur votre téléphone ou votre ordinateur.

Cela utilise le [Contrôle à distance](remote-control.md#headless-server) : pas de mot de passe, pas de port ouvert. Lancez `codenomad-rs --help` pour voir toutes les options. Si `codenomad-rs` n’est pas dans votre `PATH`, démarrez-le avec son chemin complet.

### Utiliser un navigateur sur la même machine {#local-browser}

```sh
codenomad-rs serve --generate-token
```

Puis [définissez un mot de passe](security.md#bootstrap) avec le jeton affiché. Aux démarrages suivants, retirez `--generate-token`, ou définissez `CODENOMAD_SERVER_PASSWORD` à chaque fois.

### Utiliser votre propre réseau {#local-network}

Sans `--remote-control`, le serveur a besoin d’un mot de passe : [enregistrez-en un](security.md#bootstrap) ou définissez `CODENOMAD_SERVER_PASSWORD`. Puis, avec l’adresse IP de votre serveur :

```sh
codenomad-rs serve --host 0.0.0.0 --tlsSANs 192.0.2.10
```

Ensuite, [appairez un appareil](remote-access.md#headless-local-network).

### Le garder en marche {#keep-running}

Fermer un navigateur laisse le serveur tourner. Fermer son terminal ou appuyer sur Ctrl+C l’arrête, et le Contrôle à distance avec lui. Pour le garder en marche sans surveillance, utilisez le gestionnaire de services de votre système, et gardez les mots de passe hors des journaux et des fichiers de service publics.

Les conversations continuent dans OpenCode pendant que CodeNomad est arrêté, mais ses propres fonctions attendent son retour. Voir [Missions](missions.md) pour le travail programmé.

## Préparer la machine {#prerequisites}

- OpenCode 2.6.7 ou plus récent. Voir [Configuration d’OpenCode](opencode.md).
- Git dans le `PATH` du serveur. Sous Windows, Git dans WSL ne suffit pas.
- Le dossier `public/` à côté du programme. L’archive téléchargée le contient ; si vous [compilez depuis les sources](support.md#build-from-source), placez-le à cet endroit.

Node.js n’est pas nécessaire. Sans Git, vous ne pouvez utiliser les conversations que dans le dossier que vous avez ouvert, et les actions Git et worktree échouent. Redémarrez le serveur après avoir modifié le `PATH`.

`--workspace-root` limite les dossiers que vous pouvez ouvrir, pas ce que les [agents peuvent faire](security.md#host-boundary).

## Adresses et ports {#addresses}

Au démarrage, le serveur affiche sa Local Connection URL et, s’il y en a une, sa Remote Connection URL. Utilisez-les telles qu’affichées : une adresse avec `127.0.0.1` ou `localhost` ne fonctionne que sur le serveur lui-même.

HTTPS utilise le port 9898 et HTTP, quand vous l’activez, le port 9899. Si ce port est occupé, un port libre est utilisé. Un port que vous fixez vous-même doit être libre ; `0` en choisit un libre.

Pour ouvrir le serveur à d’autres appareils, voir [Accès direct à distance](remote-access.md).

## Maintenance et mises à jour {#maintenance}

Sur un serveur installé depuis l’archive :

```sh
codenomad-rs upgrade --check
codenomad-rs upgrade
```

`--check` se contente de regarder, et fonctionne pendant que le serveur tourne. Arrêtez le serveur avant la mise à niveau, puis redémarrez-le. La mise à niveau vérifie la signature du téléchargement et remplace le programme et son dossier `public/`.

Pour remplacer les fichiers vous-même, voir [Mises à jour](updates.md). OpenCode continue avec sa version actuelle.

### Détails et limites {#upgrade-details}

- Ajoutez `stable`, `preview` ou `alpha` pour choisir le canal. Sans cela, `CODENOMAD_UPDATE_FEED` s’applique, puis le canal de votre version installée. `--upgrade` fait la même chose que `upgrade`.
- Un serveur compilé depuis les sources, ou une préversion non signée, ne peut pas se mettre à niveau. Un serveur qui appartient à l’application de bureau est mis à jour avec elle.
- Une [installation de service signée](../../../packages/server-rs/install/README.md) conserve les versions côte à côte : suivez sa procédure, et ne mettez jamais à niveau ni ne remplacez sur place la version active ou de retour arrière.
- Pour garder deux serveurs séparés, donnez à chaque `--config` son propre dossier. Les fichiers d’un même dossier partagent l’état, le mot de passe et les appareils appairés. Les données d’OpenCode sont partagées dans tous les cas.

## Référence de la ligne de commande {#cli-reference}

Pour l’application de bureau, voir [Arguments de lancement](desktop.md#desktop-cli).

Une option l’emporte sur sa variable d’environnement. Écrivez les valeurs `--flag <value>` ou `--flag=<value>` ; les interrupteurs n’en prennent pas.

| Option ou commande | Environnement | Défaut et effet |
| --- | --- | --- |
| `-h, --help` | | Affiche l’aide. |
| `-v, --version` | | Affiche la version. |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`. Une adresse IP ou `localhost`. HTTP reste sur `127.0.0.1`. |
| `--https <enabled>` | `CLI_HTTPS` | `true`. HTTPS ou HTTP doit être activé. |
| `--http <enabled>` | `CLI_HTTP` | `false`, ou `true` avec `--http-port`. |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898` ; `0` choisit un port libre. |
| `--http-port <number>` | `CLI_HTTP_PORT` | `9899` ; active HTTP sauf avec `--http=false` ; `0` choisit un port libre. |
| `--tls-key <path>` | `CLI_TLS_KEY` | Votre clé privée PEM ; demande `--tls-cert`. |
| `--tls-cert <path>` | `CLI_TLS_CERT` | Votre certificat PEM ; demande `--tls-key`. |
| `--tls-ca <path>` | `CLI_TLS_CA` | Chaîne PEM facultative. |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | Noms ou IP supplémentaires du certificat généré, séparés par des virgules. |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | Dossier courant. Racine pour ouvrir des projets. |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`. Parcourir tout le disque. |
| `--config <path>` | `CLI_CONFIG` | `~/.config/codenomad/config.yaml`. Un dossier ou un fichier YAML. |
| `--log-level <level>` | `CLI_LOG_LEVEL` | `trace`, `debug`, `info` (défaut), `warn` ou `error`. |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | `logs/server.log` dans le dossier de configuration ; `stdout` n’écrit aucun fichier. |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`. Un mot de passe enregistré garde son propre nom d’utilisateur. |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | Mot de passe pour ce lancement seulement ; l’emporte sur celui enregistré. |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`. Les caractères autres que lettres, chiffres, `_` et `-` deviennent `_`. |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`. Affiche un jeton de connexion, valable une fois pendant 60 secondes. |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`. Démarre le Contrôle à distance, sans exiger de mot de passe. |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`. Retire le mot de passe : lisez d’abord [le risque](security.md#transport). |
| `--ui-dir <path>` | `CLI_UI_DIR` | `public/` à côté du programme (`Contents/Resources/public` dans une `.app` macOS). |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | Pour le développement : relaie l’interface par HTTP local (`--https=false --http=true`). |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | Acceptées, sans effet. |
| `upgrade [stable\|preview\|alpha] [--check]` | `CODENOMAD_UPDATE_FEED` | Voir [mises à jour](#maintenance). |
| `pair [--address <address>] [--config <path>]` | `CLI_CONFIG` | Affiche un lien d’appairage à usage unique pour le serveur en marche : par le Contrôle à distance, ou directement avec `--address` ou quand le tunnel est coupé. |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | Affiche une invitation par tunnel, valable 7 jours (de 1 à 30). |
| `pair --invites` | `CLI_CONFIG` | Liste les invitations. |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | Révoque une invitation, et avec `--with-devices` son appareil. |

`--launch` (`CLI_LAUNCH`) n’est pas pris en charge : le programme s’arrête avec une erreur.

`CLI_HTTPS` et `CLI_HTTP` sont activées avec `1`, `true`, `yes`, `y` ou `on`. `CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` et `CODENOMAD_SKIP_AUTH` sont activées avec `1`, `true`, `yes` ou `on`, désactivées avec `0`, `false`, `no`, `off`, vides ou absentes. La casse et les espaces autour sont ignorés. Toute autre valeur désactive `CLI_HTTPS` ou `CLI_HTTP` ; pour les six autres, elle empêche le serveur de démarrer.

### Variables de déploiement supplémentaires {#deployment-environment}

| Variable | Effet |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | Dépôt consulté pour les versions. Défaut : `NeuralNomadsAI/CodeNomad`. |
| `CODENOMAD_REMOTE_CONTROL_API` | Origine `http` ou `https` d’un relais que vous hébergez. |
| `CODENOMAD_REMOTE_CONTROL` | `disabled` [désactive le Contrôle à distance](remote-control.md#administrator-policy). Absente ou vide : aucun effet. Les autres valeurs empêchent le démarrage. |
| `CODENOMAD_LOCKED_HOST` | [Fige l’adresse d’écoute](remote-access.md#administrator-policy). Des espaces seuls empêchent le démarrage. Une adresse autre que `127.0.0.1` empêche un démarrage en HTTP seul. |
| `CODENOMAD_ALLOWED_ORIGINS` | [Adresses acceptées supplémentaires](remote-access.md#upgrading). Les entrées non valides empêchent le démarrage. |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | Expiration des connexions en secondes. Défauts : `86400` sans utilisation, `604800` au total. |
| `NODE_EXTRA_CA_CERTS` | Autorité de certification PEM supplémentaire pour le HTTPS des SideCars, aussi transmise à un service OpenCode que CodeNomad démarre. |

## Configuration et emplacement des données {#storage}

Protégez tout le dossier de configuration avec les droits de votre système. Ces chemins sont dans le dossier personnel de l’utilisateur qui fait tourner le serveur ; `--config` les déplace.

| Données | Emplacement |
| --- | --- |
| Préférences | `~/.config/codenomad/config.yaml` |
| État | `~/.config/codenomad/state.yaml` |
| Instances en cours | `~/.config/codenomad/instances/` |
| Mot de passe (conservé sous forme de hachage) | `auth.json`, à côté du fichier de configuration |
| Certificats et clés privées | `tls/` |
| Contrôle à distance et appareils appairés | `remote-control-devices.json` |
| Projets temporaires | `temporary-workspaces.json` et `temporary-workspaces/` |
| Extensions de panneau et relevés de permissions | `panel-extensions.json` et `permission-receipts/` |
| Conversations et connexions aux fournisseurs | Le stockage propre d’OpenCode, pas le dossier de CodeNomad |
| Données de restauration de l’application de bureau | `%LOCALAPPDATA%\CodeNomad\rune` sous Windows, `~/Library/Application Support/CodeNomad/rune` sur macOS, `~/.local/share/CodeNomad/rune` sous Linux. Voir [Fenêtres et données sur ordinateur](desktop.md). |

Les variables d’environnement des commandes des agents se règlent dans la [Configuration d’OpenCode](opencode.md#session-environment).

## Événements et reconnexions {#events}

Après une perte de connexion, vérifiez si un envoi, une suppression ou une réponse a eu lieu avant de le refaire. Les brouillons et les demandes en attente restent. Voir [Permissions](permissions.md) et [Dépannage](troubleshooting.md).
