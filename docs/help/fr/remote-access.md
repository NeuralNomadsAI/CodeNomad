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
2. Activez **Autoriser les connexions depuis d'autres IP** sous **Mode d'écoute**, choisissez **Confirmer**, puis fermez toutes les fenêtres de ce profil et relancez CodeNomad.
3. Dans **Adresses accessibles**, repérez l’adresse HTTPS qu’utilisera l’autre appareil, par exemple une adresse du réseau local ou de Tailscale. Rune vérifie le certificat généré à partir du lien ou du QR code d’appairage. Le navigateur affiche un avertissement tant qu’un [TLS de confiance](#tls) n’est pas configuré pour cette adresse.
4. Dans **Contrôle à distance** → **Appairage HTTPS direct**, sélectionnez cette adresse dans **Adresse HTTPS**, puis choisissez **Créer un lien d’appairage HTTPS**. Sous **Connecter un autre appareil**, scannez le QR d’appairage ou ouvrez le lien à usage unique sur l’autre appareil. Le tunnel peut rester arrêté.
5. Pour vous reconnecter depuis le même navigateur appairé, ouvrez son adresse HTTPS. Sous **Adresses accessibles**, **Afficher le QR** affiche l’adresse à scanner, sans code d’appairage.

Le panneau s’ouvre automatiquement lorsque le serveur écoute au-delà de `localhost`. Pour cesser d’écouter sur les interfaces réseau, désactivez l’option et redémarrez, ou relancez le serveur en boucle locale. Si vous utilisez aussi un proxy inverse, supprimez sa route pour couper l’accès par ce proxy.

### Matrice des adresses d’écoute {#binding-matrix}

`--host` vaut `127.0.0.1` par défaut ; `localhost` est normalisé vers cette adresse. Les règles suivantes s’appliquent aux écoutes activées :

| Lancement/mode | HTTP écoute sur | HTTPS écoute sur |
| --- | --- | --- |
| Autonome, HTTPS seul (défaut) | Écoute privée en boucle locale uniquement | `--host` |
| Autonome, HTTP seul | `127.0.0.1` uniquement | Non activé |
| Autonome, les deux écoutes | `127.0.0.1` quel que soit `--host` | `--host` |
| Backend de bureau natif | Son écoute HTTP reste sur `127.0.0.1`, y compris son écoute interne à l’hôte | `--host` quand HTTPS est activé |

Une adresse LAN précise n’accepte pas nécessairement les connexions de boucle locale. `0.0.0.0` désigne toutes les interfaces IPv4 ; `::` est l’écoute générique double pile. Utilisez une adresse réellement accessible dans un navigateur, pas une adresse générique. Les identifiants de zone IPv6 ne sont pas pris en charge dans `--host`.

Pour un serveur HTTPS autonome, configurez la [connexion locale](security.md#bootstrap) pour créer des liens d’appairage sur l’hôte. Pour un certificat généré, remplacez `192.0.2.10` par l’adresse annoncée qu’utilisera le client :

```sh
codenomad-rs serve --host 0.0.0.0 --https=true --http=false --tlsSANs 192.0.2.10
```

Pour du HTTP en boucle locale uniquement :

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true
```

Ne supposez pas le port 9898 ou 9899 : les ports omis peuvent changer s’ils sont occupés. Un `--https-port` explicite non nul, ou un `--http-port` avec HTTP activé, fixe le port et échoue si l’écoute est impossible ; `0` demande au système d’en attribuer un. Les **Local Connection URL** et **Remote Connection URL** affichées, et les **Adresses accessibles** actualisées, font autorité pour cette exécution. Voir la [référence CLI serveur](server.md) complète.

## Politique de l’administrateur {#administrator-policy}

L’administrateur peut fixer l’adresse d’écoute avec `CODENOMAD_LOCKED_HOST` au niveau du système, puis redémarrer CodeNomad. Elle l’emporte sur `--host`, `CLI_HOST` et **Autoriser les connexions depuis d'autres IP**. Utilisez une adresse intranet pour l’appairage direct ou `127.0.0.1` pour limiter l’écoute directe à cet ordinateur. `CODENOMAD_REMOTE_CONTROL=disabled` bloque le tunnel et l’appairage.

## Origines autorisées {#upgrading}

Pour un alias DNS ou un proxy inverse, définissez `CODENOMAD_ALLOWED_ORIGINS` avec une liste d’origines HTTPS exactes séparées par des virgules (schéma, nom d’hôte et port s’il diffère du port par défaut), par exemple `https://code.example.test,https://vpn.example.test:8443`. Omettez les chemins, les identifiants et les caractères génériques. Après redémarrage, sélectionnez dans **Adresse HTTPS** l’origine utilisée par l’appareil et [appairez en HTTPS direct](remote-control.md#direct-https).

Pour cet exemple avec un proxy sur le même hôte, le serveur doit déjà avoir un mot de passe. Avec un nouveau profil, effectuez d’abord la [configuration au premier démarrage sur l’hôte](security.md#bootstrap).

```sh
CODENOMAD_ALLOWED_ORIGINS=https://code.example.test codenomad-rs serve --host 127.0.0.1
```

Le proxy doit présenter aux clients un certificat de confiance pour `code.example.test`. Configurez-le pour joindre l’adresse HTTPS affichée par le serveur, sans modifier l’en-tête `Host` ni l’en-tête `Origin` s’il est présent. Le proxy doit faire confiance au certificat du serveur et vérifier son nom ou son IP. Pour un certificat généré, utilisez `CLI_TLS_SANS` si vous devez y ajouter le nom ou l’IP du serveur en amont.

Si l’interface est hébergée séparément, déployez-la et rechargez les onglets et fenêtres ouverts avant de mettre à jour le serveur. Si le serveur fournit l’interface, rechargez-les après la mise à jour.

Utilisez une connexion en boucle locale pour les opérations réservées à l’hôte : contenu SideCar (`/sidecars/`) et WebSockets, gestion du Contrôle à distance (`/api/remote-control/`), pont des plugins (`/api/opencode-plugin/`), proxys distants (`/api/remote-proxy/`), changement de mot de passe et initialisation par jeton. Le réglage **Ouvrir les SideCars en HTTPS** de l’hôte ouvre leur contenu et leurs WebSockets aux [navigateurs appairés en HTTPS direct](remote-control.md#direct-https), y compris sur les origines de proxy configurées.

Les API d’enregistrement `/api/sidecars` sont accessibles aux clients locaux et aux appareils appairés. Les aperçus web (`/previews/`) exigent un jeton de capacité valide et le réglage **Aperçus web** sur l’hôte. Pour gérer les serveurs, voir [Enregistrer un serveur distant](#saved-servers).

## Configurer un TLS de confiance {#tls}

### Fournir son propre certificat {#custom-certificates}

1. Obtenez un certificat dont les noms alternatifs du sujet (SAN) couvrent le nom d’hôte ou l’IP réellement utilisés par les clients.
2. Fournissez à la fois `--tls-key <path>` et `--tls-cert <path>` comme fichiers PEM. Ajoutez `--tls-ca <path>` si votre déploiement nécessite une chaîne/un ensemble d’AC.
3. Redémarrez CodeNomad et vérifiez le certificat et l’adresse HTTPS affichée depuis l’appareil client.

Les fichiers de certificat personnalisés sont lus au démarrage et jamais réécrits par CodeNomad. Vous gérez leur renouvellement et le redémarrage nécessaire au chargement des fichiers renouvelés. `--tlsSANs` configure les certificats générés ; il ne peut pas ajouter des noms à un certificat fourni. Protégez les clés privées et ne faites confiance qu’aux certificats dont vous avez vérifié l’identité d’hôte.

### Utiliser l’AC locale générée {#generated-certificates}

Avec HTTPS activé et sans paire clé/certificat fournie, CodeNomad crée une AC locale et un certificat serveur sous la base de configuration :

| Fichier | Utilité |
| --- | --- |
| `tls/ca-cert.pem` | Certificat public d’AC à distribuer de façon sûre aux clients que vous administrez. |
| `tls/ca-key.pem` | Clé privée d’AC ; ne jamais distribuer. |
| `tls/server-cert.pem` | Certificat serveur. |
| `tls/server-key.pem` | Clé privée serveur ; ne jamais distribuer. |

1. Ajoutez chaque nom DNS ou IP utilisé par les clients à la variable `CLI_TLS_SANS` (liste séparée par des virgules) dans l’environnement qui lance CodeNomad, ou passez `--tlsSANs "host.example.test,192.0.2.10"` au serveur autonome. L’écoute sur toutes les interfaces n’ajoute pas les adresses LAN annoncées au certificat.
2. Redémarrez le backend pour générer/revérifier le certificat.
3. Vérifiez l’hôte/l’AC par un canal de confiance, puis importez **uniquement le certificat d’AC** dans chaque magasin de confiance client/navigateur voulu. Sinon, utilisez un certificat reconnu publiquement.

Le certificat serveur généré dure 30 jours. Le démarrage le renouvelle à moins de trois jours de l’expiration, si des SAN requis manquent, s’il échoue aux contrôles ou si son fichier de clé privée manque. L’AC générée dure 365 jours et est remplacée lorsqu’elle expire, échoue aux contrôles ou que son fichier de clé privée manque ; cela réémet aussi le certificat serveur. Les clients doivent faire confiance à l’AC de remplacement. Aucun renouvellement continu n’a lieu dans le processus : prévoyez un redémarrage délibéré avant expiration pour les déploiements de longue durée.

Si un client signale un avertissement de certificat, arrêtez-vous et vérifiez le nom d’hôte, les SAN, le magasin de confiance et l’expiration. Ne désactivez pas la vérification et ne faites pas du contournement des avertissements votre procédure de déploiement. Un HTTPS de confiance est aussi requis pour des fonctions de navigateur distant telles que [l’installation PWA et l’accès au microphone](mobile.md).

## Enregistrer un serveur distant {#saved-servers}

Les clients appairés peuvent utiliser et gérer les mêmes serveurs enregistrés que les clients locaux. Pour une connexion réseau directe, utilisez le lien d’appairage HTTPS du serveur de destination. Pour accéder à son écoute HTTP de boucle locale, utilisez un serveur SSH enregistré.

Si Rune affiche **Ce lien n’est pas un lien d’appairage pour ce serveur.**, copiez le lien d’appairage complet du serveur sélectionné.

Dans **Paramètres → Serveurs**, collez une adresse ou un lien d’appairage dans **Adresse ou lien du serveur**, ou saisissez-le et validez par Entrée. Cela enregistre le serveur sans ouvrir de projet. **Modifier le serveur** change son **URL** ou son **Nom** facultatif ; renommer à URL et politique TLS identiques fonctionne hors ligne. Après confirmation, **Supprimer** ferme les onglets de ce serveur dans cette fenêtre et retire ses raccourcis récents. Pour les projets temporaires, choisissez **Garder** ou **Jeter** ; **Jeter** supprime leurs fichiers et conversations. Les autres projets et conversations restent sur le serveur.

OpenSSH doit être installé sur l’hôte CodeNomad, et CodeNomad doit déjà fonctionner à destination. Dans **Paramètres** → **Serveurs**, choisissez **Ajouter un serveur SSH**. Dans **URL**, indiquez la **Local Connection URL** affichée à destination (`http://127.0.0.1:<port>`). Saisissez l’hôte SSH ou son alias dans **Hôte SSH (facultatif)**, puis choisissez **Enregistrer**. OpenSSH exige une authentification par clé et une clé d’hôte vérifiée dans `known_hosts`.

Ouvrez le serveur enregistré dans **Parcourir** et, à l’invite, saisissez son nom d’utilisateur et son mot de passe CodeNomad. Le transfert SSH atteint l’écoute HTTP de boucle locale du serveur de destination, qui accepte la connexion par mot de passe.

L’éditeur de serveur comporte la case **Ignorer la vérification TLS**. Le champ **Adresse ou lien du serveur** ne propose cette option qu’après un échec de certificat pour cette adresse ; changer d’adresse efface ce choix. L’appairage vérifie toujours TLS.

## Ouvrir un projet distant dans un onglet {#remote-project-tabs}

Dans un onglet vide, choisissez **Parcourir**, puis un serveur. Pour appairer un nouveau serveur distant, collez son lien dans **Adresse ou lien du serveur**. Cliquez sur un dossier pour y entrer ; utilisez Entrée dans le champ de chemin ou **Ouvrir** (la flèche) pour l’ouvrir. **Retour à Parcourir** revient à la liste des serveurs.

Les projets locaux et distants partagent la même fenêtre. **Onglets récents** affiche les raccourcis du serveur parcouru ; les récents mixtes indiquent l’icône et le nom du serveur pour les projets ouverts ici. [Restaurer les onglets distants](projects.md#restore-remote-tabs).

Dans **Paramètres → Serveurs**, **Ouvrir** sélectionne le serveur dans **Parcourir** et réutilise un onglet vide s’il y en a un.

### `--connect-server` {#connect-server}

`--connect-server <name-or-url>` ouvre une fenêtre distante séparée, quelle que soit la valeur de `multiBackend`. Utilisez un nom ou un identifiant enregistré, ou une URL HTTP(S). Une nouvelle URL est enregistrée sous son nom d’hôte. L’URL de lancement ne peut contenir ni nom d’utilisateur, ni mot de passe, ni code d’appairage. Voir le [tableau des arguments de lancement](desktop.md#desktop-cli) pour la syntaxe et le démarrage en fenêtre distante seule.
