# Fenêtres de bureau et données

## Fenêtres, onglets et service partagé {#windows-tabs}

Sous Windows et Linux, ouvrez un menu puis survolez le titre d’un autre menu pour passer de l’un à l’autre.

1. Utilisez **Nouvel onglet** pour ouvrir un onglet vide dans la fenêtre actuelle, puis choisissez un projet.
2. Utilisez **Fenêtre → Nouvelle fenêtre** pour ouvrir une fenêtre séparée : `Ctrl+Shift+N` sous Windows, `Ctrl+Alt+N` sous Linux ou `Cmd+Option+N` sur macOS.
3. Dans **Paramètres → Avancé**, activez **Focaliser la fenêtre existante au second lancement** pour revenir à une fenêtre ouverte au lieu d’en ouvrir une nouvelle.

Pour un projet local, le menu **Fichier** et la **Palette de commandes** ouvrent l’arbre de travail actif dans le gestionnaire de fichiers, le terminal ou un éditeur compatible. Les actions de ligne de **Fichiers → Espace de travail** ouvrent un fichier ou un dossier sur votre système.

Les onglets de projet, conversations sélectionnées et dispositions appartiennent à une fenêtre. Les sessions/messages OpenCode appartiennent au service natif OpenCode partagé : une autre fenêtre peut voir la même conversation. Fermer un onglet de projet ferme ce projet dans CodeNomad, pas ses sessions OpenCode ; rouvrez-le pour les retrouver. Une autre fenêtre qui affiche la même connexion de projet ferme aussi son onglet et affiche une notification ; les onglets ouverts séparément sur le même dossier ne sont pas concernés. À la fermeture, à la relance ou au rechargement d’une fenêtre, CodeNomad libère les connexions de projet du serveur une fois l’état de la fenêtre enregistré. La restauration au lancement reconnecte les onglets enregistrés ; voir [Projets](projects.md). Le travail OpenCode et les Missions planifiées peuvent continuer après la fermeture de la fenêtre.

L’automatisation reste dans la fenêtre inspectée par l’agent, même si vous changez de fenêtre. L’agent peut lister les fenêtres disponibles, y compris celles des autres ordinateurs connectés à ce serveur, avec `codenomad.inspect({targets:true})` et en inspecter une autre par son identifiant.

Un agent peut ouvrir les **Paramètres** depuis la fenêtre principale, sélectionner la fenêtre `settings`, modifier les réglages et la fermer. Les mêmes confirmations s’appliquent en cas de modifications non enregistrées.
Dans la fenêtre de l’application, la souris et le clavier ne ciblent que la page principale. Pour l’aperçu web d’une conversation, utilisez les outils d’aperçu.

Les menus de l’application utilisent la langue de l’interface de CodeNomad dès qu’une fenêtre est chargée. **Aide → À propos de CodeNomad** ouvre **Paramètres → Info** avec la version, les mises à jour et les diagnostics. **Aide → Soutenir CodeNomad** ouvre la page [Soutenir CodeNomad](sponsor.md) dans votre navigateur.

## Arguments de lancement de l’application {#desktop-cli}

Placez ces arguments après l’exécutable de bureau (`CodeNomad`), dans un terminal ou dans le champ **Cible** d’un raccourci Windows. Remplacez les chemins d’exemple par celui de votre exécutable.

| Argument | Effet |
| --- | --- |
| `--new-window` | Demande une nouvelle fenêtre d’application dans le même profil (rattachée au backend local actif), même lorsque **Focaliser la fenêtre existante au second lancement** est activé. |
| `--uninstall` *(Windows)* | Supprime une installation Windows par utilisateur. Ajoutez `--quiet` pour une désinstallation silencieuse. |

Dans **PowerShell** :

```powershell
& "$env:LOCALAPPDATA\Programs\CodeNomad\CodeNomad.exe" --new-window
```

Dans la **Cible** du raccourci Windows, placez `"C:\path\to\CodeNomad.exe" --new-window` (le `&` appartient à PowerShell). Sous Linux, utilisez l’exécutable AppImage, par exemple `./CodeNomad-linux-x64-<version>.AppImage --new-window`.

