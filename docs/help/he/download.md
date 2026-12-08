# הורדת CodeNomad

חופשי וקוד פתוח (MIT). יישום שולחן העבודה כולל את `codenomad-rs` ומתחבר לשירות OpenCode שלכם. בדקו את [הדרישות](install.md#requirements).

## יישומי שולחן עבודה ונייד {#desktop}

המדריך מתייחס ל־CodeNomad 2.0. בחרו את גרסת התצוגה המקדימה 2.0 העדכנית ביותר ב[דף הגרסאות](https://github.com/NeuralNomadsAI/CodeNomad/releases), ואז את הקובץ שמופיע בעמודת התצוגה המקדימה. בשמות הקבצים שלהלן, `<version>` הוא תג הגרסה שנבחר בלי ה־`v` בתחילתו. בשולחן העבודה הכפתור האוטומטי והעמודה היציבה מפנים לגרסה היציבה העדכנית. בטלפון או בטאבלט הכפתור האוטומטי פותח את [מדריך הגישה מהנייד](mobile.md).

{{release}}

{{download-button}}

| פלטפורמה | קובץ תצוגה מקדימה של 2.0 | יציבה | הערות |
| --- | --- | --- | --- |
| Windows 10 ואילך | `CodeNomad-Rune-windows-x64-<version>-setup.exe` | [מתקין, x64](release:rune-windows-x64) | מתקין למשתמש יחיד (`setup.exe`); תצוגות מקדימות מוטמעות משתמשות ב־WebView2. |
| macOS 14 ואילך (תצוגות מקדימות לפי פרופיל) | `CodeNomad-Rune-macos-<arch>-<version>.app.tar.gz` (`arm64` / `x64`) | [ארכיון, Apple Silicon](release:rune-macos-arm64) · [ארכיון, Intel](release:rune-macos-x64) | מחלץ את `CodeNomad Rune.app`; תצוגות מקדימות מוטמעות משתמשות ב־WKWebView. |
| Linux ‏(glibc 2.35+ x64 / 2.39+ arm64) | `CodeNomad-Rune-linux-<arch>-<version>.AppImage` (`x64` / `arm64`) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | דורש מנהלי התקן Vulkan/OpenGL ו־WebKitGTK 4.1 לתצוגות מקדימות מוטמעות. |
| Android 8.0 ‏(API 26) ואילך | `CodeNomad-Rune-android-arm64-<version>.apk` | [APK חתום, arm64](release:rune-android-arm64) | לקוח מרוחק למארח CodeNomad פעיל; ראו [גישה מנייד](mobile.md#android-app). |
| iPhone ו־iPad | `CodeNomad-Rune-ios-<version>-unsigned.ipa` | [יציבה](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | ראו [התקנה ב־iPhone וב־iPad](mobile.md#ios-app). |

גרסאות שולחן העבודה כוללות את היישום המקורי, את שרת `codenomad-rs` ואת חבילת הדפדפן WebAssembly, עם עדכונים מתוך היישום וללא צורך ב־Node.js או ב־npm. אוטומציית דפדפן מקורית באמצעות סוכנים נתמכת ב־Windows, ב־macOS וב־Linux; ‏macOS ו־Linux משתמשות בתצוגות WebKit עם מגבלות צפיפות וקלט התלויות במנוע. ב־Linux, תצוגות מקדימות מוטמעות דורשות חלון X11; חלונות Wayland מקוריים אינם נתמכים. [פרטי פלטפורמות](install.md#desktop-downloads).

## שרת Rust עצמאי {#standalone-server}

להתקנת CodeNomad 2.0 ללא ממשק גרפי, מצאו את גרסת התצוגה המקדימה 2.0 העדכנית ב[דף הגרסאות](https://github.com/NeuralNomadsAI/CodeNomad/releases) ובחרו את הארכיון המתאים. כל ארכיון מכיל את `codenomad-rs`, ממשק האינטרנט שלו והתוספים.

| פלטפורמה | קובץ תצוגה מקדימה של 2.0 | יציבה |
| --- | --- | --- |
| Windows 10 ואילך | `CodeNomad-Server-windows-x64-<version>.zip` | [ZIP, x64](release:server-windows-x64) |
| macOS 14 ואילך | `CodeNomad-Server-macos-<arch>-<version>.tar.gz` (`arm64` / `x64`) | [ארכיון, Apple Silicon](release:server-macos-arm64) · [ארכיון, Intel](release:server-macos-x64) |
| Linux | `CodeNomad-Server-linux-<arch>-<version>.tar.gz` (`x64` / `arm64`) | [ארכיון, x64](release:server-linux-x64) · [ארכיון, arm64](release:server-linux-arm64) |

להתקנה בפקודה אחת בחרו במפורש את ערוץ התצוגה המקדימה. הערוץ עוקב אחר הגרסה המתאימה העדכנית ביותר; לגרסה מסוימת, השתמשו בארכיון שלה. ב־macOS וב־Linux ודאו ש־`python3`,‏ `curl` ו־`tar` נמצאים ב־`PATH`. תוכנית ההתקנה בודקת את גיבוב SHA-256 של הארכיון אם הוא מופיע ב־`latest-rune.json`:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh -s -- --channel preview

# Windows (PowerShell)
& ([scriptblock]::Create((irm 'https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1'))) -Channel preview
```

## מנהלי חבילות ושרת עצמאי {#package-managers}

WinGet מציע את CodeNomad 1.x בשם `NeuralNomadsAI.CodeNomad`. ל־CodeNomad 2.0 ב־Windows השתמשו ב[מתקין התצוגה המקדימה](#desktop) שלמעלה.

כדי להריץ את CodeNomad כשרת עצמאי ולהשתמש בו בדפדפן, הפעילו את `codenomad-rs` במארח יחד עם חבילת הממשק WebAssembly בתיקיית `public/`:

```sh
codenomad-rs serve --generate-token
```

ב־Windows, לאחר התקנה בפקודה אחת, פתחו את המסוף מחדש כדי לטעון את `PATH` של המשתמש. במידת הצורך, השתמשו ב־`& "$env:LOCALAPPDATA\Programs\CodeNomad Server\codenomad-rs.exe"` ב־PowerShell במקום `codenomad-rs`. ב־macOS וב־Linux הקישור הסמלי כברירת מחדל הוא `~/.local/bin/codenomad-rs`; השתמשו בנתיב זה אם `~/.local/bin` מחוץ ל־`PATH`. ב־macOS וב־Linux המתקין משאיר את `PATH` כפי שהוא.

העמוד [שרת עצמאי](server.md#run) מכסה את ההתחברות הראשונה, מיקום חבילת הממשק, הכתובות והאימות; [הדרישות](install.md#requirements) מפרטות את Git ו־OpenCode (אין צורך בסביבת Node.js במארח השרת).

## התקנה והפעלה ראשונה {#verify-and-install}

הורידו רק מהעמוד הזה או מ־[הגרסאות הרשמיות](https://github.com/NeuralNomadsAI/CodeNomad/releases), ולעולם אל תריצו ארכיון שאינו מהימן רק כדי לעקוף אזהרה.

- **Linux**: הפכו את ה־AppImage לקובץ הרצה (או הריצו עם `--appimage-extract-and-run` אם FUSE אינו זמין); ראו [התקנה ב־Linux](install.md#linux-install).
- **macOS**: חלצו את `CodeNomad Rune.app`; אם macOS חוסם את ההפעלה הראשונה, ראו [הסגר ב־macOS](troubleshooting.md#macos-quarantine).
- **Android**: התקינו את ה־APK החתום וצמדו למארח שלכם; ראו [יישום Android](mobile.md#android-app).
- **מארח השרת**: התקינו Git ו־CLI תואם של OpenCode לפי [הדרישות](install.md#requirements). בשולחן העבודה, [בחרו OpenCode בהפעלה הראשונה](install.md#first-launch).

## תמיכה בפיתוח {#support-development}

העמוד [תמכו ב־CodeNomad](sponsor.md) מסביר למה החסות חשובה ואיך היא מנוהלת.

{{funding}}
