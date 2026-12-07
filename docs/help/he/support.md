# דיווחי באגים ובנייה מקוד מקור

השתמשו במאגר לדיווחי תקלות, לגרסאות עדכניות ולתרומות. [מדריך פתרון הבעיות](troubleshooting.md) מכסה התאוששות בטוחה לפני דיווח על תקלה.

## דיווח על באג {#report-a-bug}

1. פתחו **הגדרות → מידע → אבחון**.
2. בחרו **דווח על באג** לפתיחת טופס דיווח התקלה ב־GitHub.
3. בדקו את פרטי הגרסה/הלקוח שמולאו מראש. הוסיפו שחזור מינימלי, התנהגות צפויה ותוצאה בפועל, ואז שלחו דרך GitHub.

הפעולה ממלאת מראש את גרסאות CodeNomad ו־OpenCode (לרבות שירות OpenCode הפועל כשהוא שונה מהגרסה המותקנת), את מערכת ההפעלה שלכם, את סוג הלקוח (עם ה־user agent של הדפדפן בדפדפן אינטרנט) ואת מערכת ההפעלה של השרת. היא אינה ממלאת מראש כתובות מאזינים, נתיבי סביבת עבודה, פרטי התחברות או טקסט שיחה. פתיחת הטופס אינה שליחת דיווח.

אם דרוש אבחון נוסף, **העתק ללוח** או **הורד .txt** מפיקים דוח נפרד. דוח מפורט זה יכול להכיל נתיבים מקומיים וכתובות רשת: בדקו והשחירו אותו לפני צירופו. צילום מסך או קטע יומן עדיין יכולים להכיל סודות גם כשדוח האבחון האוטומטי אינו כולל סודות אימות.

## קהילה וגרסאות {#community}

