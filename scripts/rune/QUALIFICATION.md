# Qualification Rune sans fenêtre

Le workflow `.github/workflows/rune-native.yml` utilise les dépendances Git Rune épinglées par Cargo, exécute les tests des scripts, puis les tests Rust et le contrôle de styles sous Windows, macOS et Linux. `CARGO_TARGET_DIR` désigne explicitement le cache Cargo ; les captures et arbres restent sous `target/rune-evidence/<OS>`. Chaque artefact est nommé `rune-native-<OS>-<architecture>`. Les journaux d'exécution restent dans ces sorties ignorées ou les artefacts CI.

Pour inspecter et agir sur le vrai runtime sans fenêtre, après compilation :

```powershell
$env:CARGO_TARGET_DIR = 'D:/CodeNomad/.codenomad/worktrees/rune-native-chat/packages/rune-chat/target'
cargo build --locked -p codenomad-host-process --bin codenomad-fixture-job
cargo build --locked -p codenomad-rune-app --bin codenomad-rune --features test-support
node scripts/rune/headless.mjs --binary "$env:CARGO_TARGET_DIR/debug/codenomad-rune.exe"
```

Le scénario `headless-interaction.json` utilise la scène synthétique de 10 000 messages, les entrées simulées Rune, un collage multiligne Unicode, un défilement, le bouton de retour en bas et le focus du composeur. Le validateur lit `accessibility` dans le vrai `--tree`, vérifie les rôles, noms, valeur et états attendus et conserve les arbres complets. Le défilement est vérifié par l'offset et le maximum accessibles, puis par l'intersection du rectangle présenté du dernier message avec le clip de l'historique et le viewport ; l'overscan peut conserver des lignes hors clip dans l'arbre monté. Les tests Rust du runtime vérifient la virtualisation bornée et la conservation de la position pendant un delta. Le validateur vérifie le mode demandé (`--theme light` et `--theme dark`). Inspecter directement les captures hors écran pour apprécier le rendu.

Le lanceur retire les variables `RUNE_*` héritées et impose la scène synthétique ; les essais utilisent `trial-rune-headless`. Les interactions restent internes au runtime, y compris le collage simulé. Le script reçoit un chemin absolu de binaire compilé et effectue uniquement des lancements avec `--tree` et `--snap`.

Sous Windows, comparer la sélection automatique à un passage avec `WGPU_ADAPTER_NAME=Microsoft Basic Render Driver` limité au processus d’essai. Ce second passage exerce WARP, le moteur logiciel de DirectX 12. Utiliser le même binaire et deux dossiers `--out` neufs. Vérifier l’adaptateur dans la ligne `rune: GPU` des journaux, les quatre captures et `qualification.json`.

## Gestes dans les aperçus WebKit

La [sonde native](../../crates/codenomad-desktop-webview/examples/webkit-input/guest.rs) ouvre une page locale dans la vue intégrée. L’agent remplace du texte sans clic préalable, puis en ajoute et l’efface dans la page masquée. La sonde compare ensuite la même page masquée puis visible, avec un zoom de 75 %. Dans chaque état, l’agent clique une fois sur le champ puis sur un bouton qui lui rend le focus. La première impulsion de la molette fait défiler la liste ; la page annule la seconde. À chaque passage, le survol doit atteindre la cible, les positions se stabiliser et la capture aboutir. Le champ de la fenêtre hôte conserve le clavier, son brouillon et sa sélection.

Sous X11, WebKitGTK publie le texte sélectionné dans `PRIMARY` avant de le remplacer. La sonde vérifie que le brouillon de l’hôte garde sa sélection de texte, indépendante de la propriété de `PRIMARY` comme dans le composeur de CodeNomad.

Sous X11, la sonde affiche et masque une question `confirm` posée à l’appui, répond par le bouton GTK puis vérifie la cible du relâchement. Dans l’application, refaire le geste sur une page jamais montrée, avec un autre bouton au même endroit dans la mise en page étroite. Vérifier une seule réponse et le relâchement sur le premier bouton, y compris dans une fenêtre enfant. Pour un `prompt`, donner le clavier X11 au champ du dialogue, changer d’onglet, puis taper dans l’application. Au retour, le dialogue doit avoir gardé sa propre saisie. Vérifier aussi un message long, une question après le clic et la fermeture de l’aperçu pendant la question.

