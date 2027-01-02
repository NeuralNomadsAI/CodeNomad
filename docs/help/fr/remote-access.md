# Accès direct à distance

Ouvrez CodeNomad depuis un autre appareil par votre propre réseau ou VPN, sans le relais. Pour l’atteindre de partout sans ouvrir de port, utilisez plutôt le [Contrôle à distance](remote-control.md).

Un appareil qui se connecte directement utilise HTTPS et doit être appairé. Lisez [Sécurité](security.md) avant d’exposer le serveur.

## Activer l’accès direct {#enable-direct-access}

1. Sur l’ordinateur qui exécute CodeNomad, ouvrez **Paramètres → Accès distant** et dépliez **Accès direct (réseau local, avancé)**.
2. Sous **Mode d’écoute**, activez **Autoriser les connexions depuis d’autres IP** et choisissez **Confirmer**.
3. Choisissez **Redémarrer le serveur** juste en dessous.
4. [Appairez votre appareil](remote-control.md#direct-https) avec l’une des **Adresses accessibles**.

Un navigateur appairé se reconnecte en ouvrant la même adresse HTTPS. **Afficher le QR** affiche cette adresse, sans code d’appairage.

### Détails et limites {#direct-access-details}

- Pour arrêter, désactivez l’interrupteur et choisissez **Redémarrer le serveur** : d’ici là, le serveur continue d’écouter. Si vous utilisez un proxy inverse, supprimez aussi sa route.
- Pour changer le port HTTPS, saisissez-le dans **Port** (de 1024 à 65535, vide pour 9898), choisissez **Enregistrer**, puis **Redémarrer le serveur**. Les appareils appairés en HTTPS direct doivent être appairés de nouveau.
- Si le port est occupé au lancement, CodeNomad en prend un libre et l’affiche dans **Adresses accessibles**.
- CodeNomad ne configure ni votre pare-feu, ni la redirection de ports, ni le DNS, ni le VPN. Ne laissez atteindre le port qu’aux appareils que vous voulez.

## Choisir un chemin d’accès {#access-paths}

| Vous voulez | Faites ceci |
| --- | --- |
| Utiliser un navigateur sur le même ordinateur | Rien à changer : ouvrez l’adresse locale. |
| Vous connecter par votre réseau ou VPN | [Activez l’accès direct](#enable-direct-access). |
| Placer CodeNomad derrière votre propre domaine | Mettez en place un [proxy inverse](#upgrading). |
| Vous connecter de partout, sans port ouvert | Utilisez le [Contrôle à distance](remote-control.md). |
| Atteindre un serveur accessible en SSH | [Enregistrez-le comme serveur SSH](#saved-servers). |

### Serveur sans écran sur un réseau local {#headless-local-network}

1. [Démarrez le serveur sur votre réseau](server.md#local-network).
2. Dans un terminal du serveur, lancez `codenomad-rs pair` avec le même utilisateur, et le même `--config` ou `CLI_CONFIG` que le serveur. Démarré dans un terminal, le serveur affiche cette commande pour vous.
3. Ouvrez le lien ou scannez le QR code sur l’autre appareil.

S’il y a plusieurs adresses, `pair` en choisit une et liste les autres. Choisissez-en une avec `--address`, par exemple `codenomad-rs pair --address https://192.0.2.10:9898`. Cela donne aussi un lien direct pendant que le [Contrôle à distance](remote-control.md) fonctionne.

### Adresses d’écoute {#binding-matrix}

- `--host` règle où HTTPS écoute. La valeur par défaut est `127.0.0.1` (cet ordinateur seulement) ; `localhost` veut dire la même chose.
- HTTP en clair n’écoute jamais que sur `127.0.0.1`, dans l’application de bureau aussi.
- `--host` accepte cet ordinateur, une adresse IPv4 privée ou une adresse IPv6 locale unique. Vous ne pouvez pas nommer une adresse publique, mais `0.0.0.0` et `::` écoutent aussi sur toute adresse publique que possède la machine : dans ce cas, nommez une adresse privée ou utilisez un pare-feu.
- `0.0.0.0` écoute sur toutes les interfaces IPv4. `::` écoute sur toutes les interfaces IPv6, et sur IPv4 quand le système le permet. Les identifiants de zone IPv6 ne sont pas acceptés.

Pour les ports, voir [Adresses et ports](server.md#addresses).

## Règle imposée par l’administrateur {#administrator-policy}

Pour figer l’adresse d’écoute, définissez `CODENOMAD_LOCKED_HOST` pour toute la machine et redémarrez CodeNomad (sur ordinateur, choisissez **Paramètres → Info → Dépannage → Arrêter le serveur**, quittez, puis rouvrez). Cette variable l’emporte sur `--host`, `CLI_HOST` et **Autoriser les connexions depuis d’autres IP**. Utilisez une adresse intranet, ou `127.0.0.1` pour n’autoriser que cet ordinateur.

Pour interdire le Contrôle à distance et l’appairage, voir [la règle du Contrôle à distance](remote-control.md#administrator-policy).

## Adresses HTTPS acceptées {#upgrading}

Pour utiliser votre propre nom de domaine ou un proxy inverse, listez dans `CODENOMAD_ALLOWED_ORIGINS` les adresses que les appareils ouvriront :

```sh
CODENOMAD_ALLOWED_ORIGINS=https://code.example.test codenomad-rs serve --host 127.0.0.1
```

1. [Définissez d’abord un mot de passe](security.md#bootstrap) sur le serveur.
2. Donnez au proxy un certificat auquel vos appareils font confiance pour ce nom.
3. Dirigez le proxy vers l’adresse HTTPS du serveur, pas son adresse HTTP, en conservant les en-têtes `Host` et `Origin`. Le proxy doit faire confiance au certificat du serveur.
4. [Appairez en HTTPS direct](remote-control.md#direct-https) avec cette adresse : sélectionnez-la dans **Adresse HTTPS**, ou lancez `codenomad-rs pair --address https://code.example.test`.

Après avoir mis à jour le serveur, rechargez les onglets et les fenêtres ouverts. Si vous hébergez l’interface web à part, mettez-la à jour et rechargez-la avant le serveur.

### Détails et limites {#origin-details}

- Séparez les adresses par des virgules. Indiquez le schéma, l’hôte et le port s’il n’est pas celui par défaut, sans chemin, identifiants ni caractère joker. Une entrée non valide empêche le serveur de démarrer.
- Seules les adresses HTTPS fonctionnent pour l’accès direct.
- Avec un certificat généré, ajoutez au besoin à `CLI_TLS_SANS` le nom ou l’IP qu’utilise le proxy.
- Un proxy qui n’envoie aucun protocole ALPN, comme nginx, reçoit le même certificat que les applications CodeNomad : le premier, qui expire. Pour qu’il vérifie le serveur, [fournissez votre propre certificat](#custom-certificates).

## Configurer un TLS de confiance {#tls}

Sur une adresse IP directe, les applications CodeNomad vérifient un certificat généré avec le lien d’appairage : il n’y a rien à installer. Les navigateurs, et vos propres noms de domaine, ont besoin d’un certificat auquel l’appareil fait confiance : fournissez-en un, ou installez l’autorité de certification de CodeNomad. Ne désactivez pas la vérification des certificats.

Si un avertissement persiste, vérifiez le nom ou l’adresse IP, l’expiration du certificat et les certificats de confiance de l’appareil.

### Fournir votre propre certificat {#custom-certificates}

1. Utilisez un certificat qui couvre le nom ou l’adresse IP exacts que le navigateur ouvre.
2. Démarrez le serveur avec `--tls-key <path>` et `--tls-cert <path>` (fichiers PEM), et `--tls-ca <path>` si une chaîne est nécessaire.
3. Redémarrez, puis appairez avec l’**Adresse HTTPS** correspondante.

Vous renouvelez vous-même ces fichiers et redémarrez pour les charger ; CodeNomad ne les réécrit jamais. `--tlsSANs` ne peut pas ajouter de noms à votre certificat. Gardez la clé privée secrète.

### Utiliser l’autorité locale générée {#generated-certificates}

Sans certificat à vous, CodeNomad en crée un dans le dossier `tls/` de sa [configuration](server.md#storage).

1. Ajoutez les noms ou adresses IP que les appareils utiliseront : `CLI_TLS_SANS`, ou `--tlsSANs "host.example.test,192.0.2.10"`. Avec `0.0.0.0`, incluez votre IP réseau.
2. Redémarrez CodeNomad.
3. Copiez `tls/ca-cert.pem` sur chaque appareil par un canal auquel vous faites confiance, et ajoutez-le aux certificats de confiance.

Ne partagez jamais `tls/ca-key.pem` ni `tls/server-key.pem`.

Le certificat du serveur dure 820 jours et est renouvelé, avec la même clé, à un démarrage quand il reste trois jours ou moins. Les applications CodeNomad appairées en HTTPS direct restent appairées, et les navigateurs qui font confiance à l’autorité n’ont rien à faire. L’autorité dure dix ans. Avant son expiration, CodeNomad en émet une nouvelle avec la même clé : copiez le nouveau `tls/ca-cert.pem` dans chaque navigateur avant l’expiration de celui qu’il détient.

Si une clé a pu fuiter, supprimez `tls/server-key.pem` et `tls/ca-key.pem`, puis redémarrez. [Appairez ensuite de nouveau les applications](remote-control.md#re-pair) et remplacez l’ancienne autorité dans chaque navigateur.

## Enregistrer un serveur distant {#saved-servers}

Gardez d’autres serveurs CodeNomad sous la main et ouvrez leurs projets. Dans **Paramètres → Serveurs**, collez une adresse ou un lien d’appairage dans **Adresse ou lien du serveur**. Les appareils appairés partagent cette liste avec l’ordinateur.

Pour gérer l’accès distant ou les messageries d’un serveur enregistré, choisissez-le dans **Serveur** sous **Paramètres → Accès distant** ou **Paramètres → Chat**.

**Modifier le serveur** change son **URL** ou son **Nom**. **Supprimer** ferme ses onglets dans cette fenêtre après votre confirmation ; pour les projets temporaires, **Jeter** supprime leurs fichiers et leurs conversations, tandis que **Garder** les laisse.

Pour un serveur atteint en SSH :

1. Démarrez CodeNomad dessus, et vérifiez que cet ordinateur a OpenSSH, l’authentification par clé et la clé du serveur dans `known_hosts`.
2. Choisissez **Ajouter un serveur SSH**. Dans **URL**, saisissez l’adresse locale du serveur (`http://127.0.0.1:<port>`), et dans **Hôte SSH (facultatif)** l’hôte ou l’alias. Choisissez **Enregistrer**.
3. Ouvrez-le sous **Parcourir** et connectez-vous avec son nom d’utilisateur et son mot de passe CodeNomad.

### Détails et limites {#saved-servers-details}

- **Ce lien n’est pas un lien d’appairage pour ce serveur.** signifie que le lien appartient à une autre adresse : copiez le lien complet du serveur que vous avez sélectionné.
- **Ignorer la vérification TLS** supprime le contrôle qui garantit que vous joignez le bon serveur : évitez cette option. L’appairage vérifie toujours le certificat.

## Ouvrir un projet distant dans un onglet {#remote-project-tabs}

1. Dans un onglet vide, ouvrez **Parcourir** et choisissez un serveur enregistré, ou collez un nouveau lien d’appairage dans **Adresse ou lien du serveur**.
2. Connectez-vous si on vous le demande, sous **Onglets récents**.
3. Ouvrez-y un projet récent. Pour un autre dossier, choisissez le bouton **Parcourir les dossiers** du serveur, allez au dossier et choisissez **Ouvrir**.

Dans la barre d’onglets, une icône de serveur signale un projet distant.

### Détails et limites {#remote-tabs-details}

- Dans un navigateur distant, **Ordinateur hôte** sous **Parcourir** affiche les onglets ouverts directement sur l’ordinateur qui exécute CodeNomad, séparément de chaque navigateur ou appareil appairé.
- Sur un appareil jumelé ou un navigateur distant, **Parcourir** liste l’appareil utilisé en premier (sélectionné par défaut même s’il est vide), puis l’ordinateur hôte et les autres appareils classés par activité la plus récente. **Onglets récents** affiche les onglets récents et ouverts de l’appareil sélectionné ; en ouvrir un ici le laisse ouvert sur cet appareil.
- Les dossiers locaux utilisent le sélecteur de dossiers de votre système sur les ordinateurs.
- Pour retrouver les onglets après un redémarrage, voir [Restaurer des onglets distants](projects.md#restore-remote-tabs).

### Se connecter à un serveur enregistré {#connect-server}

Si l’appairage a expiré, créez un nouveau lien pour la même adresse et collez-le dans le formulaire du serveur sous **Onglets récents**.
