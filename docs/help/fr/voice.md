# Dictée, lecture et conversation vocale

Les fonctions vocales sont disponibles sur ordinateur, dans les navigateurs compatibles et dans les applications mobiles.

## Configurer la voix {#configure}

Ouvrez **Paramètres → Voix**. Sur ordinateur, la fenêtre de paramètres native s’ouvre aussi pour un projet distant enregistré. Dans le navigateur, les paramètres sont dans la vue principale et le microphone exige un contexte sécurisé. Les cartes **Dictée**, **Lecture** et **Conversation** affichent leur état.

1. Dans la fenêtre de bureau **Paramètres**, ou dans l’application Android, choisissez le [moteur de cet appareil](#desktop-dictation) sous **Dictée**. Le navigateur et l’application iPhone utilisent l’API.
2. Pour la dictée par API et la lecture, ouvrez **Identifiants API** depuis l’une des deux cartes. Renseignez **Clé API** et, si besoin, **URL de base**, **Modèle de transcription** et **Modèle vocal**. Pour utiliser deux services, activez **Fournisseurs séparés pour l'entrée et la sortie**, remplissez leurs champs et cliquez sur **Enregistrer**.
3. **Lecture** indique le **Fournisseur**. Réglez **Voix par défaut**, **Mode de lecture** et **Format de sortie**, puis cliquez sur **Enregistrer**.

Les paramètres et clés vocaux appartiennent à la configuration du serveur CodeNomad connecté, pas au projet sélectionné ni à la connexion fournisseur OpenCode. Les autres clients qui la partagent les utilisent. Les clés enregistrées sont masquées : un champ vide conserve la valeur ; **Effacer la clé enregistrée** prévoit sa suppression à l’enregistrement. Une direction sans point d’accès ni clé propres peut utiliser les paramètres partagés ; un point d’accès séparé nécessite sa clé et une clé séparée nécessite son point d’accès. Lors d’un changement de point d’accès, fournissez explicitement la clé voulue et vérifiez la configuration enregistrée ; ce changement efface la clé enregistrée de cet emplacement plutôt que de l’envoyer à un autre hôte.

Le backend peut aussi utiliser `OPENAI_API_KEY` et `OPENAI_BASE_URL` comme valeurs partagées par défaut. Effacer une clé enregistrée ne retire pas un identifiant fourni par l’environnement ; changez cet environnement côté backend et redémarrez-le pour supprimer ce repli.

| Réglage | Sens / valeur par défaut |
| --- | --- |
| URL de base | Racine API compatible OpenAI, par défaut `https://api.openai.com/v1`. L’entrée utilise `audio/transcriptions` ; la sortie utilise `realtime` (WebSocket, WAV) pour les modèles `gpt-realtime-*` et `audio/speech` pour les autres modèles TTS. |
| Modèle de transcription / Modèle d’entrée | Modèle accepté par le point d’accès STT ; par défaut `gpt-transcribe`. |
| Modèle vocal / Modèle de sortie | Modèle accepté par le point d’accès TTS ; par défaut `gpt-realtime-2.1-mini`. |
| Voix par défaut | Identifiant de voix fournisseur ; par défaut `alloy`. Ce n’est pas un sélecteur de voix système. |
| Flux continu | Valeur par défaut. Commence la lecture à l’arrivée de l’audio, si le fournisseur et le navigateur prennent en charge le format sélectionné. |
| Mis en mémoire tampon | Attend la réponse audio complète avant lecture. |
| Format de sortie | `mp3`, `wav`, `opus` ou `aac` ; par défaut `mp3`. La compatibilité varie selon le navigateur/fournisseur. |

Ce sont des demandes au service configuré, pas une garantie que chaque point d’accès compatible implémente chaque modèle, voix ou format.

## Tester l’entrée et la sortie {#test}

1. Enregistrez d’abord les changements de point d’accès, clé, modèle et voix.
2. Choisissez **Tester l'entrée API**, accordez l’accès au microphone, parlez, puis **Arrêter l'enregistrement**. Vérifiez la transcription reçue.
3. Choisissez **Tester la lecture** pour entendre l’extrait ; **Arrêter l'extrait** l’arrête.

Le test de lecture utilise immédiatement le mode et le format sélectionnés, mais le point d’accès, la clé, le modèle et la voix viennent des paramètres enregistrés. **Tester l'entrée API** envoie l’audio au fournisseur API configuré, quel que soit le moteur de dictée. Aucun prompt de conversation n’est envoyé. Le fournisseur peut facturer ces tests.

## Dicter un prompt {#dictate}

1. Gardez **Saisie vocale du prompt** activée dans **Voix** (elle l’est par défaut).
2. Dans **Plus d'actions**, cochez **Mode dictée** (cocher l’un des modes vocaux y bascule directement et affiche son bouton à côté de **Plus d'actions**).
3. Utilisez le même micro de la zone de saisie, à côté de **Plus d'actions**, pour les projets locaux et les projets distants enregistrés. Touchez-le pour dicter les mains libres et touchez-le de nouveau pour arrêter, ou maintenez-le, parlez, puis relâchez ; quand il a le focus, Espace et Entrée font de même. `Mod+Shift+D` ([Dicter](shortcuts.md#renderer-defaults)) fonctionne de la même façon depuis toute la conversation et active le **Mode dictée**. Autorisez l’accès au micro si demandé. `Escape` annule, tout comme changer de conversation, quitter la fenêtre ou fermer la zone de saisie. Avec **Système** sous Windows, cliquez sur le bouton ou utilisez le raccourci une fois au lieu de le maintenir. Avec **Hex (local)** ou la reconnaissance vocale d'un téléphone, une ligne au-dessus de la zone de saisie montre les derniers mots pendant que vous parlez ; le texte entre dans le brouillon quand vous arrêtez. Avec **Fournisseur API**, rien ne s'affiche avant l'arrêt. Sur un ordinateur lent, la ligne de Hex cesse de se mettre à jour ; tout l'enregistrement est tout de même transcrit.
4. Relisez le texte. Il remplace la sélection d’origine si le brouillon et la sélection n’ont pas changé ; sinon, choisissez **Insérer la transcription** en mode normal ou **Ignorer la transcription** avant de dicter de nouveau. Pour envoyer aussitôt, appuyez sur votre touche d’envoi ou choisissez **Envoyer** pendant que CodeNomad écoute : le texte rejoint le brouillon et le message part. S’il ne peut pas être inséré, rien n’est envoyé. Sinon, la dictée n’envoie jamais le brouillon.

