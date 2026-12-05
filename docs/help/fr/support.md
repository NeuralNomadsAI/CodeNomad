# Signalement de bugs et compilation depuis les sources

Utilisez le dépôt pour les signalements de bugs, versions actuelles et contributions. Le [guide de dépannage](troubleshooting.md) couvre la récupération sûre avant de signaler un problème.

## Signaler un bug {#report-a-bug}

1. Ouvrez **Paramètres → Info → Diagnostics**.
2. Sélectionnez **Signaler un bug** pour ouvrir le formulaire de ticket GitHub.
3. Vérifiez les informations de version/client préremplies. Ajoutez une reproduction minimale, le comportement attendu et le résultat réel, puis soumettez via GitHub.

L’action préremplit les versions de CodeNomad et d’OpenCode (y compris celle du service OpenCode en cours lorsqu’elle diffère de la version installée), votre système d’exploitation, le type de client (avec l’agent utilisateur du navigateur dans un navigateur web) et le système d’exploitation du serveur. Elle ne préremplit pas les adresses d’écoute, chemins de travail, identifiants ou textes de conversation. Ouvrir le formulaire ne soumet pas de ticket.

Pour davantage de diagnostics, **Copier dans le presse-papiers** ou **Télécharger .txt** produit un rapport distinct. Ce rapport plus complet peut contenir des chemins locaux et adresses réseau : relisez-le et masquez-les avant de le joindre. Une capture ou un extrait de journal peut encore contenir des secrets même si le diagnostic automatique exclut les secrets d’authentification.

## Communauté et versions {#community}

