# Signaler un bug et compiler

Quelque chose ne marche pas ? Commencez par le [Dépannage](troubleshooting.md), puis signalez-le.

## Signaler un bug {#report-a-bug}

1. Ouvrez **Paramètres → Info → Diagnostics**.
2. Choisissez **Signaler un bug** pour ouvrir le formulaire sur GitHub.
3. Dites ce que vous avez fait, ce que vous attendiez et ce qui s’est passé, relisez le texte, puis envoyez-le.

Le formulaire est rempli avec vos versions de CodeNomad et d’OpenCode, vos systèmes et les détails de l’application. **Copier dans le presse-papiers** et **Télécharger .txt** donnent un rapport plus complet qui peut contenir des chemins locaux et des adresses réseau : retirez ce qui est privé avant de le joindre, et vérifiez qu’il n’y a pas de secrets dans les captures d’écran et les journaux.

## Communauté et versions {#community}

| Où | Pour quoi |
| --- | --- |
| [Tickets](https://github.com/NeuralNomadsAI/CodeNomad/issues) | Chercher, puis signaler un bug ou demander une fonctionnalité. |
| [Pull requests](https://github.com/NeuralNomadsAI/CodeNomad/pulls) | Suivre et proposer des changements. |
| [Télécharger](download.md) | La dernière version stable. |
| [Toutes les versions](https://github.com/NeuralNomadsAI/CodeNomad/releases) | Les préversions et les notes de version. |
| [Code source](https://github.com/NeuralNomadsAI/CodeNomad) | [Licence MIT](../../../LICENSE). |

Pour la configuration propre à OpenCode, voir la [documentation d’OpenCode](https://opencode.ai/v2/docs/).

## Compiler depuis les sources {#build-from-source}

Clonez la branche `dev` du [dépôt](https://github.com/NeuralNomadsAI/CodeNomad), puis suivez [BUILD.md](../../../BUILD.md) pour les outils et les commandes de chaque plateforme.

### Compiler et vérifier {#build-and-validate}

Les vérifications à lancer sur un changement sont dans [CONTRIBUTING.md](../../../CONTRIBUTING.md).

## Structure du projet et contribution {#contribute}

Discutez d’abord de votre idée dans un ticket, puis ouvrez une pull request vers `dev`, avec les pages d’aide mises à jour si le comportement change. [CONTRIBUTING.md](../../../CONTRIBUTING.md) décrit l’organisation du projet.
