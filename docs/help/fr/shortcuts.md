# Raccourcis clavier

## Découvrir les commandes et ouvrir l’aide {#discover-commands}

1. Ouvrez **Palette de commandes** avec `Ctrl+Shift+P` sous Windows/Linux ou `Cmd+Shift+P` sous macOS, ou utilisez son bouton/entrée de menu visible.
2. Tapez une partie d’un libellé, un mot-clé, plusieurs mots, un chemin de fichier ou un identifiant de session `ses_…` (par exemple, `parametres` trouve `Paramètres`). Les correspondances exactes et par préfixe apparaissent en premier, une recherche vide n’affiche que les commandes dans l’ordre des catégories, la disponibilité dépend de la vue active, des confirmations ouvertes et des capacités du serveur, et les commandes dotées d’un raccourci actif l’affichent à côté de l’action quand la place le permet (y compris dans le menu de débordement de l’en-tête) :
   - **Commandes et Paramètres** : actions de l’application et accès direct à **Paramètres des notifications**, **Réglages vocaux**, **Accès distant**, **Fournisseurs**, **SideCars**, **Journaux OpenCode** et **À propos de CodeNomad** ; une recherche non vide ajoute **Chat**, **Raccourcis clavier**, **Missions**, **Avancé** ainsi que, lorsqu’ils sont pris en charge par le serveur, **Serveurs**, **Stats** et **Fichiers de configuration** dans **Paramètres**. Les commandes personnalisées se trouvent dans le menu `/` du compositeur.
   - **Sessions ouvertes** : lors d’une recherche non vide, sessions déjà chargées dans les onglets de projets ouverts et autorisés de cette fenêtre (jusqu’à 100 par recherche, sans ouvrir de projet fermé ni charger d’historique supplémentaire).
   - **Fichiers** : lors d’une recherche non vide, chemins correspondants du checkout sélectionné dans **Espace de travail** pour le projet actif (jusqu’à 100 en fin de liste, même lorsque le panneau **Fichiers** est masqué ou sans session active, hors répertoires et chemins `.git`, ouverts dans le lecteur **Espace de travail** sans créer de session).
3. Exécutez **Ouvrir l’aide** pour ouvrir ce guide dans la langue actuelle de l’interface, dans un contexte de navigateur externe. Le menu natif **Aide → Aide de CodeNomad** ouvre le même guide. **Soutenir CodeNomad** (menu natif **Aide → Soutenir CodeNomad**) ouvre de la même façon la page [Soutenir CodeNomad](sponsor.md).

L’aide laisse la vue et le brouillon intacts. Une commande découvrable n’a pas nécessairement un raccourci personnalisable : le gestionnaire couvre 69 actions configurables principales sur l’ensemble des clients plus 7 actions de bureau locales (parcours de dossier, dossier du projet, terminal et éditeurs), soit 76 au total, et non chaque action de la palette ou du menu. Il inclut des commandes de palette comme **Compacter la session**, **Supprimer les outils et raisonnements de la session**, **Annuler le dernier message**, **Rétablir le dernier message**, **Ouvrir l’aide**, **Soutenir CodeNomad** et **À propos de CodeNomad**, qui commencent sans raccourci (**Aucun raccourci**).

## Enregistrer, désactiver et réinitialiser {#customize}

1. Ouvrez **Paramètres → Raccourcis clavier** et utilisez **Filtrer les raccourcis** pour trouver l’action ou une combinaison de touches.
2. Choisissez **Modifier**, puis appuyez sur la combinaison voulue dans **Appuyez sur une combinaison de touches**. La capture enregistre cette affectation.
3. Utilisez **Effacer le raccourci** (×) pour retirer l’affectation de cette action du moteur de rendu, **Réinitialiser** pour sa valeur par défaut, ou **Tout réinitialiser** pour toutes les affectations du moteur de rendu.
4. Résolvez les avertissements de chaque ligne en conflit ; les conflits sont signalés, pas désactivés silencieusement.

