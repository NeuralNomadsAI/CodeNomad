# Fenêtres et données sur ordinateur

Utiliser plusieurs fenêtres, fermer ou quitter, et gérer ce que l’application de bureau enregistre.

## Fenêtres, onglets et service partagé {#windows-tabs}

Choisissez **Fenêtre → Nouvelle fenêtre**, ou appuyez sur Ctrl+Maj+N sous Windows, Ctrl+Alt+N sous Linux ou Cmd+Option+N sur macOS. Pour revenir plutôt à la fenêtre ouverte quand vous relancez CodeNomad, activez **Paramètres → Avancé → Focaliser la fenêtre existante au second lancement**.

Chaque fenêtre garde ses onglets et sa disposition. Les conversations sont partagées : toutes les fenêtres, et l’OpenCode de votre terminal, les voient.

### Fermer ou quitter {#close-quit}

| Ce que vous fermez | Ce qui continue de tourner |
| --- | --- |
| [Un onglet de projet](projects.md#close-stop) | Ses conversations. Si une autre fenêtre affiche la même connexion au projet, son onglet se ferme aussi. |
| Une fenêtre, ou **Quitter CodeNomad** | Le serveur CodeNomad, avec les conversations, les Missions et les téléphones connectés. |
| **Paramètres → Info → Dépannage → Arrêter le serveur** | OpenCode seulement. Les Missions et l’accès depuis le téléphone attendent que vous rouvriez CodeNomad, ou votre prochaine ouverture de session sur l’ordinateur si [**Lancer au démarrage**](opencode.md#login-start) est activé. |

Les agents qui disposent des outils de bureau de CodeNomad peuvent lire et utiliser ses fenêtres, **Paramètres** compris.

## Arguments de lancement {#desktop-cli}

| Argument | Effet |
| --- | --- |
| `--new-window` | Ouvre une autre fenêtre, même si **Focaliser la fenêtre existante au second lancement** est activé. |
| `--uninstall` (Windows) | Supprime une installation propre à l’utilisateur. Ajoutez `--quiet` pour le faire en silence. |

Dans PowerShell :

```powershell
& "$env:LOCALAPPDATA\Programs\CodeNomad\CodeNomad.exe" --new-window
```

Dans le champ **Cible** d’un raccourci Windows, laissez de côté le `&`. Sous Linux, ajoutez l’argument après le nom de l’AppImage.

Pour ouvrir des projets d’autres ordinateurs, voir [les serveurs enregistrés](remote-access.md#saved-servers).

## Paramètres et restauration au démarrage {#preferences-startup}

**Paramètres → Général → Restaurer l’état précédent** ramène vos onglets, les conversations ouvertes, les messages non envoyés, les positions de défilement, les panneaux, l’emplacement des fenêtres et le zoom. Les conversations sont conservées, que l’option soit activée ou non.

La désactiver efface aussitôt, sans demander, les fenêtres, onglets et brouillons non envoyés enregistrés, et la réactiver ne les fait pas revenir. Mettez d’abord à l’abri les brouillons importants de toutes les fenêtres.

**Effacer l’état de démarrage enregistré** efface, sans demander, les fenêtres, onglets et positions enregistrés ainsi que l’historique des [aperçus web](browser-sidecars.md#session-browser) fermés. Mettez d’abord à l’abri les brouillons importants non envoyés de toutes les fenêtres. Les réglages de CodeNomad restent.

La fenêtre **Paramètres** affiche les réglages de projet de la fenêtre qui l’a ouverte. Dans un navigateur et sur mobile, les paramètres s’affichent dans la vue principale.

## Profils de données {#data-profiles}

Un profil de données garde à part un jeu de fenêtres, d’onglets, de brouillons et de connexions aux sites des aperçus, par exemple pour essayer quelque chose sans toucher à votre installation habituelle.

1. Ouvrez **Paramètres → Général** et dépliez **Profil de données**.
2. Sélectionnez un profil, ou choisissez **Nouveau profil** et nommez-le.
3. Choisissez **Redémarrer dans …** pour changer maintenant. Sinon, il s’ouvre au prochain démarrage.

| Propre à chaque profil | Commun à tous les profils |
| --- | --- |
| Fenêtres et onglets enregistrés, brouillons non envoyés | Conversations OpenCode et connexions aux fournisseurs |
| Stockage des aperçus web et des SideCars (limité sur macOS, voir plus bas) | Réglages de CodeNomad, fichiers des projets et données des serveurs distants |

Ne comptez pas sur les profils pour séparer des comptes ou pour la sécurité.

### Choisir un profil de l’extérieur {#profile-variables}

Définissez ces variables avant de démarrer CodeNomad :

- `CODENOMAD_PROFILE` choisit le profil ; vous ne pouvez alors plus en choisir un dans **Paramètres**. Un nom non valide empêche CodeNomad de démarrer.
- `CLI_CONFIG` désigne un autre fichier de configuration de CodeNomad. Celui par défaut est `~/.config/codenomad/config.yaml`.

```powershell
$env:CODENOMAD_PROFILE = "review"
```

Sur macOS, le stockage web est géré par macOS en dehors du profil. Avant macOS 14, tous les profils partagent le stockage des aperçus web et les SideCars n’en gardent aucun.

## Supprimer un profil enregistré {#delete-profiles}

1. Dépliez **Profil de données** et choisissez le bouton de suppression d’un profil.
2. Confirmez.

Cela supprime définitivement ses brouillons, ses onglets, sa disposition et, sous Windows et Linux, les connexions aux sites des aperçus : mettez d’abord à l’abri ce dont vous avez besoin. Les conversations OpenCode et les fichiers des projets restent. Sur macOS, les connexions des aperçus et les autres données de sites restent aussi.

Vous ne pouvez pas supprimer le profil ouvert, ni un profil en cours d’utilisation : fermez ses fenêtres et actualisez la liste. Si quelque chose n’a pas pu être supprimé, CodeNomad dit ce qui reste.

## Zoom et panneaux {#zoom-panels}

- Zoomez de 50 % à 200 % avec **Affichage → Zoom avant**, **Zoom arrière** et **Taille réelle** (Ctrl +, Ctrl -, Ctrl 0 ; Cmd sur macOS).
- Ouvrez et fermez les panneaux latéraux avec **Volet gauche** et **Volet droit** aux coins de l’en-tête.
- Quand une fenêtre devient étroite, les panneaux se ferment et les boutons passent dans des menus. Un panneau ancré revient dès qu’il y a la place. Votre brouillon est conservé.
- Pour faire défiler un tableau large, survolez-le et faites glisser la barre en bas.
