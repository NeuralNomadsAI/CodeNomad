# Raccourcis clavier

`Mod` désigne `Ctrl` sous Windows et Linux, et `Cmd` sur macOS. Voici les valeurs par défaut : vous pouvez [les changer](#customize).

## Raccourcis courants {#renderer-defaults}

| Pour | Appuyez sur |
| --- | --- |
| Trouver une action (palette de commandes) | `Mod+Shift+P` |
| Commencer une conversation | `Ctrl+Alt+N` dans l’application Windows, `Mod+Shift+N` ailleurs |
| Ouvrir un [nouvel onglet](projects.md#new-instance-launcher) | `Mod+N` |
| Conversation précédente ou suivante | `Mod+Shift+[` ou `Mod+Shift+]` |
| Onglet de projet précédent ou suivant | `Mod+[` ou `Mod+]` |
| Envoyer le message | `Enter` |
| Aller à la ligne | `Shift+Enter` ou `Mod+Enter` |
| Arrêter l’agent | `Escape` deux fois, en moins d’une seconde |
| Chercher dans l’historique de la conversation | `Mod+F` |
| Aller au champ de message | `Mod+P` |
| Choisir le modèle | `Mod+Shift+M` |
| Dicter | `Mod+Shift+D` : un appui pour démarrer et arrêter, ou maintenez pour parler |
| Fermer la vue de la conversation (rien n’est supprimé) | `Mod+Shift+W` |
| [Fermer l’onglet de projet](projects.md#close-stop) | `Mod+W` |

### Autres valeurs par défaut {#more-shortcuts}

| Pour | Appuyez sur |
| --- | --- |
| Onglet de projet 1 à 9 | `Mod+1` à `Mod+9` |
| Conversation 1 à 9 de la liste | `Mod+Shift+1` à `Mod+Shift+9` |
| Renommer l’onglet de projet qui a le focus | `F2` |
| Votre message précédent ou suivant | `Alt+ArrowUp` ou `Alt+ArrowDown` ; `Mod+Alt+ArrowUp` ou `Mod+Alt+ArrowDown` sur macOS |
| Résultat de recherche précédent ou suivant | `Shift+Enter` ou `Enter` |
| Choisir l’agent ou la variante du modèle | `Mod+Shift+A` ou `Mod+Shift+T` |
| Ouvrir les réglages d’OpenCode | `Mod+Shift+L` |
| Prompt précédent ou suivant, dans le champ de message | `ArrowUp` ou `ArrowDown` |
| Effacer le message en cours d’écriture | `Mod+K` |
| Quitter le champ de message ou le mode shell | `Escape` |
| Envoyer [de l’autre façon](conversations.md#follow-ups) (file d’attente ou injection) | `Alt+Enter` ou `Mod+Shift+Enter` ; seulement `Cmd+Shift+Enter` sur macOS |
| Passer les outils bloquants en arrière-plan | `Mod+B` |
| Envoyer une question à part (`/btw`) | `Mod+Enter` |
| Enregistrer le fichier ouvert | `Mod+S` |

Si votre configuration met `promptSubmitOnEnter` à `false`, `Mod+Enter` envoie et `Enter` va à la ligne.

## Trouver une action {#discover-commands}

Ouvrez la palette de commandes et tapez une partie d’un nom. Elle trouve les actions, les sections des Paramètres, les conversations déjà chargées dans vos projets ouverts et les fichiers du projet courant. Les commandes que vous avez définies sont dans le menu `/` du champ de message.

**Ouvrir l’aide**, aussi sous **Aide → Aide de CodeNomad**, ouvre ce guide dans votre navigateur.

## Enregistrer, désactiver et réinitialiser {#customize}

1. Ouvrez **Paramètres → Raccourcis clavier** et trouvez l’action avec **Filtrer les raccourcis**.
2. Choisissez **Modifier**, puis appuyez sur les touches. Elles sont enregistrées aussitôt.
3. **Effacer le raccourci** le retire, **Réinitialiser** rétablit celui par défaut et **Tout réinitialiser** retire tous vos changements.

Un avertissement apparaît quand deux actions partagent des touches : changez l’une d’elles. Des actions comme **Compacter la session** n’ont pas de raccourci tant que vous ne leur en donnez pas un.

Vos raccourcis s’appliquent partout où la même configuration CodeNomad est utilisée. Ils ne changent pas les raccourcis propres à OpenCode ni les raccourcis de menu ci-dessous. `F6` et `Shift+F6` sont réservées pour passer d’une zone à l’autre de la fenêtre.

## Raccourcis de menu {#native-keys}

Les menus de bureau ont des raccourcis fixes que vous ne pouvez pas changer.

| Action du menu | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Nouvelle fenêtre | `Ctrl+Shift+N` | `Ctrl+Alt+N` | `Cmd+Option+N` |
| Fermer la fenêtre | Menu / fermeture de la fenêtre | `Ctrl+Alt+W` | `Cmd+Option+W` |
| Réduire | Bouton de la fenêtre | Bouton de la fenêtre | `Cmd+M` |
| **Recharger** et **Forcer le rechargement** | `Ctrl+R`, `Ctrl+Shift+R` | `Ctrl+R`, `Ctrl+Shift+R` | `Cmd+R`, `Cmd+Shift+R` |
| **Taille réelle**, **Zoom avant**, **Zoom arrière** | `Ctrl+0`, `Ctrl++`, `Ctrl+-` | `Ctrl+0`, `Ctrl++`, `Ctrl+-` | `Cmd+0`, `Cmd++`, `Cmd+-` |
| **Plein écran** | `F11` | `F11` | `Ctrl+Cmd+F` |
| **Outils de développement** | `Ctrl+Alt+I` | `Ctrl+Alt+I` | Aucun |

Dans un onglet de navigateur, le navigateur garde certaines touches pour lui, comme `Mod+N`, `Mod+W` ou `Mod+Shift+N` : enregistrez-en d’autres, ou installez l’application web. Si un raccourci n’atteint jamais CodeNomad, choisissez-en un autre plutôt que de modifier les raccourcis du système ou des réglages de sécurité.

## Dispositions de clavier et saisie {#layouts-ime}

Les raccourcis avec chiffres et crochets suivent la position de la touche : ils fonctionnent donc sur les claviers AZERTY et QWERTZ. Les applications Windows, macOS et Linux, Chrome et Edge affichent le caractère de chaque touche, comme `Ctrl+&` pour le premier onglet sur un AZERTY français. Ailleurs, vous voyez le caractère américain.

Quand le focus est sur la conversation ou sur rien, ce que vous tapez va dans le champ de message. Pendant que vous composez des caractères avec une méthode de saisie, les touches tapent du texte.
