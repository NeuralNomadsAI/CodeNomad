# הורדת CodeNomad

חופשי וקוד פתוח (MIT). יישום שולחן העבודה כולל את `codenomad-rs` ומתחבר לשירות OpenCode שלכם. בדקו את [הדרישות](install.md#requirements).

## יישומי שולחן עבודה ונייד {#desktop}

{{release}}

{{download-button}}

| פלטפורמה | הורדה | הערות |
| --- | --- | --- |
| Windows 10 ואילך | [מתקין, x64](release:rune-windows-x64) | מתקין למשתמש יחיד (`setup.exe`); תצוגות מקדימות מוטמעות משתמשות ב־WebView2. |
| macOS 14 ואילך (תצוגות מקדימות לפי פרופיל) | [ארכיון, Apple Silicon](release:rune-macos-arm64) · [ארכיון, Intel](release:rune-macos-x64) | מחלץ את `CodeNomad Rune.app`; תצוגות מקדימות מוטמעות משתמשות ב־WKWebView. |
| Linux ‏(glibc 2.35+ x64 / 2.39+ arm64) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | דורש מנהלי התקן Vulkan/OpenGL ו־WebKitGTK 4.1 לתצוגות מקדימות מוטמעות. |
| Android 8.0 ‏(API 26) ואילך | [APK חתום, arm64](release:rune-android-arm64) | לקוח מרוחק למארח CodeNomad פעיל; ראו [גישה מנייד](mobile.md#android-app). |
| iPhone ו־iPad | [IPA לא חתום](https://github.com/NeuralNomadsAI/CodeNomad/releases) | ראו [התקנה ב־iPhone וב־iPad](mobile.md#ios-app). |

גרסאות שולחן העבודה כוללות את היישום המקורי, את שרת `codenomad-rs` ואת חבילת הדפדפן WebAssembly, עם עדכונים מתוך היישום וללא צורך ב־Node.js או ב־npm. אוטומציית דפדפן מקורית באמצעות סוכנים נתמכת ב־Windows, ב־macOS וב־Linux; ‏macOS ו־Linux משתמשות בתצוגות WebKit עם מגבלות צפיפות וקלט התלויות במנוע. [פרטי פלטפורמות](install.md#desktop-downloads).

## שרת Rust עצמאי {#standalone-server}

הריצו את CodeNomad ללא Node.js באמצעות הארכיון המקורי של `codenomad-rs` (כולל ממשק הדפדפן והתוספים):

| פלטפורמה | שרת Rust עצמאי (`codenomad-rs`) |
| --- | --- |
| Windows 10 ואילך | [ZIP, x64](release:server-windows-x64) |
| macOS 14 ואילך | [ארכיון, Apple Silicon](release:server-macos-arm64) · [ארכיון, Intel](release:server-macos-x64) |
| Linux | [ארכיון, x64](release:server-linux-x64) · [ארכיון, arm64](release:server-linux-arm64) |

התקינו בפקודה אחת ועדכנו מאוחר יותר עם `codenomad-rs --upgrade`. המתקין מאמת את הארכיון אם `latest-rune.json` כולל טביעת SHA-256:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## מנהלי חבילות ושרת עצמאי {#package-managers}

WinGet מציע את CodeNomad 1.x בשם `NeuralNomadsAI.CodeNomad`. להתקנת CodeNomad 2.0 ב־Windows פתחו את [הגרסאות ב־GitHub](https://github.com/NeuralNomadsAI/CodeNomad/releases), בחרו גרסת תצוגה מקדימה שפורסמה מסוג `v2.0.0-dev-*` והפעילו את `CodeNomad-Rune-windows-x64-<version>-setup.exe` שלה.

כדי להריץ את CodeNomad כשרת עצמאי ולהשתמש בו בדפדפן, הפעילו את `codenomad-rs` במארח יחד עם חבילת הממשק WebAssembly בתיקיית `public/`:

```sh
codenomad-rs serve --generate-token
```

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
