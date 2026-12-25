# Contrôle à distance

Utilisez CodeNomad depuis votre téléphone ou un autre ordinateur, de n’importe où. Aucun port ouvert, mot de passe ni VPN n’est nécessaire : vous appairez chaque appareil avec un lien. Votre ordinateur doit rester allumé avec CodeNomad en marche ; sa fenêtre peut être fermée.

Pour passer par votre propre réseau sans le relais, utilisez l’[HTTPS direct](#direct-https).

## Démarrer et appairer {#start-and-pair}

1. Sur votre ordinateur, ouvrez **Paramètres → Accès distant** et choisissez **Démarrer le contrôle à distance**. Attendez **Prêt pour les connexions distantes**. La première fois peut prendre un moment.
2. Sous **Connecter un autre appareil**, scannez le QR code, ou choisissez **Copier le lien** et ouvrez-le sur l’autre appareil.

Le lien fonctionne une seule fois, pendant cinq minutes. Traitez-le comme un mot de passe : qui l’utilise obtient l’accès. **Créer un nouveau lien d’appairage** annule le précédent.

Sur un autre ordinateur qui exécute CodeNomad, collez le lien dans **Paramètres → Serveurs → Adresse ou lien du serveur**. Conservez les données de site du navigateur pour rester appairé.

## Ajouter un appareil depuis un appareil appairé {#add-device-from-paired-one}

Approuvez un nouvel appareil sans y copier de lien. Au moins un appareil doit déjà être appairé de la même façon (tunnel ou adresse directe).

1. Sur le nouvel appareil, ouvrez l’adresse CodeNomad dans un navigateur, ou saisissez-la sous **Parcourir → Adresse ou lien du serveur**, puis choisissez **Demander l’accès**.
2. Sur votre ordinateur ou un appareil appairé qui utilise cette même adresse, ouvrez **Paramètres → Accès distant → Appareils appairés**. Sous **Demande d’accès d’un appareil**, tapez le **Code d’approbation** affiché sur le nouvel appareil et choisissez **Approuver**, ou choisissez **Refuser**.

Une demande expire au bout de trois minutes. Une seule peut attendre à la fois.

## Appairer en HTTPS direct {#direct-https}

Utilisez ce mode sur votre propre réseau ou VPN, comme Tailscale, sans relais. [Activez d’abord l’accès direct](remote-access.md#enable-direct-access). Ensuite :

1. Ouvrez **Paramètres → Accès distant → Contrôle à distance**.
2. Sous **Appairage HTTPS direct**, choisissez une **Adresse HTTPS** puis **Créer un lien d’appairage HTTPS**.
3. Scannez le QR code ou ouvrez le lien sur l’autre appareil.

Sur un serveur sans écran, lancez plutôt `codenomad-rs pair` : voir [Serveur sans écran sur un réseau local](remote-access.md#headless-local-network).

### Détails et limites {#direct-https-details}

- Le lien suit la même règle, un seul usage pendant cinq minutes, et remplace tout lien non utilisé.
- Les applications CodeNomad vérifient un certificat généré à l’aide du lien. Si le certificat change, appairez de nouveau. Les navigateurs ont besoin d’un [certificat de confiance](remote-access.md#tls), sinon ils affichent un avertissement.
- Ces appareils n’utilisent que leur adresse HTTPS. **Arrêter le contrôle à distance** ne les déconnecte pas.
- Un navigateur garde un seul appairage par nom d’hôte : appairer un autre port sur le même nom le remplace.

## Gérer les appareils appairés {#paired-devices}

**Paramètres → Accès distant → Contrôle à distance** liste les **Appareils appairés** avec l’heure de leur **Dernière activité**. Choisissez **Renommer**, ou **Révoquer** pour couper aussitôt un téléphone perdu ou tout autre appareil.

- Un appareil expire après 30 jours sans utilisation.
- Au plus 32 appareils peuvent être appairés. Un nouveau lien d’appairage remplace alors l’appareil inutilisé depuis le plus longtemps. Les invitations et les demandes d’accès exigent que vous en révoquiez un d’abord.
- Si un appareil affiche **Révocation en attente**, choisissez **Révoquer** de nouveau avant de redémarrer.
- Changer le mot de passe du serveur ou arrêter le Contrôle à distance ne retire pas un appareil : choisissez **Révoquer**.

### Appairer de nouveau sans rien perdre {#re-pair}

1. Si un navigateur affiche **Appairer à nouveau cet appareil**, laissez la page ouverte : elle garde vos brouillons.
2. Sur votre ordinateur, créez un nouveau lien (en HTTPS direct, sur la même adresse).
3. Ouvrez le lien dans le même navigateur, puis revenez à la page. **Vérifier la connexion** contrôle tout de suite.

Dans une application CodeNomad, ouvrez le formulaire de connexion du serveur et collez le lien dans **Nouveau lien d’appairage**, ou scannez-le. Une action qui a échoué n’est pas rejouée : vérifiez si elle a eu lieu avant de la refaire.

## Disponibilité et durée {#lifetime}

- Le Contrôle à distance reste activé, et redémarre avec CodeNomad, jusqu’à ce que vous choisissiez **Arrêter le contrôle à distance**.
- Fermer un navigateur distant ne change rien. Fermer la fenêtre de bureau conserve l’accès.
- [Quitter complètement](desktop.md#windows-tabs) ou arrêter le serveur le met hors ligne jusqu’au prochain lancement.
- Pour le faire fonctionner sans l’application de bureau, utilisez un [serveur autonome](server.md).

## Ce qui est disponible à distance {#remote-surface}

Un appareil appairé a un accès large, pas un accès en lecture seule : il peut envoyer des prompts, lire des fichiers et accorder des permissions.

| Depuis un appareil appairé | |
| --- | --- |
| Projets, conversations, fichiers, permissions, questions | Oui |
| [Aperçus web](browser-sidecars.md#session-browser) | Tant que **Aperçus web** est activé |
| [Voix en direct](voice.md#conversation) | Oui |
| [Serveurs enregistrés](remote-access.md#saved-servers) | Oui, quand l’hôte l’autorise |
| **Redémarrer le serveur** et **Arrêter le serveur** dans **Paramètres → Info** | Oui. Ils déconnectent tous les appareils. Après un arrêt, relancez CodeNomad sur son ordinateur. |
| Pages des [SideCars](browser-sidecars.md#register-sidecar) | Pas par le Contrôle à distance. Un navigateur appairé en HTTPS direct le peut, avec **Ouvrir les SideCars en HTTPS**. |
| Connexion par mot de passe, démarrage ou arrêt du Contrôle à distance, liens d’appairage, révocation | Seulement sur l’ordinateur, sauf ci-dessous |

Depuis l’application de bureau, vous pouvez aussi gérer un serveur avec lequel elle est appairée : journaux d’OpenCode, appareils appairés et leurs liens, fichiers de configuration et, pour un serveur autonome, mises à jour.

## Serveur sans écran {#headless-server}

```sh
codenomad-rs serve --remote-control
```

Dans un terminal, cette commande affiche un lien d’appairage et un QR code. Pour un nouveau lien, lancez `codenomad-rs pair` sur le serveur, avec le même utilisateur et le même `--config` ou `CLI_CONFIG` que `serve`. Si `codenomad-rs` n’est pas dans votre `PATH`, lancez-le depuis son dossier avec `./codenomad-rs` (`.\codenomad-rs.exe` dans PowerShell).

Pendant que le tunnel fonctionne, `pair` donne un lien de tunnel ; `pair --address <address>` donne un lien HTTPS direct.

### Inviter quelqu’un {#invite-someone}

Une invitation est un lien pour un seul appareil qui reste valable plusieurs jours : `codenomad-rs pair --invite --name Ada`. Elle dure sept jours, ou de 1 à 30 avec `--days`. Partagez-la en privé.

- `pair --invites` liste les invitations et leur usage.
- `pair --revoke-invite Ada` en révoque une ; ajoutez `--with-devices` pour révoquer aussi l’appareil appairé.

Ces commandes ont besoin d’un tunnel en cours.

## Relais et confidentialité {#relay-privacy}

Le Contrôle à distance utilise [OpenTunnel](https://github.com/anomalyco/opentunnel) avec une adresse aléatoire. Le trafic est chiffré jusqu’à votre ordinateur, le relais ne peut donc pas le lire. Il peut voir les noms d’hôtes, les moments et les volumes. Une adresse impossible à deviner ne remplace pas l’appairage.

`CODENOMAD_REMOTE_CONTROL_API` désigne un OpenTunnel que vous hébergez. Protégez la configuration de CodeNomad comme un mot de passe : voir [Sécurité](security.md).

## Règle imposée par l’administrateur {#administrator-policy}

Pour interdire le Contrôle à distance sur un ordinateur, définissez `CODENOMAD_REMOTE_CONTROL=disabled` pour toute la machine, puis [quittez complètement](desktop.md#windows-tabs) et redémarrez. Cela bloque aussi l’appairage et les appareils appairés en HTTPS direct. Les Paramètres affichent **Désactivé par l’administrateur**, et vous pouvez toujours révoquer des appareils.

Une valeur absente ou vide ne fait rien. Toute autre valeur que `disabled` (la casse et les espaces autour sont ignorés) empêche le serveur de démarrer.

## Pont Telegram {#telegram-bridge}

Voir [Répondre depuis Telegram](direct.md#telegram).

## Pont Discord {#discord-bridge}

Voir [Répondre depuis Discord](direct.md#discord).

## Pont Slack {#slack-bridge}

Voir [Répondre depuis Slack](direct.md#slack).