| Ressource | Utilisation |
| --- | --- |
| [Dépôt CodeNomad](https://github.com/NeuralNomadsAI/CodeNomad) | Sources, activité du projet et documentation. |
| [Tickets](https://github.com/NeuralNomadsAI/CodeNomad/issues) | Rechercher les signalements existants avant un bug reproductible ou une demande de fonctionnalité. |
| [Pull requests](https://github.com/NeuralNomadsAI/CodeNomad/pulls) | Examiner les changements proposés ou coordonner une contribution. |
| [Page de téléchargement](download.md) | Les dernières distributions de bureau stables pour votre plateforme. |
| [Dernière version](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | Téléchargements stables. |
| [Toutes les versions](https://github.com/NeuralNomadsAI/CodeNomad/releases) | Préversions publiées et notes de version. |
| [Neural Nomads](https://github.com/NeuralNomadsAI) | Organisation du projet. |
| [Licence MIT](../../../LICENSE) | Conditions de licence. |

Pour les problèmes de configuration native OpenCode plutôt que de commandes CodeNomad, consultez la [documentation OpenCode](https://opencode.ai/v2/docs/) et les [versions amont](https://github.com/anomalyco/opencode/releases).

## Compiler depuis les sources {#build-from-source}

Utilisez Rust `1.99.1` (`rustup`), Git, une CLI OpenCode compatible et la version de Node.js épinglée dans `.node-version` (pour les scripts d’empaquetage et d’aide). Sur les hôtes de bureau x86_64 et Linux, installez `nasm` pour l’assemblage AVIF ; Linux nécessite aussi les en-têtes de développement Vulkan, Wayland/X11, `libxkbcommon`, GTK 3, WebKitGTK 4.1 et `pkg-config`. Exécutez les commandes depuis une copie de développement :

```sh
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
cargo build --locked -p codenomad-rune-app --bin codenomad-rune
cargo build --locked --manifest-path packages/server-rs/Cargo.toml
```

Pour le paquet WebAssembly navigateur, ajoutez la cible `wasm32-unknown-unknown` (`rustup target add --toolchain 1.99.1 wasm32-unknown-unknown`), installez la version de `wasm-bindgen-cli` épinglée dans `Cargo.lock`, compilez avec `--profile wasm-dist`, puis assemblez-le avec `node scripts/rune/bundle-web.mjs`. Pour Android, ajoutez `aarch64-linux-android`, configurez le SDK/NDK Android, compilez l’exemple de bibliothèque `android` avec `--features android`, puis assemblez l’APK avec `node scripts/rune/bundle-android.mjs`.

La création de paquets natifs nécessite les outils de cible appropriés ; privilégiez une compilation sur le système cible.

### Compiler et valider {#build-and-validate}

| Commande, depuis la racine du dépôt | But |
| --- | --- |
| `cargo build --locked -p codenomad-rune-app --bin codenomad-rune` | Compiler le client de bureau (`codenomad-rune`). |
| `cargo build --locked --release --manifest-path packages/server-rs/Cargo.toml` | Compiler le serveur Rust autonome (`codenomad-rs`). |
| `cargo build --locked --target wasm32-unknown-unknown --profile wasm-dist --no-default-features -p codenomad-rune-app` | Compiler le client WebAssembly pour l’accès navigateur et mobile. |
| `cargo build --locked --profile dist --target aarch64-linux-android --features android --example android -p codenomad-rune-app` | Compiler la bibliothèque Android arm64 (empaquetée avec `scripts/rune/bundle-android.mjs`). |
| `cargo test --locked --workspace` | Exécuter les tests du client Rust et des crates partagés. |
| `cargo test --locked --manifest-path packages/server-rs/Cargo.toml` | Exécuter les tests du serveur Rust. |
| `cargo fmt --all -- --check` | Vérifier le formatage de l’espace de travail Rust (`--manifest-path packages/server-rs/Cargo.toml` pour le serveur). |
| `cargo clippy --locked --workspace --all-targets -- -D clippy::correctness -D clippy::suspicious` | Exécuter les vérifications Clippy de justesse et de code suspect. |
| `cargo run --locked -p rune-style-policy` | Vérifier la conformité aux jetons de thème et à la politique de style. |
| `npm run test:help` | Valider toutes les langues et tous les liens de l’aide publique. |
| `npm run build:help` | Compiler l’aide publique autonome dans `dist/help`. |

La compilation de l’aide ne nécessite pas de service CodeNomad ou OpenCode actif. Voir [BUILD.md](../../../BUILD.md) pour les détails de création des paquets et [CONTRIBUTING.md](../../../CONTRIBUTING.md) pour la validation ciblée et les conventions de PR.

## Carte des paquets et contribution {#contribute}

| Paquet / crate | Responsabilité |
| --- | --- |
| `packages/rune-app` (`codenomad-rune-app`) | Espace de travail client natif bureau, WebAssembly et Android, commandes et adaptateurs de plateforme. |
| `packages/server-rs` (`codenomad-rs`) | Serveur Rust : commandes espace de travail/API/Git, connexion OpenCode, authentification, Contrôle à distance, événements et voix. |
| `crates/rune-theme-codenomad` | Jetons de thème, composants d’interface partagés, rendu Markdown/math et catalogues en dix langues. |
| `crates/codenomad-*` | Protocole client (`codenomad-client`), moteur de scripts PsychoScript (`codenomad-panel-script`), vues web bureau, processus hôte, mise à jour, installateurs et notifications. |
| `crates/rune-style-policy` | Vérificateur de thème et de politique de style à la compilation. |

1. Discutez de la portée dans le ticket pertinent avant de réaliser un travail qui se chevauche.
2. Créez votre branche depuis `dev` et gardez le changement ciblé.
3. Exécutez les contrôles de la zone concernée, mettez l’aide à jour avec le comportement et ciblez `dev` pour votre PR.

Les sources d’aide publique se trouvent dans `docs/help/<locale>/`. Préservez l’ID explicite, le niveau et l’ordre de chaque titre anglais dans les traductions ; les titres traduits ne doivent pas casser les liens profonds. Le [contrat de maintenance de l’aide](../../../dev-docs/USER_HELP.md) décrit les contrôles stricts d’exhaustivité et le pipeline de publication statique.
