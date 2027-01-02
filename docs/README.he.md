# CodeNomad

[English](../README.md) · [Français](README.fr.md) · [Deutsch](README.de.md) · [Español](README.es.md) · [Русский](README.ru.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md) · [한국어](README.ko.md) · **עברית** · [Türkçe](README.tr.md) · [नेपाली](README.ne.md)

## לקוח OpenCode מקורי ב-Rust למפתחים

**CodeNomad 2.0** היא סביבת עבודה מקורית ב-**Rust** עבור OpenCode לשולחן העבודה, לדפדפן ולנייד, המשלבת ממשק מואץ GPU הבנוי על [Rune](https://github.com/anomalyco/rune) עם שרת `codenomad-rs` עצמאי. בסיס קוד אחד ב-Rust פועל על **Windows, macOS, Linux, דפדפני WebAssembly, Android ו-iOS** ללא Electron, Chromium או Node.js: הפעלה מהירה, צריכת זיכרון נמוכה ורינדור חלק בשיחות ארוכות ובעבודה מרובת פרויקטים.

> OpenCode נותן לך את המנוע. CodeNomad נותן לך את סביבת העבודה.

![סיור קצר ב-CodeNomad 2.0: Missions רקורסיביים, סינון הודעות בזמן אמת, הבדלי Git מפוצלים, תצוגה מקדימה מובנית והגדרות מקוריות](screenshots/codenomad-2.0-tour.gif)

*ממשק CodeNomad 2.0 (ערכת Classic כהה) עם נתוני הדגמה.*

[הורדת CodeNomad](https://codenomad.neuralnomadsai.org/he/download.html) · [עזרה למשתמש (10 שפות)](https://codenomad.neuralnomadsai.org/he/) · [קריאת המדריך בעברית ב-GitHub](help/he/index.md)

---

## מה מייחד את CodeNomad 2.0

- **⚡ ארכיטקטורת Rust מקורית עם Rune**: ממשק GPU מקורי ושרת Rust (`codenomad-rs`) למחשב, WebAssembly, Android ו-iOS, ללא תלות ב-Node.js או npm בזמן ריצה.
- **🌐 עבודה מול מספר שרתים בחלון אחד**: פתיחת פרויקטים מקומיים לצד מאגרים משרתים מרוחקים בלשוניות של אותו חלון, ב-HTTPS ישיר או דרך **Remote Control** עם [OpenTunnel](https://github.com/anomalyco/opentunnel) ללא פתיחת פורטים.
- **🧭 Missions רקורסיביים (v3)**: האצלת משימות ארוכות או מחזוריות לעץ משימות עם playbooks (`custom`, `debug`, `wayfinder`, `delivery`, `compare`), תזמונים, תתי-משימות מקבילות ודוחות מבוססי ראיות.
- **🧠 קנה מידה גדול, חיפוש היסטוריה ועצי עבודה של Git**: ניהול מאות פרויקטים ואלפי שיחות בלשוניות ללא האטה, חיפוש מלא בין worktrees, סינון בזמן אמת וסקירת diffs.
- **💬 שיחות עשירות ועמידות במכסות**: Markdown, הדגשת קוד, diffs מוטבעים ומפוצלים, תרשימי Mermaid, שאלות צד `/btw` וניסיון חוזר אוטומטי בחידוש מכסה.
- **🧩 הרחבות פאנל JS/TS ו-SideCars**: הרחבות בפאנל הימני, חלונות צפים וכלים מבוססי ווב מקומיים או מרוחקים.
- **🔎 תצוגה מקדימה לדפדפן מונחית סוכנים**: WebView מקורי ב-Windows (WebView2), macOS (WKWebView), Linux (WebKitGTK 4.1) ו-Android WebView.
- **🎙️ קלט קולי ודיבור חי**: הכתבת הנחיות, האזנה לתשובות ושיחה קולית מקומית או מרוחקת.
- **⌨️ התאמה מלאה**: פרופילים מרובי חלונות, פלטת פקודות, קיצורי דרך, 17 ערכות צבע ו-11 שפות כולל תמיכה מלאה ב-RTL.

---

## תחילת עבודה

### 🖥️ אפליקציות שולחן עבודה ונייד

הורד את הגרסה היציבה האחרונה מ[עמוד ההורדות](https://codenomad.neuralnomadsai.org/he/download.html) או מ-[GitHub Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases).

| פלטפורמה | חבילה | ארכיטקטורות | הערות |
| --- | --- | --- | --- |
| Windows | `CodeNomad-windows-x64-<version>-setup.exe` | x64 | מתקין ברמת משתמש, Windows 10+, תצוגות WebView2 |
| macOS | `CodeNomad-macos-<arch>-<version>.app.tar.gz` | Apple Silicon (`arm64`), Intel (`x64`) | מחלץ `CodeNomad.app`, תצוגות WKWebView (לפי פרופיל ב-macOS 14+) |
| Linux | `CodeNomad-linux-<arch>-<version>.AppImage` | x64, arm64 | glibc 2.35+ (x64) / 2.39+ (arm64), WebKitGTK 4.1 ב-X11/XWayland |
| Android | `CodeNomad-android-arm64-<version>.apk` | arm64 | Android 8.0+; לקוח מרוחק עם עדכונים מובנים ל-`codenomad-rs` |
| iOS | `CodeNomad-ios-<version>-unsigned.ipa` | arm64 | iOS 16+; חבילה לא חתומה להתקנה ידנית |

### 💻 שרת עצמאי (`codenomad-rs`)

הפעל את `codenomad-rs` על כל שרת והתחבר מהמחשב, מדפדפן WebAssembly או מאפליקציית Android/iOS.

**התקנה בפקודה אחת**:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

**Remote Control ללא ממשק** (ללא סיסמה או פתיחת פורט):

```bash
codenomad-rs serve --remote-control
```

לכל דגלי ה-CLI והגדרות TLS ראו [מדריך השרת העצמאי](help/he/server.md).

---

## דרישות מערכת

- **[OpenCode V2](https://opencode.ai/v2/docs/)**: מינימום **2.6.7**.
- **[Git](https://git-scm.com/downloads)**: נדרש ב-`PATH` של השרת לפעולות Git ו-worktrees (ללא Git ניתן לעבוד במצב תיקייה בלבד).

---

## בנייה מקוד מקור

```bash
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
cargo +1.99.1 build --locked -p codenomad-rune-app --bin codenomad-rune
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml
```

ראו [BUILD.md](../BUILD.md) ו-[CONTRIBUTING.md](../CONTRIBUTING.md).

---

## קהילה

[![GitHub stars](https://img.shields.io/github/stars/NeuralNomadsAI/CodeNomad?style=flat-square&label=GitHub%20stars)](https://github.com/NeuralNomadsAI/CodeNomad)

---

**נבנה באהבה ♥ על ידי [Neural Nomads](https://neuralnomadsai.org)** · [רישיון MIT](../LICENSE) · [מדיניות פרטיות](../PRIVACY.md) · [מדיניות חתימת קוד](../CODE_SIGNING.md)