Les affectations sont enregistrées dans la configuration d’interface CodeNomad et affectent les clients qui la partagent. Elles ne modifient pas les raccourcis CLI/TUI d’OpenCode ni les accélérateurs de menu natif. Sous Windows et Linux, les menus d’application dans la fenêtre affichent les raccourcis actifs à côté des actions correspondantes lorsque l’espace le permet. La capture suspend les raccourcis du moteur de rendu, mais ne peut pas suspendre ceux du système ou du menu natif. **Annuler**, la perte de focus, la fermeture de la section ou la sortie de la fenêtre termine la capture. Les modificateurs seuls et la composition IME sont ignorés ; Tab/Shift+Tab simple déplace le focus, et `F6`/`Shift+F6` seuls sont réservés à la navigation du focus entre les régions de l’interface et les panneaux flottants.

## Valeurs par défaut du moteur de rendu {#renderer-defaults}

`Mod` désigne `Ctrl` sous Windows/Linux et `Cmd` sous macOS. Ce sont des valeurs par défaut, pas des garanties que le système/l’hôte natif transmettra la touche. La portée compte : une même touche peut servir une autre action dans un onglet vide, dans la zone de saisie ou la recherche.

| Action | Valeur par défaut |
| --- | --- |
| Ouvrir la palette de commandes | `Mod+Shift+P` |
| **Nouvel onglet** (onglet de projet) / **Parcourir les dossiers** (onglet vide et prêt) | `Mod+N` |
| Fermer l’onglet de l’application | `Mod+W` |
| Onglet d’application précédent / suivant | `Mod+[` / `Mod+]` |
| Onglet d’application 1–9 | `Mod+1` à `Mod+9` |
| Renommer l’onglet (contexte d’onglet) | `F2` |
| Nouvelle session | `Ctrl+Alt+N` (application de bureau Windows) ; `Mod+Shift+N` (navigateur et autres applications de bureau) |
| Fermer la session | `Mod+Shift+W` |
| Session précédente / suivante | `Mod+Shift+[` / `Mod+Shift+]` |
| Onglet de session 1–9 | `Mod+Shift+1` à `Mod+Shift+9` |
| OpenCode | `Mod+Shift+L` |
| Rechercher dans l’historique de session | `Mod+F` |
| **Message utilisateur précédent** / **Message utilisateur suivant**, aussi dans **Plus d'actions** du prompt | `Alt+ArrowUp` / `Alt+ArrowDown` (Windows, Linux) ou `Mod+Alt+ArrowUp` / `Mod+Alt+ArrowDown` (macOS) |
| Résultat suivant / précédent (recherche focalisée) | `Enter` / `Shift+Enter` |
| Focaliser / Effacer la saisie | `Mod+P` / `Mod+K` |
| Ouvrir le sélecteur de modèle / d’agent | `Mod+Shift+M` / `Mod+Shift+A` |
| Sélectionner une variante de modèle | `Mod+Shift+T` |
| Dicter (toucher pour démarrer ou arrêter, maintenir pour parler) | `Mod+Shift+D` |
| Déplacer les outils bloquants en arrière-plan (saisie) | `Mod+B` |
| Envoyer la saisie | `Enter` |
| Envoyer avec le comportement de suivi alternatif | `Alt+Enter` (Windows, Linux) ou `Mod+Shift+Enter` |
| Insérer une nouvelle ligne | `Shift+Enter` ou `Mod+Enter` |
| Prompt précédent / suivant (saisie) | `ArrowUp` / `ArrowDown` |
| Quitter la saisie / Quitter le mode shell | `Escape`, selon le contexte de saisie |
| Arrêter la session | Appuyer deux fois sur `Escape` ; le premier appui affiche une confirmation |
| Envoyer une question annexe (fenêtre `/btw`) | `Mod+Enter` |
| Enregistrer le fichier (éditeur de travail) | `Mod+S` |

Si l’envoi par Entrée est désactivé, **Envoyer la saisie** vaut par défaut `Mod+Enter` et **Insérer une nouvelle ligne** vaut `Enter` ou `Shift+Enter`. Un raccourci explicitement remplacé prime sur cette valeur. Utilisez le gestionnaire pour voir l’affectation effective. Sous macOS, `Option+Return` reste un saut de ligne : seul `Cmd+Shift+Return` envoie avec le comportement alternatif ; le menu **Plus d'actions** de la zone de saisie propose le même choix (**Mettre le message en file d'attente** ou **Injecter maintenant**) pendant qu’une session travaille. Les actions de **Plus d'actions** dotées d’un raccourci actif l’affichent à côté de l’action quand la place le permet. **Effacer la saisie** exécute l’action Effacer propre à la zone de saisie, y compris dans le premier brouillon d’une nouvelle conversation. Session précédente/suivante parcourt la liste ; ce n’est pas l’historique **Retour**/**Avancer** de type navigateur de la barre latérale, qui n’a pas de raccourci.

