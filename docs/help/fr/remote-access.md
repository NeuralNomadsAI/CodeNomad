# Accès distant direct

Les autres appareils s’appairent via HTTPS, directement ou via le [Contrôle à distance](remote-control.md). Le HTTP simple et la connexion par mot de passe sont réservés à la boucle locale de l’hôte.

## Choisir un chemin d’accès {#access-paths}

| Chemin | Ce que vous administrez |
| --- | --- |
| Navigateur sur la même machine | Gardez l’écoute en boucle locale ; utilisez l’URL locale affichée. |
| LAN ou VPN | Écoutez sur une interface HTTPS accessible, limitez l’accès au pare-feu et appairez l’appareil. |
| Proxy inverse | Utilisez un TLS de confiance pour l’adresse publique et joignez le serveur en [HTTPS](#upgrading). Appairez l’appareil sur l’adresse publique. |
| Contrôle à distance | Appairez l’appareil via le tunnel sans ouvrir de port entrant. |
| Serveur SSH enregistré | Transférez la connexion vers la boucle locale du serveur de destination, puis connectez-vous. Voir [Enregistrer un serveur distant](#saved-servers). |

L’adresse d’écoute ne crée pas de règles de pare-feu, transfert de ports, DNS ou VPN. Ne publiez pas une écoute HTTP non authentifiée sur Internet. Une racine d’espace de travail n’est pas un bac à sable de sécurité ; lisez [Sécurité](security.md) avant d’exposer le serveur.

## Activer l’accès direct {#enable-direct-access}

1. Sur l’hôte, ouvrez **Paramètres → Accès distant** et développez **Accès direct (réseau local, avancé)**.
2. Activez **Autoriser les connexions depuis d'autres IP** sous **Mode d'écoute**, choisissez **Confirmer**, puis **Fichier → Quitter complètement**, et rouvrez CodeNomad.
3. Utilisez une adresse LAN ou Tailscale dans **Adresses accessibles**, ou [configurez un alias DNS](#upgrading). Pour une adresse directe avec certificat généré, CodeNomad vérifie le certificat à partir du lien d’appairage ou du code QR. Les navigateurs et les alias configurés utilisent un [TLS de confiance](#tls).
4. Dans **Contrôle à distance** → **Appairage HTTPS direct**, sélectionnez cette adresse dans **Adresse HTTPS**, puis choisissez **Créer un lien d’appairage HTTPS**. Sous **Connecter un autre appareil**, scannez le QR d’appairage ou ouvrez le lien à usage unique sur l’autre appareil. Le tunnel peut rester arrêté.
5. Pour vous reconnecter depuis le même navigateur appairé, ouvrez son adresse HTTPS. Sous **Adresses accessibles**, **Afficher le QR** affiche l’adresse à scanner, sans code d’appairage.

Le panneau s’ouvre automatiquement lorsque le serveur écoute au-delà de `localhost`. Pour cesser d’écouter sur les interfaces réseau, désactivez l’option, choisissez **Fichier → Quitter complètement** et rouvrez CodeNomad, ou relancez le serveur en boucle locale. D’ici là, le serveur continue d’écouter. Si vous utilisez aussi un proxy inverse, supprimez sa route pour couper l’accès par ce proxy.

Pour utiliser un autre port HTTPS, saisissez-le dans **Port** sous **Mode d'écoute** (1024 à 65535 ; vide pour 9898), choisissez **Enregistrer**, puis **Fichier → Quitter complètement**, et rouvrez CodeNomad. Si ce port est occupé au lancement, CodeNomad en prend un libre et l'affiche dans **Adresses accessibles**. Les appareils appairés en HTTPS direct doivent être appairés à nouveau après un changement de port.

### Serveur sans écran sur un réseau local {#headless-local-network}

1. Démarrez le serveur sur une interface accessible. Un lancement autonome de `serve` sans `--remote-control` exige toujours un mot de passe (`CODENOMAD_SERVER_PASSWORD`, `--password` ou un fichier `auth.json` enregistré), `--generate-token` ou `--dangerously-skip-auth` (voir [Authentification](security.md#authentication)). Avec le certificat généré, passez `--tlsSANs` avec l’adresse IP ou le nom d’hôte qu’utiliseront les clients :

```sh
codenomad-rs serve --host 0.0.0.0 --tlsSANs 192.0.2.10
```

2. Quand le serveur démarre dans un terminal avec une adresse HTTPS directe éligible, le démarrage affiche la commande `codenomad-rs pair` à exécuter (aucun identifiant d’appairage n’est affiché au démarrage). Exécutez `codenomad-rs pair` dans un terminal sur l’hôte, sous le compte du serveur et avec la même configuration (`--config <path>` ou `CLI_CONFIG` s’ils sont utilisés).
3. Si le serveur expose plusieurs adresses HTTPS directes, `pair` utilise l’adresse recommandée et liste les autres. Passez `--address <address>` (par exemple `codenomad-rs pair --address 192.0.2.10` ou `codenomad-rs pair --address https://192.0.2.10:9898`) pour choisir une adresse précise ou pour créer un lien direct pendant qu’un tunnel de [Contrôle à distance](remote-control.md) est actif.
4. Ouvrez le lien à usage unique ou scannez le code QR sur l’appareil voulu. Les applications CodeNomad vérifient le certificat généré grâce au lien. Les navigateurs affichent un avertissement tant que le certificat n’est pas approuvé ; voir [Configurer un TLS de confiance](#tls).

### Matrice des adresses d’écoute {#binding-matrix}

`--host` vaut `127.0.0.1` par défaut ; `localhost` est normalisé vers cette adresse. Les règles suivantes s’appliquent aux écoutes activées :

| Lancement/mode | HTTP écoute sur | HTTPS écoute sur |
| --- | --- | --- |
| Autonome, HTTPS seul (défaut) | Écoute privée en boucle locale uniquement | `--host` |
| Autonome, HTTP seul | `127.0.0.1` uniquement | Non activé |
| Autonome, les deux écoutes | `127.0.0.1` quel que soit `--host` | `--host` |
| Backend de bureau natif | Son écoute HTTP reste sur `127.0.0.1`, y compris son écoute interne à l’hôte | `--host` quand HTTPS est activé |

Une adresse d’écoute HTTPS explicite doit être une adresse de bouclage, une IPv4 privée ou une IPv6 locale unique. Le serveur refuse les adresses publiques explicites. `0.0.0.0` écoute sur toutes les interfaces IPv4 ; `::` écoute sur toutes les interfaces IPv6 et accepte IPv4 seulement si la configuration double pile réussit. Utilisez une adresse accessible dans le navigateur. Les identifiants de zone IPv6 ne sont pas pris en charge dans `--host`.

Un lancement HTTPS autonome sans `--remote-control` exige un mot de passe configuré ou un jeton d’initialisation (voir [Authentification](security.md#authentication)) ; vous pouvez ensuite appairer des appareils depuis un terminal avec `codenomad-rs pair` ou depuis l’interface locale. Pour un certificat généré, remplacez `192.0.2.10` par l’adresse annoncée qu’utilisera le client :

```sh
codenomad-rs serve --host 0.0.0.0 --https=true --http=false --tlsSANs 192.0.2.10
```

Pour du HTTP en boucle locale uniquement :

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true
```

Ne supposez pas le port 9898 ou 9899 : les ports omis peuvent changer s’ils sont occupés. Un `--https-port` explicite non nul, ou un `--http-port` avec HTTP activé, fixe le port et échoue si l’écoute est impossible ; `0` demande au système d’en attribuer un. Les **Local Connection URL** et **Remote Connection URL** affichées, et les **Adresses accessibles** actualisées, font autorité pour cette exécution. Voir la [référence CLI serveur](server.md) complète.

## Politique de l’administrateur {#administrator-policy}

Un administrateur peut fixer l’adresse d’écoute avec `CODENOMAD_LOCKED_HOST` au niveau de la machine, suivi d’un redémarrage. Cette variable prime sur `--host`, `CLI_HOST` et **Autoriser les connexions depuis d'autres IP**. Utilisez une adresse intranet pour l’appairage HTTPS direct ou `127.0.0.1` pour l’accès local. `CODENOMAD_REMOTE_CONTROL=disabled` coupe le tunnel, bloque les nouveaux appairages et refuse les identifiants déjà appairés, y compris en HTTPS direct. Voir la [politique d’administration](remote-control.md#administrator-policy). Sur ordinateur, redémarrez avec **Fichier → Quitter complètement** : fermer les fenêtres laisse le serveur actif.

## Adresses HTTPS acceptées {#upgrading}

Pour un alias DNS ou un proxy inverse, définissez dans `CODENOMAD_ALLOWED_ORIGINS` des origines exactes séparées par des virgules, par exemple `https://code.example.test,https://vpn.example.test:8443`. Indiquez le schéma, l’hôte et le port s’il diffère du port par défaut ; omettez les chemins, identifiants et caractères génériques. Le serveur retire les blancs aux extrémités, ignore les entrées vides et refuse de démarrer si une entrée est invalide. Seules les entrées HTTPS étendent les origines acceptées en accès direct ; elles peuvent aussi servir d’adresses d’appairage si leur hôte n’est ni de bouclage ni non spécifié. Après redémarrage, sélectionnez dans **Adresse HTTPS** l’origine utilisée par l’appareil ou exécutez `codenomad-rs pair --address <origin>` pour [appairer en HTTPS direct](remote-control.md#direct-https).

Pour cet exemple avec un proxy sur le même hôte, le serveur doit déjà avoir un mot de passe. Avec un nouveau profil, effectuez d’abord la [configuration au premier démarrage sur l’hôte](security.md#bootstrap).

```sh
CODENOMAD_ALLOWED_ORIGINS=https://code.example.test codenomad-rs serve --host 127.0.0.1
```

Le proxy doit présenter aux clients un certificat de confiance pour `code.example.test`. Configurez-le pour joindre l’adresse HTTPS affichée par le serveur, sans modifier l’en-tête `Host` ni l’en-tête `Origin` s’il est présent. Le proxy doit faire confiance au certificat du serveur et vérifier son nom ou son IP. Pour un certificat généré, utilisez `CLI_TLS_SANS` si vous devez y ajouter le nom ou l’IP du serveur en amont.

Si l’interface est hébergée séparément, déployez-la et rechargez les onglets et fenêtres ouverts avant de mettre à jour le serveur. Si le serveur fournit l’interface, rechargez-les après la mise à jour.

Utilisez le bouclage de l’hôte pour gérer le contrôle à distance (`/api/remote-control/`), le pont des plugins (`/api/opencode-plugin/`), les proxys de fenêtres distantes (`/api/remote-proxy/`), les changements de mot de passe et l’initialisation par jeton. Les pages SideCar (`/sidecars/`) et leurs WebSockets utilisent par défaut le bouclage de l’hôte. Activez **Ouvrir les SideCars en HTTPS** dans **Paramètres → SideCars** sur l’hôte pour les autoriser dans les [navigateurs appairés en HTTPS direct](remote-control.md#direct-https), y compris sur les alias configurés. Le tunnel bloque les deux.

Les API d’enregistrement `/api/sidecars` sont accessibles aux clients locaux et aux appareils appairés. Les aperçus web (`/previews/`) exigent un jeton de capacité valide et le réglage **Aperçus web** sur l’hôte. Pour gérer les serveurs, voir [Enregistrer un serveur distant](#saved-servers).

## Configurer un TLS de confiance {#tls}

### Fournir son propre certificat {#custom-certificates}

1. Utilisez un certificat dont les noms alternatifs du sujet (SAN) couvrent l’adresse ouverte par le navigateur : l’IP annoncée ou le nom d’hôte d’un [alias HTTPS configuré](#upgrading). Pour une IP de réseau local privé, utilisez l’[autorité locale générée](#generated-certificates) ou une autre autorité à laquelle le navigateur fait confiance.
2. Fournissez `--tls-key <path>` et `--tls-cert <path>` sous forme de fichiers PEM. Ajoutez `--tls-ca <path>` si une chaîne de certification est nécessaire. Si un proxy inverse termine le TLS du navigateur, placez le certificat destiné au navigateur sur le proxy et configurez séparément le certificat du serveur pour la connexion HTTPS du proxy.
3. Redémarrez CodeNomad, sélectionnez l’**Adresse HTTPS** correspondante pour l’appairage, puis ouvrez le lien dans un navigateur qui fait confiance au certificat de cette adresse. Sur ordinateur, redémarrez avec **Fichier → Quitter complètement** : fermer les fenêtres laisse le serveur actif.

Les fichiers de certificat personnalisés sont lus au démarrage et jamais réécrits par CodeNomad. Vous gérez leur renouvellement et le redémarrage nécessaire au chargement des fichiers renouvelés. `--tlsSANs` configure les certificats générés ; il ne peut pas ajouter des noms à un certificat fourni. Protégez les clés privées et ne faites confiance qu’aux certificats dont vous avez vérifié l’identité d’hôte.

### Utiliser l’AC locale générée {#generated-certificates}

Avec HTTPS activé et sans paire clé/certificat fournie, CodeNomad crée une AC locale et un certificat serveur sous la base de configuration :

| Fichier | Utilité |
| --- | --- |
| `tls/ca-cert.pem` | Certificat public d’AC à distribuer de façon sûre aux clients que vous administrez. |
| `tls/ca-key.pem` | Clé privée d’AC ; ne jamais distribuer. |
| `tls/server-cert.pem` | Certificat serveur. |
| `tls/server-key.pem` | Clé privée serveur ; ne jamais distribuer. |

1. Avant de lancer CodeNomad, ajoutez les noms DNS ou IP utilisés pour joindre le serveur en TLS dans `CLI_TLS_SANS`, séparés par des virgules. Pour un serveur autonome, vous pouvez aussi passer `--tlsSANs "host.example.test,192.0.2.10"`. En cas d’écoute générique, incluez explicitement l’IP annoncée du LAN si les clients l’utilisent.
2. Redémarrez le backend pour générer/revérifier le certificat.
3. Vérifiez l’hôte/l’AC par un canal de confiance, puis importez **uniquement le certificat d’AC** dans chaque magasin de confiance client/navigateur voulu. Sinon, utilisez un certificat reconnu publiquement.

Pour appairer un navigateur, utilisez l’IP annoncée ou l’alias HTTPS configuré et vérifiez que le navigateur fait confiance au certificat qu’il reçoit. Pour un certificat généré sur une adresse directe du LAN ou de Tailscale, [appairez CodeNomad à l’aide du lien ou du code QR](remote-control.md#direct-https) ; CodeNomad vérifie le certificat avec l’empreinte du lien. Les alias configurés et les certificats fournis utilisent la vérification TLS standard.

Le certificat serveur généré dure 30 jours et est renouvelé au démarrage dans les trois jours avant expiration, si des SAN manquent, si les vérifications échouent ou si la clé manque. L’autorité dure 365 jours. Le serveur la remplace au démarrage si elle expire, si elle échoue aux vérifications ou si sa clé manque, et recrée alors le certificat serveur. Les navigateurs doivent faire confiance à la nouvelle autorité. Planifiez un redémarrage avant l’expiration.

En cas d’alerte de certificat, vérifiez le nom d’hôte, les SAN, le magasin de confiance et l’expiration. Utilisez un HTTPS de confiance pour l’accès distant et le [microphone](mobile.md#secure-context).

## Enregistrer un serveur distant {#saved-servers}

Les clients appairés peuvent utiliser et gérer les mêmes serveurs enregistrés que les clients locaux. Pour une connexion réseau directe, utilisez le lien d’appairage HTTPS du serveur de destination. Pour accéder à son écoute HTTP de boucle locale, utilisez un serveur SSH enregistré.

Si CodeNomad affiche **Ce lien n’est pas un lien d’appairage pour ce serveur.**, copiez le lien d’appairage complet du serveur sélectionné.

Dans **Paramètres → Serveurs**, collez une adresse ou un lien d’appairage dans **Adresse ou lien du serveur**, ou saisissez-le et validez par Entrée. Cela enregistre le serveur sans ouvrir de projet. **Modifier le serveur** change son **URL** ou son **Nom** facultatif ; renommer à URL et politique TLS identiques fonctionne hors ligne. Après confirmation, **Supprimer** ferme les onglets de ce serveur dans cette fenêtre et retire ses raccourcis récents. Pour les projets temporaires, choisissez **Garder** ou **Jeter** ; **Jeter** supprime leurs fichiers et conversations. Les autres projets et conversations restent sur le serveur.

OpenSSH doit être installé sur l’hôte CodeNomad, et CodeNomad doit déjà fonctionner à destination. Dans **Paramètres** → **Serveurs**, choisissez **Ajouter un serveur SSH**. Dans **URL**, indiquez la **Local Connection URL** affichée à destination (`http://127.0.0.1:<port>`). Saisissez l’hôte SSH ou son alias dans **Hôte SSH (facultatif)**, puis choisissez **Enregistrer**. OpenSSH exige une authentification par clé et une clé d’hôte vérifiée dans `known_hosts`.

Ouvrez le serveur enregistré dans **Parcourir** et, à l’invite, saisissez son nom d’utilisateur et son mot de passe CodeNomad. Le transfert SSH atteint l’écoute HTTP de boucle locale du serveur de destination, qui accepte la connexion par mot de passe.

L’éditeur de serveur comporte la case **Ignorer la vérification TLS**. Le champ **Adresse ou lien du serveur** ne propose cette option qu’après un échec de certificat pour cette adresse ; changer d’adresse efface ce choix. L’appairage vérifie toujours TLS.

## Ouvrir un projet distant dans un onglet {#remote-project-tabs}

Dans la barre d’onglets, une icône de serveur indique un projet distant et une fenêtre d’application indique un SideCar.

Sur un téléphone ou un navigateur jumelé, **Onglets récents** affiche d’abord les onglets ouverts depuis celui-ci. Pour voir ceux de l’ordinateur hôte ou d’un autre appareil, sélectionnez-le dans **Parcourir**. Pour réunir plusieurs appareils dans la liste, cochez leurs cases. Chaque appareil garde son propre choix.

Dans **Parcourir**, le nom et l’icône de l’appareil sélectionné prennent la couleur d’accent du thème. Les champs d’adresse du serveur et de recherche restent au-dessus de leurs listes pendant le défilement. **SideCars** reste en bas, sous le séparateur.

Dans un onglet vide, **Parcourir** garde **Cet ordinateur** et vos serveurs enregistrés visibles. Pour appairer un nouveau serveur distant, collez son lien dans **Adresse ou lien du serveur**. Sélectionnez un serveur enregistré pour basculer **Onglets récents** vers ce serveur ; si une connexion ou une approbation d’appareil est nécessaire, ces contrôles s’affichent directement dans **Onglets récents**. Une fois connecté, cliquez de nouveau sur le serveur actif, choisissez son bouton **Parcourir les dossiers** ou appuyez sur `Ctrl+O` pour ouvrir **Aller à un dossier**, naviguez puis choisissez **Ouvrir**.

Les téléphones jumelés restent visibles quand vous parcourez un serveur. Cliquez sur l’icône du serveur dans l’en-tête **Onglets récents** pour voir son nom et son adresse. Les téléphones jumelés uniquement au serveur apparaissent dans ses **Onglets récents**.

Le sélecteur de dossiers distants s’ouvre près de la ligne du serveur. Cliquez en dehors ou appuyez sur `Échap` pour le fermer. Sous Windows, macOS et Linux, l’application de bureau utilise le sélecteur du système pour les dossiers locaux. S’il ne peut pas s’ouvrir, le sélecteur de dossiers de l’application s’ouvre à sa place.

**Onglets récents** regroupe les dossiers et SideCars par appareil d’ouverture. Un dossier distant ouvert depuis cet ordinateur reste dans son historique. Sélectionnez un téléphone jumelé pour voir ses récents et ses onglets ouverts lors de la dernière synchronisation. Ouvrir un onglet ici le laisse ouvert sur le téléphone. [Restaurer les onglets distants](projects.md#restore-remote-tabs).

Sur Android et iOS, chaque jumelage a son propre historique, que vous utilisiez l’application native, un navigateur ou l’application web installée.

Dans **Paramètres → Serveurs**, **Ouvrir** sélectionne le serveur dans **Parcourir** et réutilise un onglet vide s’il y en a un.

### Se reconnecter à un serveur enregistré {#connect-server}

Si l’appairage a expiré, collez un nouveau lien pour la même adresse dans le formulaire de connexion intégré dans **Onglets récents** ou sur la ligne du projet.
