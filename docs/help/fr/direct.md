# Fil direct

Le Fil direct est l’endroit où les agents vous écrivent de courts messages et des questions, pour vous éviter de lire des conversations entières. Répondez au clavier ou à la voix, dans CodeNomad ou depuis Telegram, Discord ou Slack.

## Lire vos fils {#threads}

Ouvrez **Fil direct** depuis la barre du haut, ou depuis son menu sur un écran étroit. Sur téléphone, le Fil direct occupe tout l’écran pour passer d’un fil à l’autre sans revenir à l’interface de développement. Chaque fil appartient à une conversation. Le champ de recherche filtre par agent, titre, dossier du projet ou dernier message, et **Réponse attendue** affiche le nombre de fils où une question ou une décision vous attend. Dans un fil, un badge à côté de **Retour à la boîte** indique les messages non lus dans les autres fils, et le bouton de l’en-tête ouvre la conversation du fil.

## Ouvrir un fil {#start-thread}

Demandez-le à l’agent dans sa conversation, par exemple : « Envoie-moi tes résultats sur le Fil direct. » Le fil apparaît alors dans **Fil direct**. Une question que l’agent vous pose avec un formulaire y apparaît aussi.

## Répondre {#reply}

Ouvrez le fil, écrivez votre réponse et appuyez sur Entrée. Elle parvient à l’agent même pendant qu’il travaille : les outils compatibles en cours passent en arrière-plan sans être annulés afin qu’il réponde d’abord sur le Fil direct avant de reprendre. Vous pouvez aussi choisir une des réponses qu’il propose, ou remplir son formulaire.

Pour envoyer des images ou des fichiers, collez-les, déposez-les ou utilisez le trombone : jusqu’à 10 fichiers et 20 Mio au total.

