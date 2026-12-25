# הורדת CodeNomad

חופשי וקוד פתוח (MIT). אפליקציית שולחן העבודה כוללת את `codenomad-rs` ומתחברת לשירות OpenCode שלכם. בדקו קודם את [הדרישות](install.md#requirements).

## אפליקציות לשולחן העבודה ולנייד {#desktop}

בשולחן העבודה הכפתור האוטומטי והטבלה שלהלן מורידים את הגרסה היציבה העדכנית ביותר של CodeNomad. בטלפון או בטאבלט הכפתור האוטומטי פותח את [מדריך הגישה מהנייד](mobile.md). גרסאות תצוגה מקדימה ואלפא זמינות ב[דף הגרסאות](https://github.com/NeuralNomadsAI/CodeNomad/releases).

{{release}}

{{download-button}}

| פלטפורמה | הורדה | הערות |
| --- | --- | --- |
| Windows 10 ואילך | [מתקין, x64](release:rune-windows-x64) | מתקין למשתמש יחיד (`setup.exe`); תצוגות מקדימות מוטמעות משתמשות ב־WebView2. |
| macOS 14 ואילך (תצוגות מקדימות לפי פרופיל) | [ארכיון, Apple Silicon](release:rune-macos-arm64) · [ארכיון, Intel](release:rune-macos-x64) | מחלץ את `CodeNomad.app`; תצוגות מקדימות מוטמעות משתמשות ב־WKWebView. |
| Linux ‏(glibc 2.35+ x64 / 2.39+ arm64) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | דורש מנהלי התקן Vulkan/OpenGL ו־WebKitGTK 4.1 לתצוגות מקדימות מוטמעות. |
| Android 8.0 ‏(API 26) ואילך | [APK חתום, arm64](release:rune-android-arm64) | לקוח מרוחק למארח CodeNomad פעיל; ראו [אפליקציית Android](mobile.md#android-app). |
| iPhone ו־iPad | [הגרסה העדכנית](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | קובץ לא חתום `CodeNomad-ios-<version>-unsigned.ipa`; ראו [התקנה ב־iPhone וב־iPad](mobile.md#ios-app). |

גרסאות שולחן העבודה כוללות את האפליקציה המקורית, את שרת `codenomad-rs` ואת חבילת הדפדפן WebAssembly, עם עדכונים מתוך האפליקציה וללא צורך ב־Node.js או ב־npm. סוכנים יכולים לפתוח ולקרוא עמודי ווב בתצוגות המקדימות בכל מערכת; [לחיצה, הקלדה וצילומי מסך](browser-sidecars.md#signins-automation) דורשים Windows. ב־Linux, תצוגות מקדימות מוטמעות דורשות חלון X11; חלונות Wayland מקוריים אינם נתמכים. [פרטי פלטפורמות](install.md#desktop-downloads).

## שרת Rust עצמאי {#standalone-server}

להתקנת CodeNomad ללא ממשק גרפי, הורידו את הארכיון המתאים לפלטפורמה שלכם. כל ארכיון מכיל את `codenomad-rs` ואת ממשק האינטרנט שלו.

| פלטפורמה | הורדה |
| --- | --- |
| Windows 10 ואילך | [ZIP, x64](release:server-windows-x64) |
| macOS 14 ואילך | [ארכיון, Apple Silicon](release:server-macos-arm64) · [ארכיון, Intel](release:server-macos-x64) |
| Linux | [ארכיון, x64](release:server-linux-x64) · [ארכיון, arm64](release:server-linux-arm64) |

להתקנת הגרסה היציבה העדכנית של השרת בפקודה אחת (לגרסאות תצוגה מקדימה הגדירו `CODENOMAD_UPDATE_FEED=preview`, או העבירו אל `sh -s -- --channel preview` ב־macOS וב־Linux), השתמשו בסקריפט שלהלן. ב־macOS וב־Linux ודאו ש־`python3`,‏ `curl` ו־`tar` נמצאים ב־`PATH`. תוכנית ההתקנה משווה את הארכיון לגיבוב ה־SHA-256 שלו, אם `latest-rune.json` כולל אותו:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## מנהלי חבילות ושרת עצמאי {#package-managers}

ב־Windows ניתן להתקין גרסאות יציבות דרך WinGet באמצעות `winget install NeuralNomadsAI.CodeNomad`, או להשתמש ב[מתקין](#desktop) שלמעלה.

כדי להריץ את CodeNomad כשרת עצמאי ולהשתמש בו בדפדפן, הפעילו את `codenomad-rs` במארח יחד עם חבילת הממשק WebAssembly בתיקיית `public/`:

```sh
codenomad-rs serve --generate-token
```

ב־Windows, לאחר התקנה בפקודה אחת, פתחו את המסוף מחדש כדי לטעון את `PATH` של המשתמש. במידת הצורך, השתמשו ב־`& "$env:LOCALAPPDATA\Programs\CodeNomad Server\codenomad-rs.exe"` ב־PowerShell במקום `codenomad-rs`. ב־macOS וב־Linux המתקין לא משנה את `PATH`. אם `~/.local/bin` לא נמצא ב־`PATH`, השתמשו בקישור הסמלי שנוצר כברירת מחדל, `~/.local/bin/codenomad-rs`.

העמוד [שרת עצמאי](server.md#run) מכסה את ההתחברות הראשונה, מיקום חבילת הממשק, הכתובות והאימות; [הדרישות](install.md#requirements) מפרטות את Git ו־OpenCode (אין צורך בסביבת Node.js במארח השרת).

## התקנה והפעלה ראשונה {#verify-and-install}

הורידו רק מהעמוד הזה או מ־[הגרסאות הרשמיות](https://github.com/NeuralNomadsAI/CodeNomad/releases), ולעולם אל תריצו ארכיון שאינו מהימן רק כדי לעקוף אזהרה.

- **Linux**: הפכו את ה־AppImage לקובץ הרצה (או הריצו עם `--appimage-extract-and-run` אם FUSE אינו זמין); ראו [התקנה ב־Linux](install.md#linux-install).
- **macOS**: חלצו את `CodeNomad.app`; אם macOS חוסם את ההפעלה הראשונה, ראו [הסגר ב־macOS](troubleshooting.md#macos-quarantine).
- **Android**: התקינו את ה־APK וצמדו אותו למארח שלכם. בגרסת תצוגה מקדימה עם הסיומת `-debug.apk`, התקינו עדכונים ידנית. ראו [אפליקציית Android](mobile.md#android-app).
- **מארח השרת**: התקינו Git ו־CLI תואם של OpenCode לפי [הדרישות](install.md#requirements). בשולחן העבודה אפשר [לבחור את OpenCode בהפעלה הראשונה](install.md#first-launch).