Les enregistrements locaux Hex s’arrêtent à 120 secondes. Les enregistrements API s’arrêtent automatiquement à la limite de taille de requête (environ 49 secondes pour la capture WAV sur ordinateur, ou jusqu’à 120 secondes dans la limite de taille du navigateur) et sont transcrits automatiquement.

### Choisir un moteur sur cet appareil {#desktop-dictation}

Dans **Paramètres → Voix → Dictée** de l’application de bureau ou Android, réglez **Moteur de dictée sur cet appareil**. Le choix s’applique à tous les projets de cet appareil. **Fournisseur API** utilise les réglages du serveur du projet connecté. Tant que vous n’avez rien choisi, la dictée utilise le service de transcription du serveur, ou **Système** s’il n’y en a pas.

**Système** est la saisie vocale de l’appareil, proposée sous Windows et sur les téléphones sous Android 12 ou plus récent dotés d’une reconnaissance vocale sur l’appareil.

- **Windows :** cliquez sur le micro de la zone de saisie. CodeNomad y place le curseur et ouvre la saisie vocale de Windows (Windows + H), qui affiche sa propre barre, écrit le texte et gère l’arrêt et la langue. Elle utilise la [reconnaissance vocale en ligne](https://support.microsoft.com/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc-fec94565-c4bd-329d-e59a-af033fa5689f) : votre voix est envoyée à Microsoft.
- **Android :** touchez le micro pour commencer et de nouveau pour arrêter, ou maintenez-le et relâchez, pour obtenir le texte. Aucune clé API n’est nécessaire et l’audio reste sur le téléphone. Il écoute dans la langue de l’application, sinon dans celle du système. Si le téléphone n’a pas cette langue, la dictée échoue et, sous Android 13 ou plus récent, son téléchargement est demandé au téléphone ; réessayez une fois la langue installée.

- Si le moteur enregistré est indisponible, choisissez ici **Hex (local)** s’il est proposé, ou **Fournisseur API**. Sur un Mac Intel ou sous macOS antérieur à la version 15, utilisez **Fournisseur API**.
- Voix indique ce qui manque à Hex, le volume à télécharger pour chaque composant et le total. Un clic sur **Activer Hex** vérifie et réutilise les fichiers compatibles, télécharge ce qui manque, puis sélectionne Hex dès qu’il est prêt. Suivez la progression dans Voix ; utilisez **Annuler l’activation de Hex** pour arrêter et **Reprendre l’activation de Hex** lorsque l’action est proposée. En cas d’échec ou d’annulation, le moteur précédent reste sélectionné. Rouvrir les préférences, sélectionner **Hex (local)** déjà prêt ou dicter avec ne déclenche aucun téléchargement.
- Hex est proposé sur les configurations compatibles : Windows x64/arm64, Mac Apple Silicon sous macOS 15 ou plus récent, Linux x64/arm64 avec glibc 2.36 ou plus récente et les bibliothèques requises par Hex. Les Mac Intel et les systèmes Linux avec une glibc plus ancienne ou musl sont incompatibles. Le moteur et les modèles sont séparés de l’installateur CodeNomad ; aucun terminal ni clé API n’est nécessaire.

Ubuntu 24.04 satisfait au prérequis glibc, contrairement à Ubuntu 22.04. Hex détecte la langue parlée parmi les [langues du modèle Parakeet](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3), dont le français et l’anglais. Cette liste est indépendante de la langue de l’application.

Hex charge son modèle en arrière-plan dès le début de l’enregistrement et le garde prêt pendant trois minutes après la dernière dictée.

Dans un onglet de projet de l’application de bureau, utilisez le microphone du composeur pour un projet local ou distant. **Hex (local)** transcrit hors ligne sur cet appareil, y compris pour un projet WSL. **Fournisseur API** transmet l’audio via le serveur du projet sélectionné. Relisez le texte dans le composeur.

## Lire les messages à voix haute {#playback}

1. Utilisez **Lire le message** sur un message, ou la même action sur un appel d’outil, lorsque TTS est disponible. Sans synthèse vocale sur le serveur, Windows et Android lisent avec la voix de l’appareil.
2. Utilisez **Arrêter la lecture** sur la même commande pour l’arrêter ; démarrer une autre lecture arrête celle en cours.
3. Changez la voix, le mode ou le format dans **Lecture**, ou le modèle dans **Identifiants API**, puis enregistrez.

La lecture utilise la projection textuelle CodeNomad, pas une capture d’écran racontée : les octets binaires/d’images et les reçus d’autorisation ne sont pas du contenu vocal. Elle n’exécute pas de prompt et ne change pas le modèle OpenCode sélectionné.

## Conversation vocale {#conversation}

Dans une session d'un serveur enregistré, Gemini Live et OpenAI Realtime s'exécutent sur ce serveur avec ses réglages et clés de fournisseur, selon le moteur choisi sur cet appareil ; chaque serveur enregistré demande son propre consentement.

Dans **Conversation**, choisissez un **Moteur de conversation** :

- **Classique** nécessite seulement une voix : la [lecture](#playback) du serveur dans un format compatible ou, à défaut, la voix de l’appareil sous Windows et Android. Dans **Plus d'actions**, cochez **Mode conversation**, puis utilisez le bouton haut-parleur à côté de **Plus d'actions** pour le démarrer ou l’arrêter. CodeNomad lit le résumé `spoken` terminé de chaque réponse dans la session principale active. Le mode s’applique à l’onglet du projet jusqu’à ce que vous le décochiez ou rechargiez la page.
- **Gemini Live** et **OpenAI Realtime** ont chacun leur **Clé API**, leur **Modèle** et une **Voix** facultative. Enregistrez les réglages du fournisseur choisi. Ouvrez la session cible, cochez **Mode conversation** dans **Plus d'actions**, activez le bouton haut-parleur à côté de **Plus d'actions**, puis choisissez **Accepter et démarrer** quand la boîte de dialogue du fournisseur s’affiche. Autorisez le microphone.

Si le fournisseur devient indisponible pendant que la boîte de dialogue est ouverte, choisissez **Réglages vocaux** pour ouvrir la carte **Conversation**.

Le modèle vocal peut lire l’état de la session fixée au démarrage, la dernière réponse visible et les erreurs récentes. Il n’a pas accès aux fichiers. Quand vous lui demandez de transmettre une demande à l’agent, il l’envoie directement comme un message de votre part, sans confirmation à l’écran. Le [mode de permissions de la conversation](permissions.md#conversation-mode) et les questions de l’agent s’appliquent toujours.

Le serveur autorise une seule conversation en direct à la fois par utilisateur connecté, ou par appareil appairé avec le Contrôle à distance. **Arrêter** coupe l’audio en laissant la transcription ouverte. Celle-ci reste en mémoire jusqu’à la fermeture de la fenêtre ; les demandes envoyées à l’agent restent dans la session. En démarrer une autre met fin à la première. La conversation s’arrête aussi après deux minutes sans parole, si la session cible change ou si vous fermez la fenêtre. Après une coupure réseau, par exemple du Wi-Fi à la 4G, elle se reconnecte seule et continue. Il n’y a pas de bascule vers un autre fournisseur.

Avec OpenAI Realtime, **Interrompre la réponse** coupe la lecture et demande l’annulation de la réponse en cours. Avec Gemini Live, **Arrêter la lecture** coupe seulement le son sur cet appareil : Gemini peut poursuivre sa réponse et envoyer des demandes à l’agent.

### Parler dans un fil direct {#direct-talk}

Ouvrez un fil dans **Fil direct**, touchez le micro du champ de réponse et parlez. Après un court silence, vos mots sont envoyés à l’agent exactement comme vous les avez dits, et chaque nouveau message du fil est lu à voix haute ; parler met la lecture en pause. Après un simple bruit, elle reprend ; vos mots font sauter le reste du message en cours de lecture, et les suivants attendent que les vôtres soient envoyés. Touchez de nouveau le micro pour terminer. Quitter le fil ou lancer une autre fonction vocale, y compris un appel, y met aussi fin ; les mots pas encore envoyés restent dans le champ de réponse du fil. `Escape` abandonne d’abord les mots pas encore envoyés, puis arrête la lecture. Avec la saisie vocale de Windows, voyez plus bas.

Aucun moteur de conversation n’intervient. Votre [moteur de dictée](#desktop-dictation) prend vos mots, comme dans la zone de saisie ; avec la dictée **Système**, un téléphone doit être sous Android 13 ou plus récent. Les messages sont lus avec la voix de [lecture](#playback) du serveur ou, s’il n’en a pas, avec la voix de l’appareil sous Windows et Android. Si rien ne peut prendre vos mots, les réglages Voix s’ouvrent.

Avec la dictée **Système** sous Windows, le micro place le curseur dans le champ de réponse et ouvre la saisie vocale de Windows, qui y écrit vos mots : appuyez sur Entrée pour les envoyer, et fermez la saisie vocale depuis sa propre barre. Les nouveaux messages sont toujours lus à voix haute. Le son d’un haut-parleur peut être saisi dans le champ : préférez un casque. Rien de nouveau n’est lu tant que le champ contient du texte non envoyé.

### Appeler depuis le Fil direct {#direct-call}

Dans **Fil direct**, choisissez **Démarrer un appel vocal** pour traiter vos fils à la voix : l’assistant vous dit ce qui attend, annonce les nouveaux messages à leur arrivée sans vous couper la parole et envoie les réponses que vous dictez, sans confirmation à l’écran. L’appel utilise le moteur choisi dans **Conversation**, ou le fournisseur qui a une clé API si **Classique** est sélectionné. Il continue quand vous changez d’onglet ou fermez **Fil direct**, jusqu’à **Raccrocher** ou à l’une des limites ci-dessus. Il peut aussi remplir le formulaire de question d’un agent : il pose les questions une par une, puis envoie vos choix une fois que vous les avez confirmés. Dans l’application Android, l’écran reste allumé pendant l’appel ; verrouiller le téléphone ou passer à une autre application le met en pause.

Il atteint aussi vos autres conversations : demandez un état, la dernière réponse ou les erreurs récentes, ou dictez une demande, envoyée sans confirmation à l’écran. « Il » désigne la conversation ouverte à l’écran, et l’appel suit quand vous en ouvrez une autre ; si aucune n’est ouverte, nommez la conversation. Chaque conversation garde son mode de permissions, et l’appel ne peut pas approuver de permissions. Au lieu des informations de session, Google ou OpenAI reçoit les titres et les messages de vos fils directs ainsi que les titres, dossiers, états, dernières réponses et erreurs récentes de vos conversations ; l’application demande d’abord votre accord. Avec un serveur qui ne le propose pas, l’appel ne couvre que les fils directs.

## Flux de données et confidentialité {#privacy}

**Hex (local)** garde l’audio sur l’appareil et ne bascule jamais vers l’API. Avec **Système**, la saisie vocale de Windows envoie votre voix au service en ligne de Microsoft et CodeNomad n’enregistre rien ; sous Android, l’audio reste sur le téléphone. Avec **Fournisseur API**, l’audio du microphone passe par le serveur CodeNomad jusqu’au point d’accès de transcription configuré. Le texte sélectionné pour synthèse passe par ce backend vers le point d’accès TTS configuré ; l’audio reçu est lu sur le client. Les clés API restent côté serveur et ne sont pas renvoyées comme valeurs enregistrées au formulaire.

Avec **Gemini Live** ou **OpenAI Realtime**, Google ou OpenAI reçoit l’audio du microphone, le nom du projet, la branche, l’arbre de travail, ainsi que le titre et l’état de la session. Le fournisseur peut aussi recevoir le texte de la dernière réponse visible de l’agent et les erreurs récentes. L’utilisation peut être facturée sur votre compte auprès du fournisseur choisi.

Utilisez un fournisseur de confiance pour ce que vous dictez, lisez ou partagez. Les identifiants OpenCode n’autorisent pas automatiquement les services vocaux. Voir [Sécurité](security.md) avant d’exposer un serveur à d’autres utilisateurs.