## Touches natives et interception par la plateforme {#native-keys}

Les touches natives sont fixes et restent actives après modification ou désactivation des raccourcis de l’interface. Dans l’application de bureau Windows, **Nouvelle fenêtre** utilise `Ctrl+Shift+N`, donc **Nouvelle session** utilise par défaut `Ctrl+Alt+N`. Dans le navigateur sous Windows, **Nouvelle session** utilise par défaut `Ctrl+Shift+N`. `Mod+W` reste affecté à **Fermer l’onglet d’application**, tandis que **Fermer la fenêtre** utilise `Ctrl+Alt+W` sous Linux et `Cmd+Option+W` sous macOS. `F6` et `Shift+F6` seuls sont toujours réservés à la navigation entre régions.

| Action native | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Nouvelle fenêtre | `Ctrl+Shift+N` | `Ctrl+Alt+N` | `Cmd+Option+N` |
| Fermer la fenêtre | Menu / fermeture de fenêtre | `Ctrl+Alt+W` | `Cmd+Option+W` |
| Réduire | Contrôle de fenêtre | Contrôle de fenêtre | `Cmd+M` |
| **Actualiser** / **Forcer l’actualisation** (Windows); **Recharger** / **Forcer le rechargement** (Linux, macOS) | `Ctrl+R` / `Ctrl+Shift+R` | `Ctrl+R` / `Ctrl+Shift+R` | `Cmd+R` / `Cmd+Shift+R` |
| Taille réelle / Zoom | `Ctrl+0` / `Ctrl++` / `Ctrl+-` | `Ctrl+0` / `Ctrl++` / `Ctrl+-` | `Cmd+0` / `Cmd++` / `Cmd+-` |
| Plein écran | `F11` | `F11` | `Ctrl+Cmd+F` |
| Outils de développement | `Ctrl+Alt+I` | `Ctrl+Alt+I` | — |

Dans un onglet ordinaire de navigateur web, les raccourcis réservés par le navigateur (`Mod+N`, `Mod+W`, `Mod+Shift+N`, `Mod+Shift+W`, `Mod+1`–`9`, `F5`, `F12` et `Mod+V`) restent au navigateur sauf si vous les réaffectez dans **Paramètres → Raccourcis clavier** ou exécutez CodeNomad dans une fenêtre d’application installée ; dans la zone de saisie web, les touches imprimables seules ou avec Alt restent dédiées à la saisie de texte. Si une affectation n’atteint jamais CodeNomad, choisissez une autre combinaison plutôt que de désactiver la sécurité ou de changer les touches globales du système.

## Dispositions clavier et saisie de texte {#layouts-ime}

Sous Windows, le gestionnaire affiche la disposition active du clavier. Pour les chiffres et les crochets, les raccourcis indiquent la touche à presser, par exemple `Ctrl+&` pour le premier onglet de projet sur un clavier AZERTY français.

Quand vous cliquez sur un autre onglet de projet avec une conversation ouverte, les flèches font défiler la conversation et vous pouvez écrire directement dans le brouillon. Dans la liste des sessions, une lettre mène à une session par son initiale. Utilisez `Mod+P` pour revenir à la saisie.

Les raccourcis de la rangée de chiffres et des crochets utilisent les positions physiques des touches pour la capture, l’exécution et les conflits, y compris sur AZERTY/QWERTZ. Les autres touches utilisent leurs valeurs logiques. Capturez sur le clavier prévu, puis vérifiez le résultat affiché.

Pendant la composition IME, la saisie de texte prime. L’historique des prompts et les actions Échap dépendent aussi du focus, de l’état du sélecteur/shell et de l’opération actuelle ; ne supposez pas qu’ArrowUp ou Échap soit toujours une action globale inconditionnelle. Sur ordinateur, l’envoi place le focus sur la conversation pour que les flèches, les touches de défilement par page et Espace la fassent défiler ; taper un caractère revient à la zone de saisie avec ce caractère, et **Activer la saisie** y revient avant d’utiliser l’historique des prompts.

[Nouvel onglet](projects.md#new-instance-launcher).
