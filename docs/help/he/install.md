# התקנת CodeNomad

התקינו את האפליקציה, ודאו ש־OpenCode מוכן ופתחו את התיקייה הראשונה. את הקובץ למערכת שלכם מורידים מ[דף ההורדה](download.md).

**רוצים רק את השרת ואת ממשק הווב שלו?** עברו ישר אל [שרת עצמאי](server.md).

## התקנת האפליקציה {#desktop-downloads}

| המערכת שלכם | מה לעשות |
| --- | --- |
| Windows | הריצו את תוכנית ההתקנה. |
| macOS | חלצו את הארכיון ופתחו את `CodeNomad.app`. אם macOS חוסמת אותו, ראו [בעיות בהפעלת אפליקציית שולחן העבודה](troubleshooting.md#desktop-launch). |
| Linux | [הפכו את ה־AppImage לקובץ הפעלה](#linux-install) והריצו אותו. |
| Android | [התקינו את ה־APK](mobile.md#android-app) וצמדו אותו למחשב שמריץ CodeNomad. |
| iPhone,‏ iPad | נדרש iOS 16 ומעלה. [התקינו את האפליקציה ידנית](mobile.md#ios-app) וצמדו אותה באותה דרך. |

ב־Windows, ב־macOS וב־Linux האפליקציה כוללת את שרת CodeNomad שלה ולא צריכה Node.js או npm. את OpenCode ואת Git מתקינים בנפרד. [תצוגות מקדימות של אתרים ופעולות דפדפן של סוכנים](browser-sidecars.md#signins-automation) שונות ממערכת למערכת.

## התקנה ב־Linux {#linux-install}

בתיקיית ההורדה, עם המעבד (`x64` או `arm64`) והגרסה האמיתיים:

```sh
chmod +x CodeNomad-linux-x64-<version>.AppImage
./CodeNomad-linux-x64-<version>.AppImage
```

בלי FUSE, הריצו כך:

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

לשגיאות תצוגה או FUSE, ראו [גרפיקה ו־FUSE ב־Linux](troubleshooting.md#linux-graphics).

## הפעלה ראשונה {#first-launch}

1. **בדקו את OpenCode.** פתחו **הגדרות** ← **OpenCode**. אם OpenCode חסר, בחרו **התקנה והפעלה של OpenCode**. אם הגרסה שלכם ישנה מ־2.6.7, השתמשו בעדכון או בהחלפה שמוצעים שם.
2. **התקינו את Git** אם אין לכם (ראו [מה צריך](#requirements)).
3. **חברו ספק מודלים** ב**הגדרות** ← **ספקים**: ראו [חיבור ספק](providers.md#connect).
4. **פתחו תיקייה.** בלשונית הריקה, תחת **עיון**, בחרו **המחשב הזה**, בחרו את תיקיית הפרויקט ובחרו **פתיחה**.

לאחר מכן בחרו **סשן חדש** כדי להתחיל [שיחה](conversations.md).

אם תיקייה לא נפתחת כי OpenCode ישן מדי, בחרו **פתח הגדרות OpenCode**, עדכנו, ואז **ניסיון חוזר**. כדי לבחור התקנה מסוימת או להפעיל מחדש את שירות OpenCode, ראו [הגדרת OpenCode](opencode.md).

## מה צריך {#requirements}

- **OpenCode 2.6.7 ומעלה**, במחשב שבו נמצאות התיקיות שלכם. גם [גרסאות](opencode.md#versions) חדשות יותר עובדות.
- **Git**, באותו מחשב ובתוך ה־`PATH` שלו, ל־worktrees, לשינויים ולקומיטים. CodeNomad לא כולל אותו. בלעדיו עדיין אפשר [לדבר עם סוכנים](projects.md#initialize-git).

להתקנת Git ב־Windows, השתמשו ב־[Git for Windows](https://gitforwindows.org/) ואפשרו להשתמש בו משורת הפקודה ומתוכנות אחרות. עותק שמותקן רק בתוך WSL לא נחשב. ב־macOS וב־Linux, פעלו לפי [ההוראות של Git](https://git-scm.com/downloads).

ב־Windows, אחרי התקנת Git או שינוי `PATH`, בחרו **הגדרות** ← **מידע** ← **פתרון בעיות** ← **הפעל שרת מחדש**. ב־macOS וב־Linux, ‏Git שהותקן בתיקייה שכבר נמצאת ב־`PATH` לא דורש הפעלה מחדש; אחרי שינוי `PATH`, בחרו שם **עצור שרת**, צאו מהחשבון במחשב, היכנסו שוב ופתחו את CodeNomad.

כדי לקמפל את CodeNomad בעצמכם, ראו [בנייה מקוד מקור](support.md#build-from-source).

## שימוש בדפדפן במקום {#browser-install}

בשרת בלי אפליקציית שולחן העבודה, הריצו את [השרת העצמאי](server.md), עם OpenCode ו־Git באותה מכונה. כדי להגיע ממכשיר אחר למחשב שמריץ CodeNomad, השתמשו ב[שליטה מרחוק](remote-control.md) או ב[גישה ישירה](remote-access.md).

## שדרוג מ־CodeNomad 1.x {#upgrade-v1}

CodeNomad 2 קולט את הלשוניות וההגדרות של שולחן העבודה בלי למחוק את הנתונים שלכם. ב־Windows תוכנית ההתקנה סוגרת גרסת 1.x שרצה, ואז מחליפה אותה ואת קיצורי הדרך שלה: שמרו קודם את העבודה. תיקיית 1.x ניידת מחקו בעצמכם, אחרי ש־CodeNomad 2 עובד.

אם אתם מגיעים מגרסה 2.0.x, קראו [עדכון מ־CodeNomad 2.0.x](updates.md#from-2-0).
