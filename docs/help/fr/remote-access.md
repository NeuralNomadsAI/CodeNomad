# Accès distant direct

L’accès direct par LAN ou VPN utilise le serveur HTTPS de CodeNomad et un lien d’appairage propre à cette adresse. Le [Contrôle à distance](remote-control.md) passe par un tunnel sans port entrant.

## Choisir un chemin d’accès {#access-paths}

| Chemin | Ce que vous administrez |
| --- | --- |
| Navigateur sur l’hôte | Utilisez l’URL HTTP de bouclage affichée et l’authentification locale. |
| LAN ou VPN | Écoutez en HTTPS sur une interface joignable, limitez le pare-feu, établissez la confiance du certificat et appairez chaque appareil. |
| Redirection SSH | Redirigez le port HTTP de bouclage affiché via SSH et utilisez l’authentification locale. |
| Contrôle à distance | Appairez l’appareil depuis l’hôte ; voir [Contrôle à distance](remote-control.md) pour sa surface plus restreinte et sa durée de vie. |

L’adresse d’écoute ne crée pas de règles de pare-feu, transfert de ports, DNS ou VPN. Ne publiez pas une écoute HTTP non authentifiée sur Internet. Une racine d’espace de travail n’est pas un bac à sable de sécurité ; lisez [Sécurité](security.md) avant d’exposer le serveur.

## Activer l’accès direct {#enable-direct-access}