Sur Mac et sous X11, la sonde vérifie aussi `painted` dans le titre avant de revenir à l’onglet. Le gestionnaire du clic l’écrit dans `requestAnimationFrame` : chaque clic masqué doit avoir déclenché son rappel.

Sur Mac, la fenêtre de la sonde flotte au centre de l’écran. Si `clicks` avance et que `painted` reste absent, vérifier si une fenêtre recouvre le panneau de dessin. Dans l’application, demander aussi la première capture d’une page qui dessine un `canvas` à l’image suivante, sans avoir affiché cette page. Refaire le clic avec un champ actif dans une fenêtre flottante d’une autre application qui couvre le centre de l’écran. Ramener cette fenêtre au premier plan pendant le geste. La frappe et la sélection doivent rester dans ce champ. L’outil d’accessibilité doit toujours lister les mêmes fenêtres. Au repos, le panneau doit disparaître et le compteur `requestAnimationFrame` s’arrêter.

La sonde ouvre ensuite une fenêtre de connexion depuis la page masquée. L’enfant doit dessiner, répondre par `postMessage` et conserver « Account 42 » à l’affichage. Il ouvre lui-même une autre fenêtre. Dans les deux cas, la sonde revient sur l’appelant avant de traiter la demande d’ouverture : le champ hôte doit garder le clavier. Seule la demande faite depuis l’enfant déjà visible appelle une activation.

Dans l’application, refaire le geste depuis un autre onglet et continuer à saisir du texte. Vérifier l’apparition de la fenêtre au retour, puis sa fermeture avant le retour, puis une demande explicite `tabs.focus`. Avec la page visible, la fenêtre doit s’ouvrir dès la demande du site.

Pour reproduire un échec de **Exercise native WebKit input behind another tab**, dans une session de test graphique :

```sh
# macOS
cargo +1.99.1 run --locked -p codenomad-desktop-webview --example webkit-input
# Linux
GDK_BACKEND=x11 LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a dbus-run-session -- cargo +1.99.1 run --locked -p codenomad-desktop-webview --example webkit-input
```

Le titre émis par [la page](../../crates/codenomad-desktop-webview/examples/webkit-input/page.html) donne les compteurs d’événements, la position de la liste et celle du document.

## Aperçu masqué sur téléphone

Dans la conversation `ses_short`, [le parcours du simulateur](ios-sim-e2e.mjs) ouvre la page d’essai, change d’onglet et demande une saisie, un clic, un défilement et une capture. [Le contrôle de l’image](ios-frame.swift) recherche le fond vert opaque déclenché par le clic dans `preview-hidden.png` et `preview-returned.png`. Dans l’image masquée, il vérifie aussi la présence du champ jaune en haut du document malgré le clavier de l’autre onglet. Comparer les deux images de l’artefact `rune-ios` : `Field 42`, un clic et une impulsion de molette doivent rester visibles. Le simulateur ferme l’avis de mise à jour qui masque les vues natives.

`preview-away.png` montre le champ de l’autre onglet pendant la capture. Les lignes `[ios-e2e] app` donnent l’heure en millisecondes, le temps CPU cumulé et la mémoire résidente en Kio du processus de l’application avant les gestes, au retour de la capture et après une période au repos. Les processus WebKit et GPU sont séparés.

Les relevés `motion` du parcours comparent le nombre d’images de la page animée au premier plan, derrière l’autre onglet, après un choix, puis après les gestes et une capture isolée (`preview-idle.png`). `Choice 1` signale la réception du choix, `Choice 2` le rappel de dessin. `Paint 1` signale le rappel demandé par le clic. Comparer les compteurs avant de revenir dans l’onglet, puis le formulaire et le canevas au retour. Pour les relevés `process`, comparer le même PID entre deux étapes. La colonne CPU du processus GPU ne mesure pas l’activité matérielle de la puce.

