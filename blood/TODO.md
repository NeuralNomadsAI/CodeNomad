# À faire

La liste de tout le portage, pour Pascal et pour tout agent qui reprend le travail. Celui qui coordonne la tient à jour à chaque étape intégrée. Une ligne finie est effacée : l'historique est dans Git, le détail dans `gaps/`.

**État :** `[ ]` à commencer, `[~]` en cours, `[v]` écrit mais pas encore intégré, `[?]` attend Pascal.

## 1. Ce que Pascal attend d'abord

- [~] Une seule appli : ouvrir `CodeNomad-Blood.exe` suffit, serveur compris, déjà connecté, sans mot de passe
- [~] Sessions et statuts affichés tout de suite à l'ouverture, sans tout relire 200 par 200
- [~] Moins de demandes à OpenCode et moins de processeur quand des agents travaillent (15 à 20 % d'un cœur mesurés)
- [~] Défilement des conversations et réponses en direct aussi fluides qu'en Rust
- [ ] Nouvelle alpha avec ces points, essayée à la taille réelle : 19 200 sessions, 212 dossiers de travail, dix agents
- [ ] Clavier : `Ctrl+^` dans l'appli, dès le passage à Blood 0.0.30

## 2. Plus rien d'autre que du Blood dans l'appli

| | Quoi | Remplacé par | Où en est-on |
|---|---|---|---|
| [~] | SQLite | `bsqlite`, dans le fork | lecture partagée prouvée sous Windows ; toutes nos requêtes ; puis l'écriture partagée |
| [~] | QuickJS et sucrase (extensions) | PsychoScript | essais et vitesse |
| [~] | AWS-LC (HTTPS) | `tls` et `crypto` de Blood | RSA, certificats, puis bascule ; `gaps/tls.md` |
| [~] | C de la vue web | paquet `webview` du fork | Windows et Linux écrits ; macOS à essayer |
| [~] | C du système : son, notifications, fichiers, fenêtres, lancement de programmes | Blood | dates, tri des noms et groupes de processus écrits |
| [~] | C du serveur : surveillance et publication de fichiers, mémoire, coffre | Blood | réseau terminé |
| [~] | Dictée locale | moteur `ears`, en Blood | écrit, essai réel à faire |
| [ ] | Outils d'essai en PowerShell et JavaScript | Blood | en dernier, ils ne sont pas dans l'appli |

## 3. Plus rien d'autre que du Blood dans Blood

- [~] Framework d'interface sous Windows, 15 900 lignes de C (`gaps/ui-native.md`) : presse-papiers, puis fenêtre, dessin, texte, accessibilité
- [ ] Le même sous Linux, macOS et Android : à étudier
- [ ] Petites liaisons en C du terminal et du réseau, si l'appli s'en sert

## 4. Bricolages à remplacer (`gaps/native.md`)

- [~] Ne redessiner que ce qui change
- [~] Zone de saisie qui grandit, champ de mot de passe, menu Édition, choix des polices
- [~] Notifications Windows
- [ ] Défilement géré par `ui`, glisser près d'un bord compris
- [ ] Sélection de texte sur plusieurs messages, dans `ui` (le plus gros morceau)
- [ ] Hauteur d'un texte selon sa largeur, sans deuxième image
- [ ] Menus, info-bulles, interrupteurs et fenêtres de `ui.kit`, sans changer l'apparence sans accord
- [ ] Barre de titre, icônes vectorielles, pages web qui suivent la fenêtre
- [ ] Dépôt de fichiers sur la fenêtre, maintien d'une touche pour dicter, annulation d'écho

## 5. Le fork et les nouvelles versions de Blood

- [~] Passer à Blood 0.0.30, puis à chaque version (`FORK.md`)
- [v] Hébreu sous Windows, ouverture rapide, mémoire des lettres, repos, `Ctrl+^`
- [~] Boutons désactivés annoncés comme boutons par les lecteurs d'écran
- [ ] Publier le fork chez NeuralNomadsAI dès que l'hébreu est confirmé
- [~] Mémoire que Blood ne rend pas : fils d'exécution et petits textes libérés par un autre fil

## 6. Les autres systèmes

- [v] Android : l'appli s'affiche, s'écrit et se lit avec TalkBack dans l'émulateur
- [~] Android : notifications, travail en arrière-plan, pages web, APK à essayer sur un vrai téléphone
- [~] Linux : suit Windows ; Wayland sans passer par X11 reste à faire
- [?] macOS : demande un Mac Apple Silicon, ou les machines de GitHub
- [ ] iOS et Web : pas commencés

## 7. Serveur

- [~] Tenue sur la durée à la taille réelle, mémoire stable
- [~] Reprise après un quota épuisé, mêmes règles que le serveur Rust
- [~] Association HTTPS entre appareils, sur le chiffrement de Blood
- [~] Onglets de SideCar et aperçus à travers un serveur associé, sans avertissement
- [ ] Ce qui n'a pas de route : `gaps/server-parity.md`

## 8. Questions pour Pascal

- [?] Les dix choix d'apparence de `gaps/looks.md`, dont les deux barres du haut (« ok pour tout » suffit)
- [?] « Interrompu » et « Erreur » à la fin d'une réponse coupée : les garder ? (conseil : oui)
- [?] Longs essais et macOS sur les machines de GitHub ?
- [?] Installer l'APK d'essai sur son téléphone, quand elle sera prête

## 9. Avant le changement de fournisseur, le 3 janvier au soir

- [ ] Tout intégrer, rien ne reste sur une branche locale sans une ligne ici
- [ ] Écrire la reprise : règles, outils, pièges, ordre de la suite
- [ ] Fermer les essais, les automatisations et les dossiers de travail
