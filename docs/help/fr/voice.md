# Dictée, lecture et conversation vocale

Dictez un message, écoutez les réponses ou parlez avec un assistant vocal. Sur ordinateur et sur téléphone, la voix de l’appareil peut lire les réponses sans clé API. Windows, Android et certains navigateurs proposent aussi la dictée du système. Pour parler avec un agent dans un fil ou par un appel, comme au téléphone, voir [Fil direct](direct.md#talk).

## Configurer la voix {#configure}

Un fournisseur vocal est un service qui transcrit vos paroles, lit du texte à voix haute ou converse.

1. Ouvrez **Paramètres → Fournisseurs**, dépliez **Voix**, choisissez **OpenAI**, **Gemini** ou **Service compatible**, puis **Connecter**.
2. Saisissez la **Clé API**. Un service compatible demande aussi un nom, une URL de base et des modèles. Choisissez **Continuer**.
3. Dans **Paramètres → Voix**, choisissez ce qu’il faut utiliser sous **Dictée**, **Lecture** et **Conversation**.

**OpenAI** sait faire les trois. **Gemini** ne fait que converser. Un service compatible est tout autre service doté d’une API vocale compatible avec celle d’OpenAI.

### Détails et limites {#provider-details}

- Les fournisseurs et les clés sont enregistrés sur le serveur CodeNomad : toutes les applications qui s’y connectent les partagent. Aucun projet n’a besoin d’être ouvert.
- Une clé enregistrée n’est jamais réaffichée ; laissez le champ vide pour la garder. Une clé ne fonctionne qu’avec l’**URL de base** avec laquelle elle a été enregistrée : si vous changez l’URL, saisissez de nouveau la clé.
- Le serveur peut aussi utiliser la variable `OPENAI_API_KEY`. Il n’envoie cette clé qu’à l’adresse indiquée dans `OPENAI_BASE_URL`, ou à OpenAI quand cette variable n’est pas définie.
- Valeurs par défaut d’OpenAI : `gpt-transcribe` pour transcrire, `gpt-realtime-2.1-mini` pour lire à voix haute, voix `alloy`. **Conversation** demande un **Modèle de conversation** ; un modèle est proposé quand vous connectez le fournisseur.
- Pour un service compatible, laissez un modèle vide s’il ne sait pas faire ce travail. Les modèles de voix `gpt-realtime-*` utilisent `realtime` ; les autres utilisent `audio/speech`.
- Un service compatible ne prend pas forcément en charge tous les modèles, toutes les voix ni tous les formats.

## Tester l’entrée et la sortie {#test}

- **Tester l’entrée API** : parlez, puis **Arrêter l’enregistrement**, et vérifiez le texte. Rien n’est envoyé à un agent.
- **Tester la lecture** : écoutez un extrait. Enregistrez d’abord une voix modifiée.

Le fournisseur peut facturer ces essais.

## Dicter un prompt {#dictate}

1. Dans une conversation, ouvrez **Plus d’actions** et cochez **Mode dictée**. Un micro apparaît à côté.
2. Touchez-le pour démarrer et de nouveau pour arrêter, ou maintenez-le pendant que vous parlez. `Ctrl+Shift+D` (`Cmd+Shift+D` sur macOS) fait la même chose.
3. Vérifiez le texte, puis envoyez-le. La dictée ne l’envoie pas pour vous, sauf si vous appuyez sur votre touche d’envoi pendant qu’elle écoute encore.

Appuyez sur **Échap** pour annuler. Changer de conversation ou quitter la fenêtre annule aussi l’enregistrement, tandis que le **Mode dictée** reste sélectionné entre les conversations, les onglets et les redémarrages jusqu’à ce que vous le désactiviez. Dans un navigateur, le micro demande le [HTTPS](mobile.md#secure-context).

### Détails et limites {#dictate-details}

- **Saisie vocale du prompt** dans **Paramètres → Voix** (activé par défaut) détermine si la dictée est proposée.
- Si vous modifiez le brouillon pendant que les paroles sont transcrites, choisissez **Insérer la transcription** ou **Ignorer la transcription**.
- Avec Hex, ou la reconnaissance vocale d’un téléphone ou d’un navigateur, les derniers mots apparaissent au-dessus du champ de message pendant que vous parlez.
- Un enregistrement s’arrête après 120 secondes, ou environ 49 secondes quand un fournisseur vocal est utilisé dans les applications de bureau ou mobiles.

### Choisir un moteur sur cet appareil {#desktop-dictation}

Dans **Paramètres → Voix → Dictée** de l’application de bureau ou Android, ou d’un navigateur avec reconnaissance vocale, choisissez qui transcrit vos paroles. Tant que vous n’avez pas choisi, le fournisseur du serveur est utilisé, ou la dictée propre à l’appareil ou au navigateur s’il n’y en a pas.

| Moteur | Où va votre voix |
| --- | --- |
| Un fournisseur vocal | Par le serveur CodeNomad jusqu’à ce service. |
| **Hex (local)**, sur ordinateur | Elle reste sur cet ordinateur. |
| **Saisie vocale Windows** | À la [reconnaissance vocale en ligne de Microsoft](https://support.microsoft.com/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc-fec94565-c4bd-329d-e59a-af033fa5689f). |
| **Système**, sur Android 12 ou plus récent avec reconnaissance sur l’appareil | Elle reste sur le téléphone. |
| **Système**, dans un navigateur avec reconnaissance vocale | Au service vocal du navigateur ou du système. |

Dans les applications de bureau et mobiles, OpenAI peut afficher vos mots pendant que vous parlez : dans **Paramètres → Fournisseurs**, saisissez `gpt-live-transcribe` comme **Modèle de transcription**. La minute coûte plus cher qu’avec `gpt-transcribe`, et votre voix est envoyée pendant que vous parlez, même si vous annulez ensuite.

**Système** demande un navigateur avec reconnaissance vocale (`SpeechRecognition`), comme Chrome, Edge ou Safari. Firefox n’en a pas : il utilise le fournisseur du serveur.

Hex fonctionne hors ligne. Choisissez **Activer Hex** après avoir regardé la taille du téléchargement affichée. Vous pouvez annuler et reprendre l’activation.

#### Détails et limites {#engine-details}

- Hex demande Windows (x64 ou arm64), macOS 15 ou plus récent sur puce Apple, ou Linux (x64 ou arm64) avec glibc 2.36 ou plus récent, comme Ubuntu 24.04. Il détecte [la langue que vous parlez](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3), quelle que soit la langue de l’application, et reste chargé trois minutes.
- **Saisie vocale Windows** : cliquez une fois sur le micro. Windows affiche sa propre barre et gère l’arrêt et la langue.
- **Système** écoute dans la langue de l’application, ou celle du téléphone ou du navigateur. Si la langue manque sur un téléphone, Android 13 ou plus récent propose de la télécharger ; réessayez une fois qu’elle est installée.
- Si le moteur que vous avez enregistré est indisponible, choisissez-en un autre.

## Faire lire les messages {#playback}

Choisissez **Lire le message** sur une réponse d’agent, et **Arrêter la lecture** pour terminer.

C’est le fournisseur du serveur qui lit, quand il le peut. Sinon, les applications de bureau et mobiles utilisent la voix de l’appareil. Pour toujours utiliser la voix de l’appareil, choisissez **Système** sous **Paramètres → Voix → Lecture**. Sous Linux, cette voix est [espeak-ng](https://github.com/espeak-ng/espeak-ng) : installez-le d’abord, par exemple avec `sudo apt install espeak-ng`. Pour que la voix et la dictée système suivent les réglages du système ou du navigateur plutôt que la langue de l’interface, activez **Paramètres → Avancé → Suivre les réglages régionaux du système**.

Pour un fournisseur, vous pouvez aussi régler la **Voix**, le **Mode de lecture** (**Flux continu**, par défaut, démarre à l’arrivée de l’audio ; **Mis en mémoire tampon** attend le tout) et le **Format de sortie** (MP3, par défaut, WAV, Opus ou AAC).

## Conversation vocale {#conversation}

Parlez de la conversation dans laquelle vous êtes. Choisissez un mode dans **Paramètres → Voix → Conversation** :

- **Dictée et lecture** : vous dictez, et un court résumé parlé de chaque réponse vous est lu. Il ne faut qu’une voix de lecture.
- **Gemini Live** ou **OpenAI Realtime** : un assistant en direct écoute et répond. Il demande la clé de ce fournisseur et un **Modèle de conversation**.

Ensuite, dans la conversation :

1. Ouvrez **Plus d’actions** et cochez **Mode conversation**. Il reste sélectionné entre les conversations, les onglets et les redémarrages jusqu’à ce que vous le désactiviez.
2. Utilisez le bouton qui apparaît à côté de **Plus d’actions** pour démarrer.
3. Pour un assistant en direct, choisissez **Accepter et démarrer** et autorisez le micro.

L’assistant en direct connaît l’état de la conversation, la dernière réponse et les erreurs récentes, mais ne peut pas lire vos fichiers. Il envoie vos demandes à l’agent sans vous demander de les confirmer. Le [mode de permission](permissions.md#conversation-mode) s’applique toujours.

### Détails et limites {#conversation-details}

- Une conversation en direct annonce quand l’agent termine, échoue ou attend une permission ou une réponse à une question. Elle se termine après deux minutes sans parole (suspendu tant que l’agent travaille, jusqu’à 15 minutes sans parole), quand vous changez de conversation ou d’onglet, ou quand vous fermez la fenêtre. Après une coupure réseau ou une erreur passagère du fournisseur, elle se reconnecte toute seule.
- L’application garde en mémoire un court résumé de l’appel précédent pendant 45 minutes au plus dans la même conversation (jamais enregistré sur le disque, effacé au changement de conversation ou à la fermeture).
- Une seule conversation en direct à la fois par utilisateur ou appareil appairé. En démarrer une met fin à l’autre.
- **Interrompre la réponse** (OpenAI) annule la réponse. **Arrêter la lecture** (Gemini) la rend seulement muette ici : Gemini peut continuer et envoyer encore des demandes.
- Sur un serveur distant enregistré, ce sont les fournisseurs du serveur qui sont utilisés, et chaque serveur demande votre accord.

### Parler dans un Fil direct {#direct-talk}

Voir [Parler à un agent](direct.md#talk).

### Appeler depuis le Fil direct {#direct-call}

Voir [Appeler pour passer vos fils en revue](direct.md#voice-call).

## Où vont vos données {#privacy}

- Dictée : voir [où va votre voix](#desktop-dictation) pour chaque moteur.
- Lecture : le texte passe par le serveur CodeNomad jusqu’au fournisseur, sauf si c’est l’appareil qui le lit.
- Conversation en direct : Google ou OpenAI reçoit votre audio, le nom du projet, la branche, le worktree, le titre et l’état de la conversation, et éventuellement la dernière réponse et les erreurs récentes. Pour les appels, voir [Fil direct](direct.md#voice-call-details).

Les clés API restent sur le serveur. Les fournisseurs peuvent facturer votre compte. Voir [Sécurité](security.md) avant de donner à d’autres l’accès à votre serveur.