Pour vous connecter à un autre serveur CodeNomad ou ouvrir des projets locaux et distants dans des onglets, utilisez **Parcourir** dans un onglet vide ou **Paramètres → Serveurs** ; voir [serveurs enregistrés](remote-access.md#saved-servers) et [onglets de projet distants](remote-access.md#remote-project-tabs).

Pour les profils desktop et la configuration, définissez `CODENOMAD_PROFILE` et `CLI_CONFIG` avant le lancement ; voir [Profils de données](#data-profiles). Les options d’écoute, TLS et d’authentification du backend sont dans la [référence CLI du serveur](server.md#cli-reference).

## Paramètres et restauration au lancement {#preferences-startup}

1. Ouvrez **Paramètres** depuis la fenêtre de bureau à configurer. La fenêtre native utilise l’emplacement du projet actif, y compris pour un projet distant enregistré.
2. Dans **Général**, activez ou désactivez **Restaurer l’état précédent**. Si le bouton est grisé pendant que la fenêtre applique un changement, attendez qu’il soit de nouveau disponible avant de quitter.
3. Avant de choisir **Effacer l’état de démarrage enregistré**, sauvegardez ailleurs les brouillons importants de toutes les fenêtres ouvertes dans ce profil. L’action réinitialise la liste des fenêtres et efface les données de démarrage et les positions enregistrées, sans demander de confirmation.

La restauration peut rouvrir les onglets d’espaces de travail ou de SideCars et les sessions actives, et rétablir les textes non envoyés, le défilement, les panneaux, la position des fenêtres et le zoom. Les onglets, brouillons et dispositions sont enregistrés par fenêtre. Chaque fenêtre ouverte applique l’effacement séparément. La configuration de CodeNomad et les conversations OpenCode sont conservées.

Chaque onglet de projet retrouve sa propre sélection du panneau droit, son mode Fichiers ainsi que son lecteur et sa sélection de Mission, y compris lorsque plusieurs onglets affichent la même conversation.

Effacer l’état de démarrage ou désactiver la restauration supprime l’historique des [aperçus web](browser-sidecars.md#session-browser) fermés dans les fenêtres ouvertes du profil. Les aperçus encore ouverts conservent leur page et leur historique de navigation.

Dans **Paramètres**, les commandes de restauration concernent la fenêtre d’origine ou la dernière fenêtre utilisée si celle-ci est fermée ou inconnue. Elles affichent les valeurs de la fenêtre visée avant d’appliquer un changement. Ouvrez **Paramètres** depuis la fenêtre ou l’emplacement de projet à configurer. À la réouverture au lancement, les commandes du projet se reconnectent après son ouverture. Si le dossier est ouvert dans plusieurs onglets, rouvrez **Paramètres** depuis l’onglet voulu.

Les applications web et mobiles affichent les paramètres dans la vue principale.

[Restaurer les onglets distants](projects.md#restore-remote-tabs).

## Profils de données de bureau {#data-profiles}

1. Dans les paramètres natifs **Paramètres → Général**, sous **Restaurer l’état précédent**, dépliez **Profil de données**. Il liste tous les profils de cet ordinateur avec leur taille, leur date de création et leur dernière utilisation, le profil ouvert en premier.
2. Sélectionnez le profil qu’ouvrira le prochain lancement, ou choisissez **Nouveau profil** et saisissez un nom de 1 à 64 lettres minuscules, chiffres, points, tirets ou tirets bas, commençant par une lettre ou un chiffre.
3. Choisissez **Redémarrer dans** pour basculer tout de suite ; sinon le profil choisi s’ouvre au prochain lancement. Sélectionner de nouveau le profil ouvert annule le changement.

Les profils d’une autre configuration sont listés mais ne peuvent pas être choisis ici. Sans choix mémorisé, un lancement empaqueté examine les profils par défaut, `dev` et `dev-v2` pour du travail restaurable et ouvre le plus récemment utilisé, ou le profil par défaut si aucun n’en contient. Choisir un profil ne déplace, ne fusionne ni ne supprime les données de profil.

`CODENOMAD_PROFILE` défini avant de lancer l’exécutable prime sur ce choix ; **Profil de données** affiche alors les profils sans permettre d’en choisir un. `default` ou `stable` sélectionne le profil par défaut, et un nom invalide empêche le lancement au lieu de sélectionner un autre profil. Par exemple, dans PowerShell, avant de lancer l’exécutable de bureau voulu :

```powershell
$env:CODENOMAD_PROFILE = "review"
```

Pour une configuration serveur indépendante, définissez aussi `CLI_CONFIG` vers un fichier de configuration distinct avant le lancement. La valeur par défaut est `~/.config/codenomad/config.yaml`. Un nom de profil seul ne change ni ce fichier ni le service OpenCode partagé.

| Isolé par un profil de données de bureau | Non isolé automatiquement |
| --- | --- |
| État de restauration fenêtres/onglets, brouillons non envoyés et portée singleton/backend du bureau | Sessions, messages, identifiants fournisseurs et exécution OpenCode |
| Stockage d’aperçu WebView intégré et SideCar associé à ce profil, sous les limites du système | Configuration/préférences CodeNomad, clés vocales, SideCars et activation d’extensions si la configuration est partagée |
| Stockage d’aperçu natif dans sa portée de profil/configuration | Fichiers des projets ouverts ; données des serveurs distants |

Sur macOS 14 et versions ultérieures, les aperçus WebKit intégrés et les SideCars utilisent des conteneurs `WKWebsiteDataStore` par profil gérés par macOS en dehors des dossiers de profil. Sur les versions antérieures, les aperçus web utilisent le stockage WebKit partagé et les SideCars un stockage non persistant. N’utilisez pas les noms de profil pour isoler des comptes. La version installée et **Flux de mises à jour** ne sélectionnent jamais un autre profil. Les builds de débogage non empaquetés utilisent le profil `dev` sauf sélection explicite.

## Supprimer un profil enregistré {#delete-profiles}

1. Dépliez **Profil de données** comme ci-dessus et actualisez la liste au besoin.
2. Choisissez le bouton de suppression du profil à retirer. Le profil ouvert n’en a pas.
3. Confirmez seulement après avoir enregistré ailleurs les brouillons utiles et préservé les connexions nécessaires. Supprimer un profil efface définitivement ses brouillons non envoyés. Avant de réessayer, consultez tout rapport de suppression incomplète.

La suppression retire les onglets, brouillons, la disposition et les données web dans les dossiers du profil, même si le profil listé relève d’une autre configuration. Le profil ouvert, les conversations OpenCode et les fichiers de projet sont préservés. Un profil ouvert ou dans un état inconnu ne peut pas être supprimé ; fermez les fenêtres CodeNomad concernées, actualisez la liste et réessayez. Le contenu non reconnu est conservé et signalé.

Sur macOS, supprimer un profil laisse intacts son stockage WebKit géré par le système et ses données de sites web. Pour réinitialiser les données de démarrage du profil ouvert, voir [**Effacer l’état de démarrage enregistré**](#preferences-startup).

## Zoom et géométrie des panneaux {#zoom-panels}

Survolez un contenu qui déborde pour afficher sa barre de défilement. Dans un tableau Markdown trop large, faites glisser la barre du bas pour voir les autres colonnes sans déplacer la conversation.

1. Utilisez **Affichage → Zoom avant**, **Zoom arrière** ou **Taille réelle** (`Ctrl++`, `Ctrl+-`, `Ctrl+0` sous Windows et Linux ; `Cmd++`, `Cmd+-`, `Cmd+0` sur macOS).
2. Utilisez **Volet gauche** et **Volet droit** aux coins fixes extérieurs de l’en-tête pour basculer les panneaux. Épinglez/désépinglez les tiroirs si la disposition le permet.
3. Si les commandes ne tiennent plus, réduisez le zoom ou élargissez la fenêtre ; les dispositions étroites déplacent les commandes dans les menus et ferment les panneaux qui ne tiennent plus.

Les fenêtres principales de bureau imposent une taille de contenu minimale (480 × 360 pixels logiques) et le zoom de l’application varie entre 50 % et 200 %. La fenêtre **Paramètres** et les fenêtres d’aperçu web ont leurs propres règles de taille.

Les panneaux conservent une largeur de conversation minimale de 390 pixels. Quand un panneau ancré ne tient plus, il se ferme, en commençant par celui de droite. Il revient quand la fenêtre a de nouveau de la place, sauf si vous l’avez fermé alors qu’il était ancré. Un panneau ouvert sans assez de place flotte au-dessus de la conversation. Sous 420 pixels de largeur de conversation, la chronologie se masque et sa préférence est conservée. Sous 480 pixels, les actions de l’en-tête passent toujours dans le menu de débordement ; elles peuvent aussi y passer à une largeur supérieure si la place manque. Ces changements de disposition préservent votre brouillon et votre session native. Voir [Réglages et disposition](settings.md) et [Aperçus web et SideCars](browser-sidecars.md).
