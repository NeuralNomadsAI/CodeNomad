# Fournisseurs et comptes

Connectez les services qui font tourner vos modèles, puis suivez ce qu’il leur reste. Les connexions sont enregistrées par le serveur OpenCode : elles valent pour tous vos projets et pour les autres applications qui l’utilisent.

## Connecter un fournisseur de modèles ou de recherche {#connect}

1. Avec un dossier ouvert, ouvrez **Paramètres → Fournisseurs**.
2. Sous **Modèles**, choisissez un fournisseur dans **Sélectionner un fournisseur**, puis **Connecter**.
3. Choisissez une **Méthode d’authentification** si on vous la demande : clé API, OAuth ou commande. Avec OAuth, utilisez **Ouvrir la page d’autorisation**, et ne collez un code que s’il est demandé.
4. Dans une conversation, ouvrez le sélecteur **Modèle** et choisissez un modèle.

Ne partagez ni le lien ni le code d’autorisation. Une connexion qui vient d’une variable d’environnement est en lecture seule ici : modifiez plutôt la variable.

Les fournisseurs de recherche se connectent de la même façon sous **Recherche web**, avec une clé API.

## Choisir les modèles affichés {#models}

- Dans le sélecteur **Modèle**, cherchez par nom et utilisez **Ajouter aux favoris**. Les favoris et les modèles récents viennent en premier.
- Pour raccourcir la liste, choisissez **Gérer les modèles** à côté d’un fournisseur et décochez les cases. **Tout afficher** les fait revenir. Les modèles sont seulement masqués dans CodeNomad.
- Certains modèles proposent des niveaux de **Réflexion**, choisis à côté du modèle. Le choix s’applique à vos messages suivants.

## Choisir et gérer les comptes {#accounts}

Vous pouvez enregistrer plusieurs connexions pour un même fournisseur.

- **Ajouter un compte** (+) en ajoute une.
- **Compte actif** choisit celle qui est utilisée.
- **Renommer le compte** et **Supprimer le compte** agissent sur le compte actif.

**Supprimer le compte** agit aussitôt, sans confirmation. Un changement fait ici vaut pour tous les projets et applications qui utilisent ce serveur OpenCode. Supprimer une connexion n’efface ni vos conversations ni votre compte chez le fournisseur.

### Limites de la sélection automatique {#automatic-selection}

**Sélection automatique du compte** apparaît dès qu’un fournisseur a deux comptes enregistrés et la prend en charge. CodeNomad passe alors à un autre compte à mesure que les quotas s’épuisent.

| Fournisseur | Comptes entre lesquels il peut basculer |
| --- | --- |
| OpenAI | Connexions par abonnement Codex (pas les clés API, ni la connexion ChatGPT sans chiffres d’utilisation) |
| OpenCode Go | Clés Go, ou connexions et clés OpenCode Console pour Go seulement |
| Anthropic | La connexion Claude Pro/Max d’OpenCode (pas celle de Claude Code) |
| Google | Connexions `gemini-cli` ou `antigravity` ; le quota est vérifié par famille de modèles |
| GitHub Copilot | Connexions dont les requêtes premium sont lisibles (pas Enterprise) |
| Formules de codage | Clés Z.AI, Zhipu AI, Kimi for Coding et MiniMax |

- CodeNomad quitte un compte plein avant votre prochain message ou après un refus pour quota.
- Pendant qu’un agent travaille, il quitte aussi un compte à 95 % d’une fenêtre de quota, ou à 90 % avec trois conversations ou plus sur ce fournisseur. Un compte que vous choisissez vous-même au-delà reste jusqu’à ce qu’il soit plein.
- Un compte dont le quota restant est inconnu peut être essayé pour OpenCode Go, Console, Anthropic et Google.

### Quand un quota est épuisé {#quota-restart}

La conversation affiche **Quota épuisé**. Si la réinitialisation est annoncée dans les 26 heures, CodeNomad relance la conversation à ce moment-là, et **Annuler** sur l’avis l’en empêche. Les fournisseurs du tableau ci-dessus ont besoin que **Sélection automatique du compte** soit activée, ce qui demande deux comptes enregistrés ; les autres n’ont besoin de rien.

Si **Sélection automatique du compte** est activée et qu’un autre compte est libre, CodeNomad bascule et relance aussitôt. Si la relance ne peut pas être envoyée, CodeNomad réessaie et affiche l’avis.

Les sous-agents, les conversations de Mission, les tours que vous avez arrêtés et les conversations qui ont avancé depuis ne sont pas relancés. Après un échec, regardez la conversation avant de renvoyer quelque chose.

## Utilisation, comptes de tokens et connexions expirées {#usage}

**Utilisation** dans le panneau droit montre les fenêtres de quota, les heures de réinitialisation et les soldes communiqués par le fournisseur de la conversation ouverte. Une mesure absente ne signifie ni que l’utilisation est nulle ni qu’il reste de la capacité, et les coûts des tokens affichés sous les messages ne sont pas votre facture.