On n’approuve pas les permissions depuis un fil : [approuvez-les dans la conversation](permissions.md#permission-decisions).

### Détails et limites {#reply-details}

- Si un message affiche **Échec**, choisissez **Réessayer**. Sans ce bouton, joignez de nouveau les fichiers et renvoyez le message.
- CodeNomad conserve jusqu’à 128 fils et 200 messages par fil. Les plus anciens sont supprimés.
- Pour être alerté sur votre téléphone, activez **Messages Fil direct** sous [Notifications push](settings.md#notifications).

## Parler à un agent {#talk}

Ouvrez un fil, touchez **Parler à l’agent** et parlez. Après un court silence, vos paroles sont envoyées telles que vous les avez dites. Les nouveaux messages de l’agent sont lus à voix haute, et parler met la lecture en pause. Touchez de nouveau pour arrêter. Quitter le fil arrête aussi.

Aucun assistant vocal ne s’interpose entre vous et l’agent. Cela utilise votre [moteur de dictée](voice.md#desktop-dictation) et votre [voix de lecture](voice.md#playback).

### Détails et limites {#talk-details}

- Dans un fil, la dictée **Système** demande Android 13 ou une version plus récente sur un téléphone, et ne fonctionne pas dans un navigateur.
- Avec **Saisie vocale Windows**, Windows tape vos paroles dans le champ de réponse : appuyez sur Entrée pour les envoyer. Utilisez un casque, sinon ce que dit votre haut-parleur risque d’être tapé aussi. Rien de nouveau n’est lu tant que le champ contient du texte non envoyé.
- **Échap** abandonne les mots pas encore envoyés, puis arrête la lecture.

## Appeler pour passer vos fils en revue {#voice-call}

Choisissez **Démarrer un appel vocal**. L’assistant vocal vous dit ce qui attend, annonce les nouveaux messages et envoie vos réponses parlées. Il peut remplir un formulaire avec vous, et envoie vos choix une fois que vous les avez confirmés.

L’appel atteint aussi vos autres conversations : demandez leur état, leur dernière réponse ou leurs erreurs récentes, ou confiez-leur une demande. Si vous dites « celle-ci » ou « la conversation » sans préciser, l’assistant comprend qu’il s’agit de celle qui est ouverte à l’écran.

L’assistant envoie les messages sans vous demander de les confirmer. Il ne peut pas approuver de permissions.

L’appel a besoin de **Gemini Live** ou d’**OpenAI Realtime**, [à configurer dans Voix](voice.md#conversation). Il continue pendant que vous changez d’onglet ou fermez le **Fil direct**, jusqu’à ce que vous choisissiez **Raccrocher**.

### Détails et limites {#voice-call-details}

- L’appel annonce les nouveaux messages directs ainsi que la fin, l’échec ou l’attente de permission d’une conversation suivie. Il se termine après deux minutes sans parole (suspendu tant qu’un agent suivi travaille, jusqu’à 15 minutes sans parole). Démarrer une autre conversation vocale y met fin.
- L’application garde en mémoire un court résumé de l’appel précédent pendant 45 minutes au plus sur le même serveur (jamais enregistré sur le disque, effacé au changement de serveur ou à la fermeture).
- Tant que CodeNomad est à l’écran, un appel garde l’écran allumé (un navigateur peut refuser). Dans l’application iPhone et iPad, l’appel continue écran verrouillé. Dans l’application Android, verrouiller le téléphone ou changer d’application met l’appel en pause.
- Google ou OpenAI reçoit votre audio, vos fils directs et leurs messages, ainsi que les titres, dossiers, états, dernières réponses et erreurs récentes de vos conversations. L’application vous demande d’abord votre accord, et votre compte peut être facturé.

## Répondre depuis Telegram, Discord ou Slack {#chat-apps}

Reliez un fil à une application de discussion pour y recevoir ses messages et répondre de n’importe où. Votre ordinateur doit rester allumé avec CodeNomad en marche ; sa fenêtre peut être fermée. Aucune adresse publique ni aucun port ouvert n’est nécessaire.

Sur cet ordinateur ou sur un [appareil appairé](remote-control.md#start-and-pair) :

1. Ouvrez **Paramètres → Chat** et dépliez [Telegram](#telegram), [Discord](#discord) ou [Slack](#slack).
2. Créez le bot, collez son jeton et choisissez **Vérifier et enregistrer**.
3. Choisissez **Créer un code d’appairage** et envoyez ce code au bot.
4. Sous **Fils directs reliés**, choisissez un fil dans **Fil direct** puis **Relier le fil**. **Envoyer un test** le vérifie.

Pour envoyer automatiquement les nouveaux fils vers votre conversation ou canal par défaut, activez **Refléter automatiquement les nouveaux fils directs** sous **Avancé** et choisissez-le à cet endroit.

### Telegram {#telegram}

Choisissez **Ouvrir BotFather** et créez un bot avec `/newbot`. Utilisez un bot réservé à ce CodeNomad. Pour l’appairer, scannez le QR code, choisissez **Ouvrir dans Telegram**, ou envoyez `/pair <CODE>` depuis votre propre compte. **Créer un sujet Telegram dédié** donne à chaque fil son propre sujet.

### Discord {#discord}

Choisissez **Ouvrir le portail développeur Discord** et créez un bot. Envoyez `!pair <CODE>` dans un message privé ou dans un salon privé où il se trouve.

### Slack {#slack}

Choisissez **Ouvrir Slack Apps** et créez une application avec le Socket Mode activé. Collez à la fois **Jeton du bot (xoxb-)** et **Jeton d’application (xapp-)**. Envoyez `pair <CODE>` dans un message direct à l’application. **Créer un fil Slack dédié** donne à chaque fil CodeNomad son propre fil Slack.

### Répondre depuis ces applications {#chat-answers}

Répondez au message de l’agent ou touchez ses boutons. Si le bot ne sait pas de quel fil vous parlez, répondez à l’un de ses messages (dans Slack, à l’intérieur du fil de l’agent). Les bots n’acceptent que du texte.

Un formulaire est posé une question à la fois. Pour taper votre propre réponse, répondez au message de la question, ou choisissez **Autre réponse…** puis envoyez votre réponse. Certains formulaires, par exemple avec des champs conditionnels, doivent être remplis dans CodeNomad. Les permissions et les décisions de Mission qui vous attendent ne se traitent que dans CodeNomad.

### Détails et limites {#chat-limits}

- Un code d’appairage sert une seule fois, pendant dix minutes et pour dix essais. Seul le compte qui l’a utilisé est accepté.
- Les jetons sont protégés par le chiffrement de Windows ou le trousseau de macOS. Sous Linux, ils sont dans un fichier que seul votre compte utilisateur peut lire.
- Pour couper l’accès aussitôt, ouvrez **Avancé** et choisissez **Désappairer**, **Supprimer le bot** ou, pour Slack, **Supprimer l’app**.