| משאב | שימוש |
| --- | --- |
| [מאגר CodeNomad](https://github.com/NeuralNomadsAI/CodeNomad) | קוד מקור, פעילות הפרויקט ותיעוד. |
| [דיווחים](https://github.com/NeuralNomadsAI/CodeNomad/issues) | חפשו דיווחים קיימים לפני פתיחת באג שניתן לשחזור או בקשת תכונה. |
| [בקשות משיכה](https://github.com/NeuralNomadsAI/CodeNomad/pulls) | סקירת שינויים מוצעים או תיאום תרומה. |
| [עמוד ההורדה](download.md) | גרסאות שולחן העבודה היציבות האחרונות לפלטפורמה שלכם. |
| [הגרסה האחרונה](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | קובצי הורדה יציבים. |
| [כל הגרסאות](https://github.com/NeuralNomadsAI/CodeNomad/releases) | תצוגות מקדימות שפורסמו והערות גרסה. |
| [Neural Nomads](https://github.com/NeuralNomadsAI) | ארגון הפרויקט. |
| [רישיון MIT](../../../LICENSE) | תנאי הרישיון. |

לבעיות בתצורה המקורית של OpenCode ולא בפקדי CodeNomad, עיינו ב־[תיעוד OpenCode](https://opencode.ai/v2/docs/) וב־[גרסאות המקור](https://github.com/anomalyco/opencode/releases).

## בנייה מקוד מקור {#build-from-source}

השתמשו ב־Rust `1.99.1` (`rustup`), ב־Git, ב־OpenCode CLI תואם ובגרסת Node.js המקובעת ב־`.node-version` (לסקריפטים של אריזה ועזרה). במחשבי שולחן עבודה x86_64 וב־Linux יש להתקין `nasm` עבור אסמבלי של AVIF; ב־Linux נדרשות גם כותרות פיתוח עבור Vulkan, Wayland/X11, `libxkbcommon`, GTK 3, WebKitGTK 4.1 ו־`pkg-config`. הריצו את הפקודות מעותק פיתוח:

```sh
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
npm ci --ignore-scripts
cargo build --locked -p codenomad-rune-app --bin codenomad-rune
cargo build --locked --manifest-path packages/server-rs/Cargo.toml
```

עבור חבילת ה־WebAssembly לדפדפן, הוסיפו את היעד `wasm32-unknown-unknown` (`rustup target add --toolchain 1.99.1 wasm32-unknown-unknown`), התקינו את גרסת `wasm-bindgen-cli` המקובעת ב־`Cargo.lock`, בנו עם `--profile wasm-dist` וארזו באמצעות `node scripts/rune/bundle-web.mjs`. עבור Android, הוסיפו את `aarch64-linux-android`, הגדירו את Android SDK/NDK, בנו את דוגמת הספרייה `android` עם `--features android` וארזו את קובץ ה־APK באמצעות `node scripts/rune/bundle-android.mjs`.

אריזה מקורית דורשת את כלי היעד המתאימים; העדיפו בנייה במערכת ההפעלה של היעד.

### בנייה ואימות {#build-and-validate}

| פקודה, משורש המאגר | מטרה |
| --- | --- |
| `cargo build --locked -p codenomad-rune-app --bin codenomad-rune` | בניית לקוח שולחן העבודה (`codenomad-rune`). |
| `cargo build --locked --release --manifest-path packages/server-rs/Cargo.toml` | בניית שרת ה־Rust העצמאי (`codenomad-rs`). |
| `cargo build --locked --target wasm32-unknown-unknown --profile wasm-dist --no-default-features -p codenomad-rune-app` | בניית לקוח ה־WebAssembly לגישה מהדפדפן ומהנייד. |
| `cargo build --locked --profile dist --target aarch64-linux-android --features android --example android -p codenomad-rune-app` | בניית ספריית Android arm64 (נארוזת עם `scripts/rune/bundle-android.mjs`). |
| `cargo test --locked --workspace` | הרצת בדיקות לקוח ה־Rust וה־crates המשותפים. |
| `cargo test --locked --manifest-path packages/server-rs/Cargo.toml` | הרצת בדיקות שרת ה־Rust. |
| `cargo fmt --all -- --check` | בדיקת עיצוב קוד ב־workspace של Rust (`--manifest-path packages/server-rs/Cargo.toml` לשרת). |
| `cargo clippy --locked --workspace --all-targets -- -D clippy::correctness -D clippy::suspicious` | הרצת בדיקות Clippy לתקינות ולקוד חשוד. |
| `cargo run --locked -p rune-style-policy` | אימות עמידה באסימוני ערכת העיצוב ובמדיניות הסגנון. |
| `npm run test:help` | אימות כל שפות העזרה הציבורית והקישורים. |
| `npm run build:help` | בניית העזרה הציבורית העצמאית אל `dist/help`. |

בניית העזרה אינה דורשת שירות CodeNomad או OpenCode פועל. ראו [BUILD.md](../../../BUILD.md) לפרטי אריזה ו־[CONTRIBUTING.md](../../../CONTRIBUTING.md) לאימות ממוקד ולנוהלי PR.

## מפת החבילות ותרומה {#contribute}

| חבילה / crate | אחריות |
| --- | --- |
| `packages/rune-app` (`codenomad-rune-app`) | לקוחות שולחן עבודה, WebAssembly, Android ו־iOS, פקדים ומתאמים. |
| `packages/server-rs` (`codenomad-rs`) | שרת Rust: פקדי סביבת עבודה/API/Git, חיבור OpenCode, אימות, שליטה מרחוק, אירועים וקול. |
| `crates/rune-theme-codenomad` | אסימוני ערכת עיצוב, רכיבי ממשק משותפים, עיבוד Markdown/מתמטיקה וקטלוגי שפה בעשר שפות. |
| `crates/codenomad-*` | פרוטוקול לקוח (`codenomad-client`), סביבת סקריפטים PsychoScript (`codenomad-panel-script`), תצוגות רשת בשולחן עבודה, תהליך מארח, מעדכן, מתקינים והתראות. |
| `crates/rune-style-policy` | בודק עמידה בערכת העיצוב ובמדיניות הסגנון בזמן בנייה. |

1. דונו בהיקף בדיווח הרלוונטי לפני מימוש עבודה חופפת.
2. הסתעפו מ־`dev` ושמרו על שינוי ממוקד.
3. הריצו בדיקות לאזור המושפע, עדכנו עזרת משתמש לצד ההתנהגות והפנו את ה־PR ל־`dev`.

מקורות העזרה הציבורית נמצאים ב־`docs/help/<locale>/`. שמרו בתרגומים על המזהה המפורש, הרמה והסדר של כל כותרת באנגלית; כותרות מתורגמות חייבות לא לשבור קישורים עמוקים. [חוזה תחזוקת העזרה](../../../dev-docs/USER_HELP.md) מתאר בדיקות שלמות קפדניות ואת תהליך הפרסום הסטטי.
