# Fenêtres de bureau et données

## Fenêtres, onglets et service partagé {#windows-tabs}

1. Utilisez **Nouvelle instance** pour ouvrir un onglet vide dans la fenêtre actuelle, puis choisissez un projet.
2. Utilisez **Fenêtre → Nouvelle fenêtre** pour ouvrir une fenêtre séparée. Dans Rune sous Linux et macOS, le menu se trouve dans la fenêtre et le raccourci est respectivement `Ctrl+Alt+N` ou `Cmd+Option+N`. Dans Tauri et Electron, utilisez `Ctrl+Shift+N` ou `Cmd+Shift+N`.
3. Dans **Paramètres → Avancé**, activez **Focaliser la fenêtre existante au second lancement** pour revenir à une fenêtre ouverte au lieu d’en ouvrir une nouvelle.

Pour un projet local, le menu **Fichier** et la **Palette de commandes** ouvrent l’arbre de travail actif dans le gestionnaire de fichiers, le terminal ou un éditeur compatible. Les actions de ligne de **Fichiers → Espace de travail** ouvrent un fichier ou un dossier sur votre système.

Les onglets de projet, conversations sélectionnées et dispositions appartiennent à une fenêtre. Les sessions/messages OpenCode appartiennent au service natif OpenCode partagé : une autre fenêtre peut voir la même conversation. Fermer un onglet de projet ferme ce projet dans CodeNomad, pas ses sessions OpenCode ; rouvrez-le pour les retrouver. Une autre fenêtre qui affiche la même connexion de projet ferme aussi son onglet et affiche une notification ; les onglets ouverts séparément sur le même dossier ne sont pas concernés. Fermer une fenêtre entière, quitter ou recharger conserve les connexions de projet pour la restauration ; voir [Projets](projects.md). Ne considérez pas la fermeture des fenêtres comme une preuve qu’un agent ou une Mission planifiée s’est arrêté.

Les menus natifs de l’application utilisent la langue de l’interface de CodeNomad dès qu’une fenêtre est chargée ; ils restent en anglais jusque-là. **Aide → À propos de CodeNomad** (aussi dans le menu de l’application sur macOS) ouvre **Paramètres → Info** avec la version, les mises à jour et les diagnostics. **Aide → Soutenir CodeNomad** ouvre la page [Soutenir CodeNomad](sponsor.md) dans votre navigateur.

L’automatisation reste dans la fenêtre inspectée par l’agent, même si vous changez de fenêtre. L’agent peut lister les fenêtres locales disponibles avec `codenomad.inspect({targets:true})` et en inspecter une autre par son identifiant.
Dans la fenêtre de l’application, la souris et le clavier ne ciblent que la page principale. Pour l’aperçu web d’une conversation, utilisez les outils d’aperçu.

## Arguments de lancement de l’application {#desktop-cli}

Placez ces arguments après **l’exécutable desktop** (Tauri ou Electron), dans un terminal ou dans le champ **Cible** d’un raccourci Windows. Remplacez les chemins d’exemple par celui de votre exécutable.