**Paramètres → Avancé → Solde de crédits du fournisseur** (désactivé par défaut) ajoute les soldes de crédits.

La [FAQ d’Antigravity](https://antigravity.google/docs/faq/) de Google indique qu’utiliser un logiciel tiers avec une connexion Antigravity enfreint ses conditions et peut entraîner la suspension ou la résiliation du compte.

### Ce que montrent certains fournisseurs {#usage-details}

| Fournisseur | À savoir |
| --- | --- |
| OpenCode Console | Les requêtes sur 24 heures, 7 jours et 30 jours, puis par modèle. |
| Modèles OpenCode gratuits | Vos requêtes gratuites sur 24 heures, rapportées à une référence de 800 ; la limite réelle peut différer. |
| OpenAI | Une des méthodes de connexion ChatGPT n’a pas de chiffres d’utilisation : choisissez **Consulter l’utilisation ChatGPT**. |
| Claude | `anthropic` lit la connexion d’OpenCode. `claude-agent` et `claude-code` lisent la connexion Claude Code sur l’ordinateur qui exécute CodeNomad, qui peut être un autre compte. |
| OpenRouter | **Plafond de la clé** n’apparaît que pour une clé avec une limite de dépense. Une URL de base personnalisée doit être une adresse HTTPS publique. |
| GitHub Copilot | Quantité utilisée et totale, ou **Illimité**. |
| Kimi | Plafonds sur cinq heures, par semaine et par mois. |

- Pour une erreur 401 ou 403 d’OpenCode Console, vérifiez la connexion, son identifiant d’organisation et sa permission **Usage > Read**.
- Pour une clé OpenCode Go expirée, créez-en une nouvelle dans [OpenCode Console](https://opencode.ai/console/login) sous **Account → Personal API keys**, puis connectez-la de nouveau.
- Pour **L’utilisation est temporairement indisponible.** ou **Impossible de joindre OpenCode Console.**, vérifiez le réseau et actualisez.

### Variables d’environnement facultatives pour l’utilisation {#usage-environment}

Certaines mesures d’utilisation demandent qu’une variable soit définie pour le serveur CodeNomad avant son démarrage. Redémarrez le serveur après un changement.

| Utilisation | Variable |
| --- | --- |
| Cursor | `CURSOR_ACCESS_TOKEN`, ou `CURSOR_TOKEN` |
| Ollama Cloud | `OLLAMA_CLOUD_COOKIE` |
| OpenCode Go (utilisation supplémentaire) | `OPENCODE_GO_WORKSPACE_ID` et `OPENCODE_GO_AUTH_COOKIE` ensemble |
| ZenMux | `ZENMUX_PLATFORM_API_KEY` (pas la clé utilisée pour les modèles) |
| exe.dev | `EXE_DEV_USAGE_TOKEN` |
| Command Code | `COMMAND_CODE_API_KEY`, quand aucune connexion enregistrée n’est disponible |

Pour l’utilisation d’équipe de Cursor, votre compte doit avoir le droit de lire le tableau de bord de l’équipe. Gardez les jetons et les cookies hors de l’historique du shell, des captures d’écran et des rapports.

## Recherche web par défaut et choix par projet {#web-search}

1. Dans **Paramètres → Fournisseurs**, ouvrez **Recherche web** et connectez un fournisseur de recherche s’il lui faut une clé.
2. Choisissez **Recherche par défaut** pour tous les projets.
3. Utilisez **Pour le projet courant** pour choisir autre chose dans un projet.

Les changements s’enregistrent tout seuls. **Désactivé** coupe la recherche, **Fournisseur automatique** laisse OpenCode choisir, et **Par défaut / hérité** garde ce qui est configuré ailleurs. Enregistrer une clé ne la sélectionne pas, et les clés sont communes à tous les projets. **Déconnecter** supprime une clé enregistrée.

## Fournisseurs vocaux {#voice}

Sous **Voix** dans **Paramètres → Fournisseurs**, ajoutez OpenAI, Gemini ou un service compatible avec l’API vocale d’OpenAI. Ce sont des réglages du serveur CodeNomad, qui ne demandent aucun projet ouvert. [Voix](voice.md#configure) permet de choisir entre eux.

## Génération et stockage des images {#images}

Ouvrez **Images** dans **Paramètres → Fournisseurs**. Les deux réglages valent pour tous les projets.

- **Génération d’images** est sur **Activée, modèle automatique**. Choisissez un modèle, ou **Désactivée**. Les agents n’ont l’outil d’image que tant qu’un fournisseur connecté propose un modèle d’image.
- **Stocker les images une seule fois** garde une seule copie de chaque nouvelle image jointe ou générée, au lieu d’une dans chaque message.

Ce sont deux fonctions expérimentales d’OpenCode, affichées seulement si votre version d’OpenCode les a. Si un autre fichier de configuration prend le dessus, ou si l’enregistrement masquait d’autres réglages, **Images** vous dit quel fichier modifier.

Pour créer et affiner des images dans une conversation, voir [l’extension Design](extensions.md#design).
