# Fichiers et Git

L’onglet **Fichiers** du panneau droit réunit la navigation dans les copies de travail, les changements locaux et l’historique des commits. Sélectionner une ligne est distinct d’ouvrir son lecteur central.

## Parcourir une copie de travail {#browse-workspace}

1. Ouvrez **Fichiers** et choisissez **Espace de travail**.
2. Sélectionnez **Worktree à consulter** pour changer de copie ; développez les dossiers au besoin.
3. Cliquez sur une ligne de fichier pour la sélectionner. Utilisez son œil pour ouvrir ou fermer l’aperçu central, même sans session active. Fermer l’aperçu revient à la vue du projet ; démarrer ou sélectionner une conversation le ferme.
4. Utilisez **Actualiser** si l’instantané visible doit être revérifié.

| Mode | Lectures | Effet sur la conversation |
| --- | --- | --- |
| Workspace | Fichiers de la copie parcourue | Aucun déplacement de session ni changement de branche |
| Changements | Changements de l’index et de la copie de travail | Modifications Git uniquement par des actions explicites |
| Commits | Historique paginé des commits et contenu des révisions | Historique en lecture seule ; aucune extraction |

Les dossiers développés le restent lors des changements de mode. Les dossiers visibles du Workspace reflètent d’eux-mêmes les fichiers créés, modifiés, renommés ou supprimés sur l’hôte du backend, au plus une fois toutes les cinq secondes pendant une activité continue ; les dossiers repliés et les autres worktrees ne sont relus que lorsque vous les affichez.

Les fichiers et dossiers ignorés par Git restent visibles par défaut. Activez **Paramètres → Avancé → Respecter les fichiers .gitignore** pour les masquer dans le Workspace et la recherche `@`. Les règles `.ignore` (y compris les négations `!`) s’appliquent toujours à la recherche `@` et priment sur `.gitignore`.

Les actions de ligne incluent **Copier le chemin** et, lorsque le client peut ouvrir les chemins du backend, des actions de gestionnaire de fichiers/éditeur/terminal comme **Ouvrir avec l'application par défaut**, **Afficher dans le dossier**, **Ouvrir dans le gestionnaire de fichiers** et **Ouvrir un terminal ici**. Les actions peuvent passer dans **Plus d'actions pour {name}** si l’espace manque ; le nom du fichier ou dossier remplace `{name}`. Un navigateur distant ne peut pas supposer qu’un chemin serveur est local à l’appareil ; voir [Contrôle à distance](remote-control.md). Sur Android, joindre des fichiers de l’appareil et enregistrer des pièces jointes ou des diagnostics ouvrent le sélecteur de fichiers système natif (Storage Access Framework).

