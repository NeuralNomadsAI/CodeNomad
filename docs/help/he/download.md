# הורדת CodeNomad

יישום שולחן עבודה חינמי בקוד פתוח (MIT) ל־Windows, ל־macOS ול־Linux, וכן יישום מרוחק ל־Android. הוא מתחבר לשירות OpenCode שלכם; בדקו תחילה את [הדרישות](install.md#requirements).

## יישומי שולחן העבודה ו־Android {#desktop}

{{release}}

{{download-button}}

| פלטפורמה | Rune (מקורי חדש) | Tauri | Electron |
| --- | --- | --- | --- |
| Windows 10 ואילך | [מתקין, x64](release:rune-windows-x64) | [מתקין, x64](release:tauri-windows-x64) | [ZIP, x64](release:electron-windows-x64) |
| macOS — Rune ו־Tauri: ‏14 ואילך; Electron: ‏13.5 ואילך | [ארכיון, Apple Silicon](release:rune-macos-arm64) · [ארכיון, Intel](release:rune-macos-x64) | [ZIP, Apple Silicon](release:tauri-macos-arm64) · [ZIP, Intel](release:tauri-macos-x64) | [ZIP, Apple Silicon](release:electron-macos-arm64) · [ZIP, Intel](release:electron-macos-x64) |
| Linux (נבדק ב־Ubuntu 24.04) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | [AppImage, x64](release:tauri-linux-x64) | [חבילת Debian, x64](release:electron-linux-x64) |
| Android 8.0 ‏(API 26) ואילך | [APK חתום, arm64](release:rune-android-arm64) | — | — |

שלוש גרסאות שולחן העבודה מספקות את אותה סביבת עבודה ואוטומציית דפדפן מקורית באמצעות סוכנים ב־Windows, ב־macOS וב־Linux. ‏Rune הוא היישום המקורי החדש ב־Rust (כולל שרת `codenomad-rs` ללא צורך ב־Node.js, וכן Linux arm64 ו־APK מרוחק ל־Android); ‏Rune ו־Tauri מתקינים עדכונים מתוך היישום, ואילו Electron מתעדכן בהורדת גרסה חדשה. ב־macOS וב־Linux, ‏Rune ו־Tauri משתמשים בתצוגות WebKit מקוריות עם מגבלות צפיפות וקלט התלויות במנוע. [השוואת הגרסאות](install.md#desktop-downloads).

## שרת Rust עצמאי {#standalone-server}

הריצו את CodeNomad ללא Node.js באמצעות הארכיון המקורי של `codenomad-rs` (כולל ממשק הדפדפן והתוספים):

| פלטפורמה | שרת Rust עצמאי (`codenomad-rs`) |
| --- | --- |
| Windows 10 ואילך | [ZIP, x64](release:server-windows-x64) |
| macOS 14 ואילך | [ארכיון, Apple Silicon](release:server-macos-arm64) · [ארכיון, Intel](release:server-macos-x64) |
| Linux | [ארכיון, x64](release:server-linux-x64) · [ארכיון, arm64](release:server-linux-arm64) |

התקינו בפקודה אחת (מאמתת SHA-256 מול `latest-rune.json`) ועדכנו בהמשך במקום באמצעות `codenomad-rs --upgrade`:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## מנהלי חבילות {#package-managers}

ב־Windows, ‏winget מתקין את גרסת Rune או את גרסת Tauri:

```sh
winget install NeuralNomadsAI.CodeNomadRune
winget install NeuralNomadsAI.CodeNomad
```

כדי להריץ את CodeNomad כשרת עצמאי ולהשתמש בו בדפדפן, הפעילו אותו עם npm במארח שמותקן בו Node.js 24:

```sh
npx @neuralnomads/codenomad --generate-token --launch
```

העמוד [שרת עצמאי](server.md#run) מכסה את ההתחברות הראשונה, ההתקנה הגלובלית, הכתובות והאימות; [הדרישות](install.md#requirements) מפרטות את Node.js, Git ו־OpenCode.

## התקנה והפעלה ראשונה {#verify-and-install}

הורידו רק מהעמוד הזה או מ־[הגרסאות הרשמיות](https://github.com/NeuralNomadsAI/CodeNomad/releases), ולעולם אל תריצו ארכיון שאינו מהימן רק כדי לעקוף אזהרה.

- **Linux**: הפכו את ה־AppImage לקובץ הרצה (Rune x64/arm64 או Tauri x64) או התקינו את חבילת Debian של Electron; ראו [התקנה ב־Linux](install.md#linux-install).
- **macOS**: אם macOS חוסם את ההפעלה הראשונה, ראו [הסגר ב־macOS](troubleshooting.md#macos-quarantine).
- **Android**: התקינו את ה־APK החתום של Rune וצמדו למארח CodeNomad פעיל; ראו [מובייל ו־PWA](mobile.md).
- **כל הפלטפורמות**: התקינו Git ו־OpenCode CLI תואם כמפורט ב־[דרישות](install.md#requirements), ואז [בחרו OpenCode בהפעלה הראשונה](install.md#first-launch). בעיות הפעלה אחרות מכוסות ב־[פתרון בעיות](troubleshooting.md#desktop-launch).

## תמיכה בפיתוח {#support-development}

העמוד [תמכו ב־CodeNomad](sponsor.md) מסביר למה החסות חשובה ואיך היא מנוהלת.

{{funding}}