Le pilote lance aussi une capture à chaque changement d’onglet. Dans `preview-leaving.png` et `preview-returning.png`, le même champ jaune doit rester en haut de la page. Les quatre PNG doivent avoir les dimensions de la capture de référence prise au premier plan avant l’ouverture du clavier. `left` et `leftIdle` doivent avoir le même compteur. Les temps de réponse de la capture et de la première image de l’onglet indiquent l’ordre des réponses au pilote.

Sur l’émulateur Android, jumeler le client avec le serveur privé dont `syntheticOpenCode` utilise `preview: true`, puis ouvrir `ses_short`. Passer à [`exerciseHiddenPreview`](mobile-preview.mjs) le port de l’inspecteur, `upstream.browser` et une fonction `save(png, stage = 'hidden')`. Enregistrer chaque image sous le nom `preview-${stage}.png` pour conserver les quatre étapes. L’inspecteur commande les onglets et vérifie que le champ de l’accueil garde le focus. Les gestes sur la page passent par le serveur et le canal du projet jumelé.

Vérifier aussi le premier dessin d’une page ouverte directement derrière l’onglet actif. Répartir des repères colorés du haut au bas de la page, avec un canevas animé. Changer leur couleur à l’image qui suit le choix d’une option, puis laisser l’animation s’arrêter. Les deux premières captures doivent montrer tous les repères dans la nouvelle couleur, y compris au-dessous du canevas. Refaire le parcours sans changer l’option et vérifier la couleur de départ.

Pour vérifier le repos sur Android, utiliser une page qui dessine dans un `canvas` et affiche son compteur `requestAnimationFrame`. Masquer la page, lire le compteur deux fois, changer une option dont le gestionnaire affiche le choix à l’image suivante et relire après une seconde. Seule la sélection doit faire avancer le compteur. Vérifier la première capture après rechargement : le texte et le dessin doivent appartenir au nouveau document. Refaire le premier clic sur une page ouverte directement derrière l’onglet actif, sans la capturer au préalable.

## Fenêtre de connexion sur téléphone

Dans le [parcours iOS](mobile-popup.mjs), comparer `popup-hidden.png` (le formulaire avant son premier affichage), `popup-closed.png` (le même formulaire au retour), `popup-away.png` (la saisie dans l’autre onglet) et `popup-returned.png` (la fenêtre de connexion). Le clavier est déjà ouvert dans l’autre onglet lors de la première saisie. Vérifier `Keep this draft` et `Finish` en haut du PNG, `Bottom draft` et `Applied 1` en bas, puis `abcdefxyz` dans le champ de l’accueil. Le premier enfant répond puis se ferme avant le retour. Le second signale sa visibilité au formulaire par `postMessage` : `Child waiting` puis `Child visible`. Vérifier une seule requête par enfant et la conservation des saisies.

Sur Android, toucher un bouton dont le gestionnaire ouvre la fenêtre avec un court retard, puis changer d’onglet tout de suite. La fenêtre doit apparaître au retour, sauf si le site l’a déjà fermée. Refaire le geste sans changer d’onglet : la fenêtre apparaît dès la demande du site. La WebView peut ignorer l’ouverture demandée par un clic simulé.

Sur Android, faire deux demandes de connexion depuis deux conversations. Retarder la première jusqu’à la saisie dans la seconde fenêtre. Faire renvoyer à chaque page son compteur `requestAnimationFrame` par `postMessage`. Seul celui de la fenêtre affichée doit avancer. Terminer la saisie, fermer cette fenêtre et revenir à la première conversation. Vérifier la reprise de l’animation, les deux réponses et un seul POST par formulaire.

## Lecteur HTML sur téléphone