Les fichiers `.mmd` du Workspace s’ouvrent en diagramme. **Afficher la source** permet de modifier le texte et **Afficher le diagramme** prévisualise le brouillon ; l’enregistrement reste explicite. Les mêmes [formats et limites Mermaid](conversations.md#mermaid) s’appliquent.

Les fichiers `.html` et `.htm` du Workspace s’ouvrent en aperçu rendu. **Afficher la source** permet de modifier et **Aperçu HTML** affiche le brouillon en cours. L’aperçu reste hors ligne : il ne charge aucun fichier externe ou voisin, et ses liens ne quittent pas la page.

## Rechercher du texte dans les fichiers {#search-file-contents}

1. Ouvrez **Fichiers** et choisissez **Espace de travail** sur le dossier ou le worktree à analyser. Cette recherche fonctionne aussi sans session active.
2. Saisissez une seule ligne de texte littéral Unicode dans **Rechercher dans les fichiers…** (les espaces sont conservés, jusqu'à 512 octets) et activez **Respecter la casse** si besoin.
3. Appuyez sur **Entrée** ou choisissez **Rechercher** pour lancer la recherche. Choisissez **Annuler** pendant l'analyse pour l'interrompre.
4. Sélectionnez un résultat pour ouvrir le fichier dans le lecteur source à la ligne correspondante (numérotée à partir de 1).

Les résultats comptent les lignes correspondantes (jusqu'à 100 lignes par recherche) et non le nombre d'occurrences sur une même ligne. Chaque résultat surligne les correspondances dans un extrait au budget de 400 octets (pouvant être élargi pour contenir une première correspondance plus longue) ; un extrait peut tout de même être raccourci même lorsque la recherche n'est pas tronquée. Lorsque le budget d'analyse ou la limite de 100 lignes arrête la recherche plus tôt, CodeNomad affiche un avis de troncature.

L'ouverture d'un résultat conserve votre brouillon de message, vos brouillons de fichiers non enregistrés, l'arborescence de **Espace de travail** et les résultats de recherche lorsque vous fermez le lecteur. Utilisez **Retour aux fichiers** pour revenir à l'arborescence tout en gardant vos résultats accessibles via **Afficher les résultats**, ou **Effacer la recherche** pour réinitialiser la requête et les résultats. Si le serveur connecté ne prend pas en charge la recherche de texte ou est saturé, CodeNomad indique que la recherche est indisponible sans repli vers une analyse locale. La recherche dans un fichier ouvert (**Ctrl/Cmd+F**) reste indépendante.

## Modifier le source et enregistrer sans risque {#edit-save}

1. Ouvrez un fichier texte du Workspace avec son œil.
2. Pour Markdown, choisissez **Afficher la source** pour modifier, ou **Aperçu Markdown** pour lire le rendu.
3. Modifiez et choisissez **Enregistrer**, ou appuyez sur **Ctrl/Cmd+S** lorsque l’éditeur a le focus. Modifiez ou effacez **Enregistrer le fichier** dans les [Raccourcis clavier](shortcuts.md).
4. Si le fichier a changé à l’extérieur, examinez la confirmation d’écrasement ; choisissez **Annuler** pour conserver votre brouillon sans écraser ce changement.

Si l’application de bureau ouvre une fenêtre de récupération des brouillons, utilisez **Copier** pour conserver les modifications listées avant de la fermer.

L’enregistrement écrit le fichier réel dans la copie parcourue, y compris un worktree lié ; il n’envoie pas de prompt et n’indexe/ne valide pas la modification. Le dialogue de conflit indique **Le fichier a été modifié par l'agent. Écraser les modifications de l'agent ?** ; traitez les changements de tout auteur externe avec la même prudence. L’enregistrement vérifie la version du fichier avant de le remplacer ; si une modification est détectée pendant l’enregistrement, celui-ci est refusé et votre brouillon est conservé pour vous permettre d’**Actualiser** ou d’**Enregistrer** à nouveau.

Si **Restaurer l’état précédent** est activé, rouvrez le même fichier dans le même projet et la même copie de travail après le redémarrage de l’application pour retrouver le brouillon. Si le fichier a changé sur le disque, CodeNomad garde le brouillon et signale le conflit. L’original n’est modifié que lorsque vous l’enregistrez. Chaque fenêtre de bureau conserve jusqu’à 32 brouillons de fichiers, dans la limite de 256 Kio au total. La fermeture d’une fenêtre se poursuit même avec un brouillon de fichier non enregistré ; les modifications qui n’ont pas pu être conservées s’ouvrent dans une fenêtre de récupération séparée avec **Copier**. **Actualiser** demande confirmation avant d’abandonner un brouillon.

Fermer le lecteur avec son bouton de fermeture final revient à la conversation ; la zone de saisie reste disponible sous le lecteur. Masquer le volet avec **Volet droit**, ou une fenêtre trop étroite pour lui, laisse le lecteur ouvert avec la largeur libérée ; réafficher le volet le conserve tel quel. Changer de session/worktree efface le lecteur sélectionné, sans promettre d’enregistrer son brouillon. Ouvrir un aperçu navigateur remplace le lecteur ; ouvrir un fichier remet cette vue en mode chat.

Sous Windows, macOS et Linux, choisissez **Fenêtre flottante** dans la barre du lecteur pour lire le document tout en discutant dans la fenêtre principale. Pour conserver le brouillon sans enregistrer le fichier, choisissez **Rattacher à la conversation** ou fermez la fenêtre du document. Fermer la fenêtre d’un aperçu web ferme cet aperçu. La fenêtre du document se masque quand vous changez d’onglet de projet et réapparaît à votre retour si le lecteur est toujours ouvert.

Remplacer ou fermer le lecteur affecte uniquement l’onglet de projet courant. Des onglets ouverts sur le même projet peuvent lire des fichiers différents ou garder un fichier à côté du chat, du web ou d’un contenu de Mission. Le choix source/rendu, la sélection dans l’éditeur et le défilement sont conservés lors des changements d’onglet tant que la cible et le modèle restent en mémoire. Le mode Fichiers est restauré par onglet ; les préférences de diff et de retour à la ligne restent partagées.

Le lecteur de source garde le retour à la ligne d’un fichier ou d’un onglet à l’autre et le rétablit avec l’état de la fenêtre.
Rouvrir un fichier source récent dans le même onglet de projet rétablit la sélection et la position de défilement.
La première ligne source visible reste à l’écran lors de l’actualisation du fichier ou du redimensionnement du lecteur.

## Aperçus bornés et en lecture seule {#preview-limits}

Dans l’aperçu Markdown rendu, sélectionnez le titre d’une section de détails pour la déplier ou la replier. Les détails sont repliés par défaut, sauf si le fichier indique `open`. Les liens relatifs ouvrent le fichier lié dans le lecteur, et les liens externes `http`/`https` ou `mailto` s’ouvrent dans votre navigateur système.

1. Ouvrez une image, un fichier binaire ou un changement historique avec l’œil.
2. Pour un diff, utilisez **Passer à la vue côte à côte** / **Passer à la vue unifiée**, le retour à la ligne et les commandes des régions inchangées au besoin.
3. Fermez le lecteur pour revenir au chat.

| Contenu | Comportement disponible |
| --- | --- |
| Texte du Workspace, dont le source Markdown | Modifiable avec enregistrement explicite |
| `.html` / `.htm` du Workspace | Aperçu rendu hors ligne ; **Afficher la source** pour modifier |
| Image du Workspace | Aperçu en lecture seule. Utilisez **+** et **−** pour zoomer, faites glisser l’image pour la déplacer ou choisissez **Ajuster à la fenêtre** pour rétablir la vue. |
| Autre contenu binaire | Solution de repli en lecture seule indiquant l’aperçu indisponible |
| Diff texte Changements/Commits | Comparaison en lecture seule, pas un éditeur pour l’un ou l’autre côté |
| Diff d’image Git | Images avant/après provenant exactement des révisions comparées |

Les lectures d’aperçu sont bornées ; un contenu volumineux/non pris en charge peut être indisponible plutôt que chargé sans limite. Les images historiques ne sont jamais remplacées par le fichier du worktree actuel. Ouvrez-le avec une application externe appropriée si disponible, sans changer sa révision uniquement pour obtenir un aperçu.

## Indexer, retirer de l’index et valider {#stage-commit}

1. Choisissez **Changements** et inspectez **Changements indexés** et **Changements**.
2. Utilisez **Indexer le fichier** / **Retirer de l'index**, sélectionnez plusieurs lignes pour l’action correspondante sur les fichiers sélectionnés, ou faites glisser les lignes entre les sections.
3. Saisissez un message en haut de **Changements indexés**, puis choisissez **Valider**.

Choisissez **Remplacer** pour modifier le commit de la branche indiquée à côté. **Remplacer** ignore les hooks de commit Git et reste indisponible lorsque HEAD est détaché. Si HEAD change, CodeNomad actualise le worktree et conserve le brouillon du message. Vérifiez la cible actualisée avant de choisir de nouveau **Remplacer**.

Les onglets ouverts à la racine d’un worktree et dans ses sous-dossiers partagent le même index Git. Si des changements indexés se trouvent hors du dossier ouvert, **Valider** est refusé. Ouvrez la racine du worktree pour les vérifier et les valider.

Les en-têtes de sections repliées restent des cibles de dépôt. Replier les sections ou changer de mode conserve leur état et le brouillon de message de commit. Une longue section affiche ses 200 premiers fichiers, puis une ligne comme **480 fichiers non affichés** avec **Afficher 200 de plus** pour révéler les suivants sur place ; les comptes des sections restent des totaux complets, et les fichiers courant, prévisualisé et sélectionnés restent affichés. Les plages Maj+clic ne couvrent que les lignes affichées, si bien qu’une action groupée n’inclut jamais un fichier que vous ne voyez pas. L’indexation/le retrait modifie l’index du worktree parcouru ; le commit enregistre seulement le contenu indexé. Retirer de l’index n’abandonne pas la modification du worktree.

Vérifiez les fichiers indexés avant de valider, surtout si des agents ou un autre client y écrivent aussi.

Chaque arbre de travail garde son propre brouillon de message de commit. La confirmation d’annulation des modifications indexées indique aussi les modifications non indexées concernées, même si le filtre d’espaces les masque.

## Lire l’historique des commits {#commit-history}

1. Choisissez **Commits** et sélectionnez un commit pour lire son message et ses fichiers modifiés.
2. Utilisez **Filtrer les commits chargés…** pour filtrer l’ensemble chargé, ou **Charger les commits précédents** pour récupérer une autre page.
3. Ouvrez un fichier modifié avec son œil.

L’historique texte compare le commit à son premier parent, ou à une base vide pour un commit racine. Il conserve HEAD et l’emplacement de la conversation. Le filtre porte sur les commits déjà chargés. Actualisez pour repartir de l’historique actuel après de nouveaux commits ; la pagination conserve son point de départ.

## Espaces et fins de ligne {#whitespace-line-endings}

1. Ouvrez **Paramètres → Avancé → Masquer les changements d'espaces**.
2. Désactivez ce réglage pour examiner les modifications non indexées portant uniquement sur les espaces, omises de Changements.
3. Vérifiez le diff réel et le contenu indexé avant de valider.

Le réglage est activé par défaut. Il masque principalement les modifications admissibles de texte suivi non indexé dans la liste Changements, les comptes, la sélection, l’indexation en masse et le glisser-déposer. Les fichiers masqués restent non indexés. Les fichiers indexés restent visibles, ainsi que les fichiers non suivis, ajoutés/supprimés/renommés et binaires.

La détection de Git pour la liste peut ignorer les espaces internes, les changements limités à CRLF et les sauts de ligne finaux ajoutés ou supprimés. Avec **Masquer les changements d'espaces** activé, la vue de diff ignore l’indentation et les espaces ou tabulations de fin de ligne. Une fois le réglage désactivé, CodeNomad compare les lignes sans retirer ces caractères : le remplacement d’un espace final par une tabulation marque la ligne comme modifiée. L’indexation et le commit portent sur le contenu réel, quel que soit le réglage d’affichage.

Quel que soit le réglage des espaces, la vue de diff normalise les fins de ligne et retire le marqueur d’ordre des octets initial avant de comparer les lignes. Si seuls ces octets changent, CodeNomad affiche une note au lieu de surligner des lignes. Inspectez les octets du fichier si les différences exactes comptent.

## Initialiser Git {#initialize-git}

1. Ouvrez **Changements** ou **Commits** dans un dossier qui n’est pas un dépôt.
2. Choisissez **Initialiser Git** ; l’action est immédiate, sans confirmation.
3. Attendez l’actualisation projet/session, puis indexez et validez explicitement lorsque vous êtes prêt.

L’initialisation crée `.git` dans le dossier explicitement ouvert ; elle n’initialise pas un parent et ne crée pas de premier commit. Si Git manque sur le backend, les conversations limitées au répertoire et la navigation Workspace restent possibles, mais l’initialisation et les opérations Git sont indisponibles. Voir [Projets](projects.md).
