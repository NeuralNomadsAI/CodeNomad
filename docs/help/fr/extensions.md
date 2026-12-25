# Extensions de panneau

Une extension ajoute un onglet au panneau droit de CodeNomad, alors qu’une [intégration](integrations.md) donne de nouveaux outils aux agents d’OpenCode.

## Trouver une extension {#browse}

Ouvrez **Personnaliser le panneau droit**, dépliez **Extensions** et utilisez **Rechercher des extensions**. La liste contient vos extensions installées et le [catalogue en ligne](https://github.com/NeuralNomadsAI/CodeNomad-Panels).

## Installer une extension {#install}

1. Choisissez **Installer…** sur une entrée du catalogue, ou **Installer depuis un ZIP…** pour un paquet obtenu ailleurs.
2. Vérifiez l’auteur, le dépôt et les permissions.
3. Cochez **Je fais confiance à ce paquet et à son auteur**, puis choisissez **Installer**.

Une nouvelle extension est activée pour tous les projets.

Une extension exécute le code de quelqu’un d’autre, et ni sa présence dans la liste ni le nom de l’auteur ne prouvent qui l’a écrite. Quand vous le pouvez, comparez son SHA-256 avec celui publié par une source à laquelle vous faites confiance.

## Sur ordinateur et sur le web {#rune}

Les extensions fonctionnent dans l’application de bureau et dans le client web. Dans l’application de bureau, **Détacher en fenêtre flottante** en sort une du panneau droit, et **Rattacher au panneau** la ramène.

## Activer ou désactiver {#activate-scope}

Utilisez la case à cocher de l’extension dans **Personnaliser le panneau droit**. Le choix vaut pour tous les projets du serveur auquel vous êtes connecté, pas seulement pour votre appareil. **Réinitialiser** rétablit la disposition et laisse les extensions telles quelles.

## Mettre à jour ou supprimer {#replace-remove}

- **Changer de version…**, ou un ZIP avec le même identifiant, remplace l’extension après une nouvelle vérification. Ses réglages sont conservés.
- **Supprimer…**, puis **Confirmer la suppression**, efface l’extension avec ses réglages et ses notes.

Un panneau fourni avec une intégration ou un plugin OpenCode se met à jour tout seul quand la nouvelle version a le même auteur et le même dépôt et ne demande aucune nouvelle permission. Si une extension se comporte de façon inattendue, désactivez-la d’abord.

## Ce qu’une extension peut faire {#permissions-sandbox}

Une extension s’exécute dans un bac à sable, sans accès direct à vos fichiers, au réseau, à vos identifiants ou à OpenCode. Elle n’obtient que ce que la vérification énumère, le tout d’un coup quand elle est activée. Les agents et les skills qu’elle ajoute sont différents : ils vont dans la configuration globale d’OpenCode et agissent hors du bac à sable, y compris dans les applications d’OpenCode.

Le bac à sable n’est pas une garantie : une extension hostile peut tout de même perturber l’application, ne lui confiez donc jamais de secrets. Une extension autorisée à lire les prompts d’images pourrait les transmettre.

Ajouter du texte au champ de message ne l’envoie jamais.

### Tickets, pull requests et notes {#work-items}

- Les tickets et les pull requests viennent du dépôt distant `upstream` du projet, ou sinon d’`origin`, lus avec votre `gh`, `glab` ou `tea` connecté. Les dépôts publics de github.com, gitlab.com, codeberg.org et gitea.com peuvent être lus sans eux. CodeNomad ne stocke aucun jeton.
- Quand une extension demande un worktree, CodeNomad vous interroge d’abord, puis y déplace la conversation et ses sous-agents. Une branche `pr-N` n’a pas de branche amont : envoyez-la avec votre commande Git habituelle.
- Les notes sont conservées sur le serveur, par projet, et ont besoin de Git. Les clones et les worktrees d’un même dépôt les partagent.

## Créer des images avec l’extension Design {#design}

**Design** est une extension pour créer des images avec un agent et les comparer côte à côte.

1. [Connectez un fournisseur](providers.md#images) qui propose un modèle d’image.
2. [Installez **Design**](#install), ouvrez son onglet et choisissez **Ouvrir la conversation Design**.
3. Décrivez ce qu’il vous faut et envoyez. L’agent pose quelques questions, annonce combien d’images il fera, puis les crée et les critique.

Les images sont enregistrées dans `.codenomad/design/` du dossier du projet. CodeNomad les exclut de Git ; pour en valider une, utilisez `git add -f`.

Annuler un tour ou écraser une image peut faire perdre des fichiers : copiez ailleurs ceux que vous voulez garder.

### Conversation Design {#design-conversation}

Chaque dossier de projet ou worktree a la sienne. L’ouvrir n’envoie rien. **Nouvelle conversation Design** repart avec une table lumineuse vide. Utilisez un modèle qui accepte les images, pour que l’agent voie ce qu’il a fait.

### Table lumineuse {#design-light-table}

La **Table lumineuse** montre les images de la conversation affichée, les plus récentes d’abord. Sélectionnez-en une pour la voir en plus grand et en petites tailles, ou utilisez **Comparer** pour en mettre deux côte à côte.

**Partir de**, **Affiner**, **Variantes**, **Enregistrer dans le projet…** et les autres actions ne font qu’écrire une demande dans le champ de message. Rien n’est généré tant que vous ne l’envoyez pas. **Images par tour** va de 1 à 4, 3 par défaut.

### L’utiliser sans CodeNomad {#design-without-codenomad}

Tant que Design est activé, son agent et ses skills sont des fichiers ordinaires dans la configuration globale d’OpenCode : le terminal et l’application de bureau d’OpenCode les ont donc aussi, même quand CodeNomad est fermé. Désactivez Design pour les retirer. CodeNomad garde un fichier que vous avez modifié et cesse de le mettre à jour, et votre propre agent `design` ou vos skills `design-*` l’emportent.

Sur un ordinateur sans CodeNomad, copiez le [dossier de contenu Design](https://github.com/NeuralNomadsAI/CodeNomad-Panels/tree/main/design/opencode), avec son `NOTICE.md` et sa licence, dans le dossier `.opencode/` d’un projet ou dans `~/.config/opencode/`, puis choisissez l’agent **design**.

L’agent et les skills adaptent [Open Design](https://github.com/nexu-io/open-design) (Apache-2.0) et [taste-skill](https://github.com/Leonxlnx/taste-skill) (MIT). L’extension réutilise du code de l’extension MCP Assets (MIT).