| Argument | Effet |
| --- | --- |
| `--connect-server <name-or-url>` | Ouvre une fenêtre distante séparée, quelle que soit la valeur de `multiBackend`, avec une URL HTTP(S), un nom ou un identifiant enregistré. Voir [les connexions distantes](remote-access.md#connect-server). |
| `--folder <path>` | Ouvre un dossier de projet existant. Répétez l’argument pour plusieurs dossiers ; les chemins relatifs partent du répertoire de lancement. |
| `<path> ...` | Ouvre des dossiers de projet sans écrire `--folder`. **Tauri Windows, si l’application est déjà ouverte :** utilisez `--folder` devant chaque dossier. Mélanger des chemins seuls avec `--folder` annule aussi toute la demande d’ouverture de dossiers. |
| `--new-window` | Demande une nouvelle fenêtre, même lorsqu’un second lancement devrait normalement sélectionner la fenêtre existante. |

Les formes `--connect-server=<name-or-url>` et `--folder=<path>` fonctionnent aussi. Entourez de guillemets les chemins ou noms contenant des espaces. Pour ouvrir uniquement la fenêtre distante, utilisez `--connect-server` seul, sans dossier ni `--new-window`. Une fenêtre locale déjà ouverte traite la demande ; au démarrage, la restauration locale est différée sauf si la connexion échoue.

Dans **PowerShell** :

```powershell
& "C:\path\to\CodeNomad.exe" --connect-server "https://server.example:9898"
& "C:\path\to\CodeNomad.exe" --new-window --folder "D:\Projects\demo"
```

Dans la **Cible** du raccourci Windows, placez `"C:\path\to\CodeNomad.exe" --connect-server "https://server.example:9898"` (le `&` appartient à PowerShell). Sous Linux, utilisez l’AppImage, par exemple `./CodeNomad.AppImage --connect-server "https://server.example:9898"`.

Pour les profils desktop et la configuration, définissez `CODENOMAD_PROFILE` et `CLI_CONFIG` avant le lancement ; voir [Profils de données](#data-profiles). Les options d’écoute, TLS et d’authentification du backend sont dans la [référence CLI du serveur](server.md#cli-reference). Sous Tauri Windows, les arguments contenant `|` sont refusés ; utilisez une URL ou renommez le serveur enregistré.

## Préférences et restauration au démarrage {#preferences-startup}

1. Ouvrez les paramètres depuis la fenêtre à configurer. Les points d’entrée du bureau local focalisent l’unique fenêtre native Preferences avec le projet/la Location de cette fenêtre d’origine.
2. Dans **Général**, activez ou désactivez **Restaurer l’état précédent**.
3. Pour oublier la disposition enregistrée de cette fenêtre, utilisez **Effacer l’état de démarrage enregistré**. L’action s’applique immédiatement, sans confirmation.

La restauration peut rouvrir onglets d’espace de travail/SideCar et sessions actives, texte non envoyé, positions de défilement, panneaux, placement et zoom de fenêtre. C’est un état client par fenêtre, pas une copie de la base de conversations natives. L’effacer retire onglets, brouillons et disposition enregistrés ; cela ne supprime ni configuration CodeNomad ni conversations OpenCode. Enregistrez d’abord ailleurs tout brouillon non envoyé important.

Chaque onglet de projet retrouve sa propre sélection du panneau droit, son mode Fichiers ainsi que son lecteur et sa sélection de Mission, y compris lorsque plusieurs onglets affichent la même conversation. Les URL et l’historique du navigateur enregistrés se rouvrent à la demande ; voir [Aperçus navigateur et SideCars](browser-sidecars.md#session-browser).

La fenêtre Preferences ne possède pas d’état de restauration séparé : ces commandes ciblent la fenêtre qui l’a ouverte. Si cette fenêtre est fermée, ou inconnue parce que Preferences a été rouvert au lancement, elles suivent la dernière fenêtre utilisée ; une modification préparée pour une autre fenêtre n’est jamais appliquée, les commandes affichent d’abord la valeur de la nouvelle fenêtre. Pour régler une fenêtre précise, ouvrez Preferences depuis celle-ci. Les paramètres propres au projet utilisent aussi la Location d’origine ; ils restent indisponibles sans elle. Quand Preferences se rouvre au lancement, ils se reconnectent une fois ce projet ouvert ; tant que le dossier démarre encore, ou s’il est ouvert dans plusieurs onglets, ils restent indisponibles jusqu’à ce que vous ouvriez Preferences depuis la fenêtre voulue.

Les clients navigateur et distants utilisent les paramètres intégrés.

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
| Stockage natif Chromium/WebView associé au profil, sous les limites de plateforme | Configuration/préférences CodeNomad, clés vocales, SideCars et activation d’extensions si la configuration est partagée |
| Stockage d’aperçu natif dans son hôte/profil | Fichiers des projets ouverts ; données des serveurs distants |

Sur Tauri macOS, les profils délimités partagent le stockage WebKit système, les connexions et le cache ; n’utilisez pas les noms de profil comme isolation de sécurité des comptes. Electron stocke les données web dans son profil. La version installée et **Flux de mises à jour** ne sélectionnent jamais un autre profil. Les lancements de développement non empaquetés utilisent `dev` sauf sélection explicite.

## Supprimer un profil enregistré {#delete-profiles}

1. Dépliez **Profil de données** comme ci-dessus et actualisez la liste au besoin.
2. Choisissez le bouton de suppression du profil à retirer. Le profil ouvert n’en a pas.
3. Confirmez seulement après préservation des brouillons/connexions nécessaires. Inspectez tout rapport de suppression incomplète avant de réessayer.

La suppression retire onglets, brouillons, disposition et stockage web/cache/connexions détenus de ce profil, y compris un profil listé depuis une autre configuration. Elle préserve le profil ouvert, les conversations OpenCode et les fichiers de projet. Un profil ouvert ou dans un état inconnu ne peut pas être supprimé ; fermez les fenêtres CodeNomad concernées, actualisez la liste et réessayez. Le contenu non reconnu est conservé et signalé plutôt que supprimé largement.

Le stockage web, les connexions et le cache partagés de Tauri sur macOS sont conservés. Ce nettoyage n’est pas annulable : une conversation native survivante ne restaure pas un brouillon non envoyé supprimé. **Effacer l’état de démarrage enregistré** est l’action plus limitée pour seulement réinitialiser la fenêtre actuelle.

## Zoom et géométrie des panneaux {#zoom-panels}

1. Utilisez les commandes natives **Affichage → Zoom avant**, **Zoom arrière** ou **Taille réelle** ; clavier/molette suivent aussi la prise en charge de l’hôte.
2. Utilisez **Volet gauche** et **Volet droit** aux coins fixes extérieurs de l’en-tête pour basculer les panneaux. Épinglez/désépinglez les tiroirs si la disposition le permet.
3. Si les commandes ne tiennent plus, réduisez le zoom ou élargissez la fenêtre ; les dispositions étroites déplacent les commandes dans les menus et ferment les panneaux qui ne tiennent plus.

Les fenêtres principales locales et distantes réservent au moins 390 × 600 pixels CSS, mis à l’échelle par le zoom et bornés par la zone de travail du moniteur. Augmenter le zoom peut agrandir une fenêtre trop petite ; le diminuer ne réduit pas une fenêtre déjà plus grande. Preferences et les enfants d’aperçu navigateur ont leurs propres règles de taille.

Les panneaux laissent une largeur minimale de conversation. Un panneau ancré qui ne tient plus se ferme, le panneau droit en premier, puis revient quand la fenêtre a de nouveau la place, sauf si vous l’avez fermé pendant qu’il était ancré ; un panneau que vous ouvrez sans place flotte au-dessus de la conversation. Sous 420 pixels CSS de largeur de conversation, la chronologie se masque et les actions d’en-tête utilisent leur menu de débordement ; la préférence de chronologie est conservée. Ces changements géométriques ne modifient ni le brouillon ni la session native. Voir [Paramètres et disposition](settings.md) et [Aperçus navigateur et SideCars](browser-sidecars.md).