1. Sur l’hôte, ouvrez **Accès distant** dans les réglages, puis **Accès direct (réseau local, avancé)**.
2. Sous **Mode d'écoute**, activez **Autoriser les connexions depuis d'autres IP**, choisissez **Confirmer**, puis fermez toutes les fenêtres du profil.
3. Avant de relancer CodeNomad, indiquez dans `CLI_TLS_SANS` les adresses IP locales que les navigateurs utiliseront, séparées par des virgules. Par exemple, utilisez `$env:CLI_TLS_SANS = "192.168.1.10"` dans PowerShell ou `export CLI_TLS_SANS="192.168.1.10"` dans un shell POSIX. Lancez l’exécutable de bureau depuis ce terminal, vérifiez **Adresses accessibles** et configurez la [confiance du certificat](#tls) dans le navigateur.
4. Sur l’hôte, choisissez **Créer un lien d’appairage HTTPS** sous **Contrôle à distance → Appairage HTTPS direct**, puis ouvrez le lien sur cet appareil. Voir [Appairer en HTTPS direct](remote-control.md#direct-https).

Ce réglage concerne le serveur de l’application de bureau. Pour un serveur autonome, indiquez `--host` au lancement. Revenez au bouclage en désactivant le réglage puis en relançant l’application, ou en utilisant `--host 127.0.0.1`. Gérez le tunnel et les appareils appairés dans [Contrôle à distance](remote-control.md).

### Matrice des adresses d’écoute {#binding-matrix}

`--host` vaut `127.0.0.1` par défaut ; `localhost` est normalisé vers cette adresse. Les règles suivantes s’appliquent aux écoutes activées :

| Lancement/mode | HTTP écoute sur | HTTPS écoute sur |
| --- | --- | --- |
| Autonome, HTTPS seul (défaut) | Écoute privée en boucle locale uniquement | `--host` |
| Autonome, HTTP seul | `127.0.0.1` (adresse par défaut et seule adresse d’écoute possible) | — |
| Autonome, les deux écoutes | `127.0.0.1` quel que soit `--host` | `--host` |
| Backend de bureau natif | Son écoute HTTP reste sur `127.0.0.1`, y compris son écoute interne à l’hôte | `--host` quand HTTPS est activé |

L’écoute HTTPS accepte les adresses de bouclage, IPv4 privées, IPv6 locales uniques et génériques. Pour `--host`, indiquez une adresse IP ou `localhost`. `0.0.0.0` écoute sur toutes les interfaces IPv4 ; `::` écoute en IPv6 et aussi en IPv4 si le système autorise la double pile. Utilisez l’adresse joignable affichée.

Pour HTTPS sur un serveur autonome, configurez d’abord l’administration locale par la [procédure d’initialisation](security.md#bootstrap). Dans cet exemple, remplacez `192.168.1.10` par l’IP locale du serveur :

```sh
codenomad-rs serve --host 0.0.0.0 --https=true --http=false --tlsSANs "192.168.1.10"
```

Pour HTTP en bouclage, utilisez un mot de passe configuré. Lors de la première configuration, ajoutez `--generate-token` et suivez la [procédure d’initialisation](security.md#bootstrap).

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true
```

Ne supposez pas le port 9898 ou 9899 : les ports omis peuvent changer s’ils sont occupés. Un `--https-port` explicite non nul, ou un `--http-port` avec HTTP activé, fixe le port et échoue si l’écoute est impossible ; `0` demande au système d’en attribuer un. Les **Local Connection URL** et **Remote Connection URL** affichées, et les **Adresses accessibles** actualisées, font autorité pour cette exécution. Voir la [référence CLI serveur](server.md) complète.

## Politique de l’administrateur {#administrator-policy}

Un administrateur peut fixer l’adresse d’écoute avec `CODENOMAD_LOCKED_HOST` au niveau de la machine, suivi d’un redémarrage. Cette variable prime sur `--host`, `CLI_HOST` et **Autoriser les connexions depuis d'autres IP**. Utilisez une adresse intranet pour l’appairage HTTPS direct ou `127.0.0.1` pour l’accès local. `CODENOMAD_REMOTE_CONTROL=disabled` coupe le tunnel, bloque les nouveaux appairages et refuse les identifiants déjà appairés, y compris en HTTPS direct. Voir la [politique d’administration](remote-control.md#administrator-policy).

## Adresses HTTPS acceptées {#upgrading}

L’appairage direct utilise l’adresse IP HTTPS et le port annoncés, tels qu’ils figurent dans le lien. Le serveur détermine les origines acceptées à partir de l’IP d’écoute ou des IP des interfaces en cas d’écoute générique. Les SAN du certificat servent à la vérification TLS ; les écritures du navigateur doivent provenir de l’origine correspondante.

Utilisez HTTP sur le bouclage pour les mots de passe, le jeton d’initialisation, l’administration du contrôle à distance et le contenu direct des [SideCars](browser-sidecars.md#register-sidecar). Voir [Surfaces disponibles et indisponibles](remote-control.md#remote-surface).

## Configurer un TLS de confiance {#tls}

### Fournir son propre certificat {#custom-certificates}

1. Utilisez un certificat dont les SAN couvrent l’IP annoncée. Pour une IP de réseau privé, utilisez l’[autorité locale générée](#generated-certificates) ou une autre autorité de confiance du navigateur ; les autorités publiques ne peuvent pas émettre de certificat pour une IP privée.
2. Fournissez à la fois `--tls-key <path>` et `--tls-cert <path>` comme fichiers PEM. Ajoutez `--tls-ca <path>` si votre déploiement nécessite une chaîne/un ensemble d’AC.
3. Redémarrez CodeNomad, puis ouvrez le lien d’appairage direct avec cette IP dans un navigateur qui fait confiance au certificat.

Les fichiers de certificat personnalisés sont lus au démarrage et jamais réécrits par CodeNomad. Vous gérez leur renouvellement et le redémarrage nécessaire au chargement des fichiers renouvelés. `--tlsSANs` configure les certificats générés ; il ne peut pas ajouter des noms à un certificat fourni. Protégez les clés privées et ne faites confiance qu’aux certificats dont vous avez vérifié l’identité d’hôte.

### Utiliser l’AC locale générée {#generated-certificates}

Avec HTTPS activé et sans paire clé/certificat fournie, CodeNomad crée une AC locale et un certificat serveur sous la base de configuration :

| Fichier | Utilité |
| --- | --- |
| `tls/ca-cert.pem` | Certificat public d’AC à distribuer de façon sûre aux clients que vous administrez. |
| `tls/ca-key.pem` | Clé privée d’AC ; ne jamais distribuer. |
| `tls/server-cert.pem` | Certificat serveur. |
| `tls/server-key.pem` | Clé privée serveur ; ne jamais distribuer. |

1. Une écoute générique annonce les IP des interfaces. Indiquez-les explicitement pour le certificat généré : avant le démarrage, utilisez `CLI_TLS_SANS` pour l’application de bureau ou passez `--tlsSANs "192.168.1.10,192.168.1.11"` à `codenomad-rs serve`, avec les adresses réelles utilisées par les navigateurs.
2. Redémarrez le backend pour générer/revérifier le certificat.
3. Vérifiez l’hôte et l’autorité par un canal de confiance, puis importez **uniquement le certificat de l’autorité** dans le magasin de confiance utilisé par chaque navigateur concerné.

Sur un réseau local privé, faites confiance à l’autorité générée dans le navigateur et utilisez l’IP annoncée pour appairer. Les applications natives utilisent les racines WebPKI intégrées et ignorent les autorités de l’appareil. Appairez-les via le [tunnel de contrôle à distance](remote-control.md#start-and-pair).

Le certificat serveur généré dure 30 jours et est renouvelé au démarrage dans les trois jours avant expiration, si des SAN manquent, si les vérifications échouent ou si la clé manque. L’autorité dure 365 jours. Le serveur la remplace au démarrage si elle expire, si elle échoue aux vérifications ou si sa clé manque, et recrée alors le certificat serveur. Les navigateurs doivent faire confiance à la nouvelle autorité. Planifiez un redémarrage avant l’expiration.

En cas d’alerte de certificat, vérifiez le nom d’hôte, les SAN, le magasin de confiance et l’expiration. Utilisez un HTTPS de confiance pour l’accès distant et le [microphone](mobile.md#secure-context).

## Enregistrer un serveur distant {#saved-servers}

Utilisez **Serveurs** dans les réglages locaux ou dans un navigateur appairé si l’hôte autorise cette fonction.

Dans **Paramètres → Serveurs**, collez une adresse ou un lien d’appairage dans **Adresse ou lien du serveur**, ou saisissez-le et validez par Entrée. Cela enregistre le serveur sans ouvrir de projet. **Modifier le serveur** change son **URL** ou son **Nom** facultatif ; renommer à URL et politique TLS identiques fonctionne hors ligne. Après confirmation, **Supprimer** ferme les onglets de ce serveur dans cette fenêtre et retire ses raccourcis récents. Pour les projets temporaires, choisissez **Garder** ou **Jeter** ; **Jeter** supprime leurs fichiers et conversations. Les autres projets et conversations restent sur le serveur.

OpenSSH doit être installé sur l’hôte CodeNomad, et CodeNomad doit déjà être en cours d’exécution à destination. Dans **Paramètres → Serveurs**, choisissez **Ajouter un serveur SSH**. Saisissez l’**URL** de CodeNomad telle que l’hôte SSH y accède, puis l’**Hôte SSH (facultatif)** ou son alias et choisissez **Enregistrer**. Le profil peut être enregistré hors ligne. OpenSSH exige une authentification par clé et une clé d’hôte vérifiée dans `known_hosts`. Connectez-vous à CodeNomad sur ce serveur ; les certificats HTTPS sont toujours vérifiés.

L’éditeur de serveur comporte la case **Ignorer la vérification TLS**. Le champ **Adresse ou lien du serveur** ne propose cette option qu’après un échec de certificat pour cette adresse ; changer d’adresse efface ce choix. L’appairage vérifie toujours TLS.

## Ouvrir un projet distant dans un onglet {#remote-project-tabs}

Dans un onglet vide, choisissez **Parcourir**, puis un serveur. Collez une adresse ou un lien d’appairage dans **Adresse ou lien du serveur** pour enregistrer le serveur. Connectez-vous si demandé. Cliquez sur un dossier pour y entrer ; appuyez sur Entrée dans le champ du chemin ou choisissez **Ouvrir** (la flèche) pour l’ouvrir. **Retour à Parcourir** ramène à la liste des serveurs.

Les projets locaux et distants partagent la même fenêtre. **Onglets récents** affiche les raccourcis du serveur parcouru ; les récents mixtes indiquent l’icône et le nom du serveur pour les projets ouverts ici. [Restaurer les onglets distants](projects.md#restore-remote-tabs).

Dans **Paramètres → Serveurs**, **Ouvrir** sélectionne le serveur dans **Parcourir** et réutilise un onglet vide s’il y en a un.

### Se reconnecter à un serveur enregistré {#connect-server}

Si l’appairage a expiré, collez un nouveau lien pour la même adresse dans le formulaire de connexion du serveur ou du projet.
