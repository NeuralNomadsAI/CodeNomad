# Authentification et sécurité

Toute personne qui a accès à CodeNomad peut, par OpenCode, lancer des commandes sur l’ordinateur qui l’héberge. Protégez les mots de passe, les liens d’appairage et les appareils appairés comme les clés de cet ordinateur.

## Ce qu’un appareil appairé peut faire {#paired-device-access}

Un appareil appairé a les mêmes droits que l’application sur l’ordinateur : il peut lancer vos agents, lire des fichiers, changer les réglages et le mot de passe du serveur, et appairer ou révoquer des appareils. N’appairez que des appareils et des personnes à qui vous confiez tout l’ordinateur. Voir [ce qui est disponible](remote-control.md#remote-surface).

Pour couper l’accès d’un appareil, ouvrez **Paramètres → Accès distant → Contrôle à distance → Appareils appairés** et choisissez **Révoquer**.

## Choisir comment le serveur authentifie {#authentication}

Les autres appareils sont [appairés](remote-control.md). Sur l’ordinateur lui-même, l’application de bureau se connecte toute seule ; un navigateur utilise un mot de passe.

| Méthode | Ce qu’elle fait |
| --- | --- |
| Mot de passe défini dans les Paramètres | Conservé sous forme de hachage dans `auth.json` et utilisé à chaque démarrage. |
| `CODENOMAD_SERVER_PASSWORD` ou `--password` | Vaut pour un seul lancement et l’emporte sur le mot de passe enregistré. |
| `--generate-token` | Affiche un jeton pour se connecter une fois, depuis l’ordinateur lui-même, dans les 60 secondes. |

Le nom d’utilisateur par défaut est `codenomad`. Préférez la variable d’environnement, issue d’un réglage de service protégé, à un mot de passe tapé dans une commande, qui reste dans l’historique de votre shell.

Pour démarrer, un serveur autonome a besoin de l’une de ces méthodes, ou de `--remote-control`. Avec `--remote-control` seul, ajoutez `--generate-token` si vous voulez aussi vous connecter depuis un navigateur de cet ordinateur.

## Créer un mot de passe durable {#bootstrap}

1. Sur le serveur, démarrez sans variable ni option de mot de passe :

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true --generate-token
```

2. Dans un navigateur du même ordinateur, ouvrez `<Local Connection URL>/auth/token#<token>`, avec l’adresse affichée et la valeur qui suit `CODENOMAD_BOOTSTRAP_TOKEN:`. Ne partagez pas cette sortie.
3. Ouvrez **Paramètres → Accès distant → Accès direct (réseau local, avancé) → Mot de passe du serveur**.
4. Choisissez **Définir le mot de passe**, ou **Changer le mot de passe** s’il y en a un. Saisissez-le deux fois, au moins huit caractères, et choisissez **Enregistrer le mot de passe**.

Le jeton fonctionne une seule fois, pendant 60 secondes, et pas depuis un autre appareil. S’il a expiré, redémarrez le serveur pour en obtenir un nouveau.

Ne modifiez ni ne publiez `auth.json`. S’il ne peut pas être lu ou écrit, corrigez ses droits plutôt que de désactiver l’authentification. Les Paramètres ne peuvent pas remplacer un mot de passe donné au démarrage : redémarrez d’abord sans lui.

## Connexions par navigateur et révocation {#sessions}

Une connexion par navigateur prend fin après 24 heures sans utilisation, après sept jours au total ou au redémarrage du serveur. La déconnexion y met fin. Changer le mot de passe déconnecte tous les navigateurs de cet utilisateur. Les appareils appairés sont à part : révoquez-les un par un.

Après vous être reconnecté, vérifiez si votre dernière action a eu lieu avant de la refaire.

Si vous pensez que quelqu’un est entré :

1. Coupez l’accès réseau et définissez un nouveau mot de passe.
2. Redémarrez le serveur (sur ordinateur, **Paramètres → Info → Dépannage → Redémarrer le serveur**) pour déconnecter tous les navigateurs.
3. Sous **Appareils appairés**, choisissez **Révoquer** pour chaque appareil inconnu.
4. Retirez ce qu’un appareil révoqué a pu laisser : les discussions et bots inconnus dans [vos applications de discussion](direct.md#chat-apps), et les [invitations](remote-control.md#invite-someone) non utilisées. Choisissez **Arrêter le contrôle à distance** si vous voulez aussi fermer le tunnel.
5. Vérifiez vos fichiers, vos comptes fournisseurs et l’activité d’OpenCode : un travail lancé avant la coupure a pu quand même s’exécuter.

## Protéger le transport et l’écoute {#transport}

Les autres appareils se connectent seulement en HTTPS. Ne contournez pas les avertissements de certificat en désactivant les vérifications : [mettez en place un TLS de confiance](remote-access.md#tls).

`--dangerously-skip-auth` ou `CODENOMAD_SKIP_AUTH` retire le mot de passe sur le HTTP local : quiconque peut l’atteindre, y compris par un proxy inverse, entre. Laissez-le désactivé.

[Dirigez un proxy inverse vers l’adresse HTTPS](remote-access.md#upgrading). Un proxy qui utilise l’adresse HTTP locale obtient les mêmes droits que l’ordinateur lui-même et a besoin de son propre contrôle d’accès.

## Comprendre la limite de la machine {#host-boundary}

CodeNomad n’est pas un bac à sable, ni un moyen de séparer plusieurs utilisateurs. `--workspace-root` et `--unrestricted-root` changent seulement les dossiers que vous pouvez ouvrir. Les agents, les commandes, les plugins et les outils MCP agissent avec les droits de l’utilisateur qui fait tourner le serveur, et avec leurs propres identifiants. Les réglages du serveur et le service OpenCode partagé touchent aussi vos autres projets. Pour une vraie isolation, utilisez des comptes système séparés, des conteneurs ou des machines virtuelles, et les [permissions](permissions.md).

Une page de [SideCar](browser-sidecars.md) s’exécute comme une partie de CodeNomad et peut agir avec votre session connectée : n’ajoutez que des services auxquels vous faites autant confiance qu’à CodeNomad. **Ouvrir les SideCars en HTTPS** dans **Paramètres → SideCars** permet aussi aux navigateurs appairés de les utiliser. L’application de bureau ouvre certains outils de son propre ordinateur [sans cet accès](browser-sidecars.md#register-sidecar).

Vérifiez les [extensions](extensions.md) avant de les installer.

## Garder privés les identifiants et les diagnostics {#privacy}

OpenCode conserve vos connexions aux fournisseurs et vos conversations. CodeNomad n’envoie pas les clés des fournisseurs au navigateur. Voir [Fournisseurs](providers.md) et [Voix](voice.md#privacy) pour savoir qui reçoit vos données.

- Ne collez jamais de mots de passe, jetons, liens d’appairage ou cookies dans des tickets, des captures d’écran ou des journaux partagés.
- Ne téléversez pas votre dossier de configuration : `auth.json`, `runtime.json`, les clés privées et l’identité du tunnel sont des secrets. Chiffrez ses sauvegardes.
- Avant de partager des journaux, des captures réseau ou des conversations, retirez les clés, les chemins, les adresses et les noms.

[Signaler un bug](support.md#report-a-bug) ne met ni adresses, ni chemins, ni identifiants, ni conversations dans le formulaire. Relisez ce que vous ajoutez vous-même.