Le [parcours iOS](ios-sim-e2e.mjs) rouvre `offline.html` dans le projet jumelé et utilise l’inspecteur de la seule application d’essai, sur un port local attribué au lancement. Le [scénario commun](mobile-html.mjs) passe du rendu à la source puis revient au rendu. Comparer les [captures du simulateur](../../dev-docs/TEST_CONVENTIONS.md#an-ios-run-ends-before-the-simulator-tests) : le texte « Script ran » doit apparaître dans la page.

Sur un émulateur Android isolé, lancer l’APK de débogage avec l’extra `dev.rune.INSPECT_SOCKET` réglé sur `localabstract:<nom unique>`. Ouvrir un fichier HTML du projet dans Fichiers. Passer à `exerciseHtmlReader` le port attribué par `adb forward tcp:0 localabstract:<nom unique>` et une fonction qui enregistre `adb exec-out screencap -p` sous le nom reçu. Retirer cette redirection après l’essai.

## Autres contrôles natifs

Sous Windows, `cargo run --locked -p codenomad-rune-app --features test-support --example automation-hidden` crée une fenêtre native cachée, la rend iconique sans l’afficher et vérifie son inspection, un clic, le refus d’un menu système et le décodage du PNG avec zéro image présentée et sans activation.

Pour comparer les binaires de distribution Windows, construire la référence avec `cargo build --locked --profile dist -p codenomad-rune-app`, puis le candidat avec `cargo --config scripts/rune/windows-dist.toml build --locked --profile dist -p codenomad-rune-app`, en conservant une copie de chaque exécutable. Faire les deux builds avec les mêmes options de CRT que la release.

`node scripts/rune/bench-native-render.mjs --out target/rune-render --adapter "<nom du GPU>" <référence.exe> <candidat.exe>` prend des chemins absolus et utilise le Job Object `codenomad-fixture-job`. Il conserve les captures, les traces et les SHA-256, et rapporte par paire le premier tampon GPU, le temps de préparation des frames et la cadence du scénario hors écran. Rejouer la référence contre elle-même pour estimer le bruit sur la même machine.

La CI restaure les téléchargements Cargo vérifiés par l'action partagée, puis reconstruit ses artefacts. Elle compile aussi `packages/server-rs` et exerce `launcher-fixture.mjs --workspace-claims`, `launcher-fixture.mjs --restore-state`, `launcher-fixture.mjs --files-state` et `recovery-fixture.mjs` sur les trois systèmes. Ces essais relient le vrai client et le vrai serveur Rust à un OpenCode simulé isolé ; les preuves JSON des profils possédés sont jointes aux artefacts du job.

Sous Windows, `bun packages/rune-app/fixtures/launcher-fixture.mjs --git-panel --place-worktree` exerce le déplacement d’une famille. Relancer avec `--placement-ambiguity`, puis avec `--placement-busy` seul en complément de la commande de base. Dans chaque `proof.json`, [comparer le scénario, les appels natifs et le résultat du client](../../dev-docs/TEST_CONVENTIONS.md#a-native-job-stops-during-restoration). Le lanceur publie le résumé après vérification de l’arrêt du serveur.

Le mode `--files-state` ouvre un projet privé et sa session synthétique existante. Des ACK JSON synchronisent les créations, renommages et suppressions du runner avec les observations du contrôleur via les watches et le SSE réels. Repli, masquage et retour d'onglet vérifient la rétention de sélection et d'expansion ; le scénario exige zéro prompt, zéro session native créée et la libération des records. Il qualifie le modèle et ses hooks, avec un parcours d'ouverture réel ; la vue Files, les requêtes masquées et l'annulation de corps HTTP ont leurs essais séparés.

La feature `test-support` active les scènes, la galerie et les sondes de qualification. Avant ces builds, `check-production.mjs` vérifie les artefacts par défaut : refus des arguments de qualification, absence de marqueurs de sondes dans les binaires natif et WASM, et fonctionnement de l'inspection Rune sur le lanceur du produit.

Le binaire séparé `web-focus-fixture` exige `test-support` et utilise le bouton `window_control::close_button` ainsi que le menu partagé `action_menu`. `tests/web_focus_probe.rs` compare le Runtime public natif au mode commun. Le rendu racine produit est qualifié par `launcher::view::tests`.

```powershell
cargo +1.99.1 test --locked -p rune-theme-codenomad --test web_focus_probe -- --nocapture
cargo +1.99.1 build --locked -p rune-theme-codenomad --example web-focus-fixture --features test-support --target wasm32-unknown-unknown
```

Le contrat SSE Préférences/Git s'exécute dans Chromium depuis la sonde WASM du client. Avec `wasm-bindgen` à la version de `Cargo.lock` et Chromium Playwright installé :

```sh
cargo build --locked -p codenomad-client --example browser-preference-events --target wasm32-unknown-unknown
wasm-bindgen --target web --out-name probe --out-dir "$CARGO_TARGET_DIR/browser-sse/probe" "$CARGO_TARGET_DIR/wasm32-unknown-unknown/debug/examples/browser-preference-events.wasm"
node packages/rune-app/fixtures/browser-preference-events.mjs "$CARGO_TARGET_DIR/browser-sse/probe"
```

La sonde notifications remplace `window.Notification` par un enregistreur dans Chromium headless. Elle vérifie la demande d’autorisation depuis un clic, l’envoi après accord et le retrait du gestionnaire après révocation, sans notification système :

```sh
cargo build --locked -p codenomad-rune-app --features test-support --example browser-notifications --target wasm32-unknown-unknown
wasm-bindgen --target web --out-name probe --out-dir "$CARGO_TARGET_DIR/browser-notifications" "$CARGO_TARGET_DIR/wasm32-unknown-unknown/debug/examples/browser_notifications.wasm"
node packages/rune-app/fixtures/browser-notifications.mjs "$CARGO_TARGET_DIR/browser-notifications"
```

La sonde `packages/rune-app/tests/probes/collation_web.rs` inclut le `src/platform/collation.rs` réel via `#[path]` et expose `sort_files` ; le pilote `scripts/rune/files-collation.mjs --bindgen <wasm-bindgen-absolu>` qualifie dans Chromium headless le tri des fichiers par le WASM : `CARGO_TARGET_DIR` absolu et existant, `wasm-bindgen` à la version de `Cargo.lock`, build hors ligne et verrouillé, CSP stricte. Chaque contexte (par défaut, en-US, fr-FR, sv-SE, tr-TR, de-DE) compare l’ordre renvoyé au tri de référence `localeCompare` du même navigateur et aligne la locale résolue du WASM sur celle de `Intl.Collator`, conserve les cas Unicode sensibles à la locale, puis rejette un environnement `Intl` ou un `Array.prototype.sort` dégradés :

```sh
CARGO_TARGET_DIR=<cache absolu> node scripts/rune/files-collation.mjs --bindgen ~/.cargo/bin/wasm-bindgen
```

La sonde `packages/rune-app/tests/probes/strings_web.rs` inclut le `src/strings.rs` réel via `#[path]` et expose `ui_locale()` ; le pilote `scripts/rune/strings-locale.mjs --bindgen <wasm-bindgen-absolu>` qualifie dans Chromium headless la résolution de locale réelle de l’application web : `CARGO_TARGET_DIR` absolu et existant, `wasm-bindgen` à la version de `Cargo.lock`, build hors ligne et verrouillé, CSP stricte. Des pages fraîches (la locale du produit se met en cache dans une `OnceLock`) vérifient que le paramètre `?locale=` l’emporte, que le choix enregistré dans `localStorage` (`codenomad.locale`) passe devant la langue du navigateur, que `zh-CN` donne `zh-Hans`, que `pt-BR` est reconnu et qu’une langue sans correspondance retombe sur `en` :

```sh
CARGO_TARGET_DIR=<cache absolu> node scripts/rune/strings-locale.mjs --bindgen ~/.cargo/bin/wasm-bindgen
```

Les tests Windows vérifient l'ordre natif de l'index, les curseurs et les sauts par fenêtre `around`. La sonde Chromium rejoue les mêmes lectures avec le cookie de la même origine, y compris le saut résident sans requête :

```sh
cargo test --locked -p codenomad-client timeline::tests
cargo build --locked -p codenomad-client --example browser-outline --target wasm32-unknown-unknown
wasm-bindgen --target web --out-name probe --out-dir "$CARGO_TARGET_DIR/browser-outline" "$CARGO_TARGET_DIR/wasm32-unknown-unknown/debug/examples/browser-outline.wasm"
node packages/rune-app/fixtures/browser-outline.mjs "$CARGO_TARGET_DIR/browser-outline"
```

La galerie `history-rail` monte le composant Rune sur 200 000 repères sans serveur. Le test Windows vérifie l'étendue en haut et en bas, le nombre de repères montés, le clavier et le seuil de largeur. Chromium vérifie le miroir accessible, le clic, le clavier, le saut à un repère hors écran et la disparition sous 420 px, en clair et en sombre.

```sh
cargo test --locked -p rune-theme-codenomad --example history-rail
cargo build --locked -p rune-theme-codenomad --example history-rail --target wasm32-unknown-unknown
wasm-bindgen --target web --out-name rail --out-dir "$CARGO_TARGET_DIR/browser-rail" "$CARGO_TARGET_DIR/wasm32-unknown-unknown/debug/examples/history-rail.wasm"
node packages/rune-app/fixtures/history-rail-web.mjs "$CARGO_TARGET_DIR/browser-rail"
```

Le raccord conversation est couvert par `cargo test --locked -p codenomad-rune-app timeline::` et, avec le bundle produit WASM et le serveur Rust de qualification, par `node packages/rune-app/fixtures/launcher-fixture.mjs --web-timeline`. Survoler `read` affiche la sortie de l’outil jusqu’à « Final token » sans charger la page de conversation correspondante. Le banc vérifie le passage du pointeur à l’infobulle, le focus et la fermeture, puis un saut `around` et un saut résident sans requête.

`node packages/rune-app/fixtures/launcher-fixture.mjs --web-touch-history` envoie le toucher, le glissement et le relâchement par le canal CDP tactile. Sur les 200 messages de la dernière page, douze ont un contenu visible. Un glissement suffit à demander la page précédente. Le banc retient cette réponse pendant le retour élastique, vérifie un seul curseur `before`, les seize messages communs aux deux pages et le maintien du passage après chargement.

`node packages/rune-app/fixtures/launcher-fixture.mjs --web-history-search` utilise `query` et `ranked` sur la base SQLite privée. La conversation du worktree lié contient 16 384 messages : son premier message ne doit apparaître qu’à la page suivante. Le banc vérifie le focus pendant le glissement, l’ordre de Maj+Tab, le seuil de recherche, le maintien du passage après filtrage et l’ouverture d’une autre session par `around` après lecture du seul message choisi. En mode tactile, faire défiler les résultats laisse la barre fixe et donne accès à la page suivante. Une nouvelle recherche repart du début.

`node packages/rune-app/fixtures/launcher-fixture.mjs --web-outline-restore` vérifie dans Chromium que le repère `read` réapparaît avant la réponse du serveur et reste visible après une erreur 503. Pendant la relance, le lanceur ajoute `outline-delta` dans la seconde plage de la base d’essai, hors des messages déjà chargés. Seule cette plage revient. Le repère apparaît sans déplacer le texte. Un cache corrompu déclenche une lecture complète. Les deux rechargements conservent le brouillon.

`node packages/rune-app/fixtures/transcript-images-browser.mjs <bundle-test-support> <sortie>` vérifie les pièces jointes et l’agrandissement au clavier, une image d’outil AVIF animée, une référence authentifiée, et deux chargements externes avec et sans CORS. Le fichier `animated-32.avif.b64` contient deux images de `ffmpeg -f lavfi -i testsrc2=size=32x32:rate=2 -frames:v 2 -c:v libaom-av1 animated.avif`.

Le banc Code Mode vérifie quatre écritures de 70 Kio, la relecture après une trame hors borne et l’actualisation du fil enfant sur la connexion d’origine :

```powershell
cargo build --locked -p codenomad-client --example tool-progress-sse
cargo build --locked -p codenomad-client --example tool-progress-sse --target wasm32-unknown-unknown
wasm-bindgen --target web --out-name probe --out-dir "$env:CARGO_TARGET_DIR/tool-progress-sse" "$env:CARGO_TARGET_DIR/wasm32-unknown-unknown/debug/examples/tool-progress-sse.wasm"
node packages/rune-app/fixtures/tool-progress-sse.mjs "$env:CARGO_TARGET_DIR/debug/examples/tool-progress-sse.exe" "$env:CARGO_TARGET_DIR/tool-progress-sse"
```

`pending-live-fixture.mjs --opencode <exécutable-absolu>` utilise un OpenCode privé, le serveur Rust et Rune sans fenêtre. Il vérifie trois décisions d’autorisation dans le fil et deux règlements de Forms dans le dock, et écrit ses preuves dans son profil jetable `scripts/perf/run/trial-rune-live-*`.

## Mémoire des conversations gardées

`packages/rune-app/src/workspace/memory_budget_scaling_tests.rs` remplit le cache avec 50 conversations lourdes synthétiques au budget de la machine, puis compare l'estimation aux octets privés du processus (Windows), après éviction et après fermeture des projets. Le test est ignoré par défaut car la mesure porte sur tout le processus : le lancer seul.

```powershell
cargo test --locked -p codenomad-rune-app --bin codenomad-rune -- fifty_heavy_synthetic_conversations --ignored --nocapture
```

## Latence face à la TUI

Le banc `scripts/perf/bench.mjs` définit le protocole : marqueurs `MARKER` de `scripts/perf/lib.mjs`, dates de réception et d'affichage, touches pendant les flux concurrents, contrôle des marqueurs attendus et mesures de p95. `perf-check.mjs` exige trois tours distincts aux niveaux 8 et 32 ; `budget-report.mjs` rapporte les ratios CodeNomad/TUI avec le plancher commun de 50 ms et les budgets existants.

L'adaptateur `scripts/perf/rune.mjs` pilote la sonde `tests/probes/latency.rs`, compilée avec `test-support`. Elle utilise le vrai état et le rendu CPU Rune, les clips et positions des glyphes, puis vérifie l'encre contre un tampon sans glyphes avant horodatage monotone. La mesure inclut cette validation et porte sur le tampon CPU. Le pilote corrèle les horloges et réutilise les mêmes marqueurs, touches et budgets que la TUI.

Un préflight L1 d'un tour qualifie le parcours. L'admission exige des builds optimisés, trois tours L8/L32 et le contrôle des budgets, avec le vrai OpenCode privé et son fournisseur local.

Pour la latence, même avec `--rune-only`, la référence TUI requiert `@lydell/node-pty` et `@xterm/headless` dans `scripts/perf/tools/node_modules`.

Le banc atteste via l'OS le propriétaire du socket d'écoute avant l'ouverture et le pair TCP établi après l'ouverture de chaque nouvelle connexion, avant d'envoyer le premier `/api/info` de contrôle d'identité puis toute requête authentifiée. Les requêtes JSON, le flux SSE du pilote (`daemon.send`), le serveur Rust et la TUI passent par ce pool ou relais loopback attesté, sans proxy ni redirection ; la TUI démarre dans un environnement purgé des variables proxy, sous Job Object Windows avec héritage ConPTY (`codenomad-fixture-job --inherit-console`) ou sous le superviseur POSIX dédié en même groupe (`native-fixture-posix-supervisor.mjs --same-group`). Construire `codenomad-fixture-job` ou fournir son chemin absolu dans `CODENOMAD_FIXTURE_JOB_EXE` (requis sous Windows ; un superviseur POSIX prend le relais pour les autres fixtures si le binaire n'est pas construit).

```powershell
node scripts/perf/bench.mjs $env:OPENCODE_TEST_BINARY --mode latency --rune-only --rune $env:RUNE_CLIENT_EXE --rune-server $env:RUNE_SERVER_EXE --rounds 3 --levels 8,32
node scripts/perf/perf-check.mjs <results> --client rune-cpu --latency-only --summary <rapport>
```
