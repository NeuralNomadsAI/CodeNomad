# שרת עצמאי

הריצו את `codenomad-rs` במקום שבו נמצאים הפרויקטים והכלים, ואז התחברו מסביבת עבודה בדפדפן ב־WebAssembly, מיישום Android או מלקוח שולחן עבודה.

גישה מדפדפן וממכשיר נייד אינה מעבירה את ההרצה מהמארח.

## הכנת המארח {#prerequisites}

1. בנו או השיגו את קובץ ההרצה `codenomad-rs` יחד עם תיקיית `public/` של חבילת הממשק ב־WebAssembly (ראו [בנייה מקוד מקור](support.md#build-from-source)). אין צורך בסביבת ריצה של Node.js במארח כדי להריץ את `codenomad-rs`.
2. הוסיפו Git ל־**PATH של תהליך שרת הקצה**. Git בתוך WSL בלבד אינו מספיק לשרת קצה ב־Windows.
3. התקינו או בחרו OpenCode: המינימום הנדרש הוא **2.4.2** (**2.4.5** מומלצת). ראו [הגדרת OpenCode](opencode.md).
4. בחרו את התיקייה שממנה תפעילו את השרת, או העבירו `--workspace-root` במפורש.

ללא Git, שיחות נשארות זמינות רק בתיקייה הפיזית שנפתחה במפורש; פעולות Git ו־worktree נכשלות. התקינו Git והפעילו מחדש את שרת הקצה לאחר שינוי PATH. שורש סביבת עבודה מגביל פתיחה/עיון, לא הרצת סוכן: ראו [אבטחה](security.md).

## הרצה או התקנה {#run}

להפעלת שרת ללא צג עם מכשירים מצומדים, ראו [שליטה מרחוק](remote-control.md#headless-server).

הפעילו את `codenomad-rs` בחזית עם אסימון אתחול מקומי לשימוש חד־פעמי במקום להכניס סיסמה להיסטוריית המעטפת:

```sh
codenomad-rs serve --generate-token
```

כברירת מחדל, `codenomad-rs` מגיש את חבילת הממשק ב־WebAssembly מתוך `public/` לצד קובץ ההרצה (או `Contents/Resources/public` בתוך חבילת `.app` ב־macOS). העבירו `--ui-dir <path>` כדי להצביע על תיקיית חבילת ממשק אחרת.

1. פתחו בדפדפן במארח את **Local Connection URL** המודפס. השלימו [אתחול מקומי](security.md) באמצעות `CODENOMAD_BOOTSTRAP_TOKEN` המודפס, ואז שמרו סיסמת שרת קבועה.
2. בהפעלות הבאות השמיטו `--generate-token`; לחלופין, ספקו `CODENOMAD_SERVER_PASSWORD` בכל הפעלה.
3. השתמשו ב־`codenomad-rs --help` לעיון באפשרויות של קובץ ההרצה המותקן.

`codenomad-rs` פועל בחזית. סגירת המסוף או שליחת Ctrl+C עוצרות את שרת הקצה הזה ואת חיבור השליטה מרחוק שלו. לזמינות ללא השגחה, הריצו אותה פקודה במנהל תהליכים/שירותים של מערכת ההפעלה עם תצורה, תיקיית עבודה, סביבה ומדיניות הפעלה מחדש מפורשות. אל תכניסו סודות ליומני שירות או לקובץ יחידת שירות ציבורי.

סגירת דפדפן אינה עוצרת שרת קצה עצמאי הפועל בנפרד. סגירת לשונית פרויקט מסירה את חיבור CodeNomad של אותו פרויקט, אך הסשנים ממשיכים ב־OpenCode; פתחו את הפרויקט מחדש כדי למצוא אותם שוב. סגירת חלון שלם, יציאה או טעינה מחדש משמרות את חיבורי הפרויקטים לשחזור. גם כיבוי שרת הקצה משאיר את שירות OpenCode פועל. תכונות התלויות בשרת הקצה אינן זמינות עד חזרת CodeNomad; ראו [משימות](missions.md) למשך החיים הנפרד של תזמון מקורי.

## כתובות ויציאות {#addresses}

בהפעלה מודפסים **Local Connection URL** ו־**Remote Connection URL**. השתמשו בסכמה וביציאה המודפסות, לא בכתובת מנוחשת. כתובת loopback (`127.0.0.1` / `localhost`) נגישה רק באותו מחשב; כתובת LAN מודפסת עדיין דורשת ניתוב וגישה דרך חומת האש.

HTTPS מעדיף את יציאה **9898** ו־HTTP את **9899**. ללא דריסת יציאה, אם היציאה המועדפת תפוסה נבחרת יציאה שמערכת ההפעלה מקצה. יציאה מפורשת שאינה אפס אינה עוברת לחלופה; `0` מבקש יציאה בהקצאת מערכת ההפעלה. יציאות מקבלות מספרים שלמים מ־0 עד 65535.

ראו [גישה ישירה מרחוק](remote-access.md) לגבי האזנה, תעודות וצימוד מכשיר אחר. לגישה בלי לפתוח יציאה לחיבורים נכנסים, השתמשו ב[שליטה מרחוק](remote-control.md).

## מדריך CLI ציבורי {#cli-reference}

מפעילים את יישום שולחן העבודה (`codenomad-rune`)? ראו [ארגומנטים להפעלת יישום שולחני](desktop.md#desktop-cli) עבור `--new-window`, פרופילי שולחן עבודה ודוגמאות להפעלה. הטבלה הבאה מתייחסת לקובץ ההרצה העצמאי של השרת `codenomad-rs`.

דגלים גוברים על משתני הסביבה המקבילים. דגלים המקבלים ערך מקבלים `--flag <value>` או `--flag=<value>`; מתגים אינם מקבלים ערך. ערכי HTTPS/HTTP מזהים `1`,‏ `true`,‏ `yes`,‏ `y` ו־`on` כמופעלים, ללא תלות ברישיות; השתמשו ב־`true`/`false` מפורשים לבהירות.

**משתני סביבה בוליאניים מחמירים** (`CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` ו־`CODENOMAD_SKIP_AUTH`) מפעילים את המתגים שלהם עם `1`,‏ `true`,‏ `yes` או `on`, ללא תלות ברישיות ובהתעלמות מרווחים בתחילת הערך ובסופו. `0`,‏ `false`,‏ `no`,‏ `off`, ערכים ריקים או המכילים רק רווחים ומשתנים שאינם מוגדרים משאירים את המתגים כבויים. כל ערך אחר מונע את הפעלת השרת, גם עם דגל ה־CLI המתאים. דגל CLI מפעיל את המתג גם מול ערך כיבוי תקין; אחרת חלות ברירות המחדל `false` שלהלן.

| דגל או פקודה | סביבה | ברירת מחדל והשפעה |
| --- | --- | --- |
| `-h, --help` | — | הדפסת עזרה ויציאה. |
| `-v, --version` | — | הדפסת גרסת השרת ויציאה. |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`; `localhost` מנורמל ל־loopback של IPv4. חייב להיות כתובת IP; מזהי אזור IPv6 נדחים. HTTP מאזין תמיד ל־`127.0.0.1` בלבד. |
| `--https <enabled>` | `CLI_HTTPS` | `true`; מאזין HTTPS. |
| `--http <enabled>` | `CLI_HTTP` | `false`; מאזין HTTP ל־loopback (`127.0.0.1` בלבד). חייב להיות לפחות מאזין פעיל אחד. |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898` מועדפת; `0` אוטומטית. |
| `--http-port <number>` | `CLI_HTTP_PORT` | `9899` מועדפת; `0` אוטומטית. |
| `--tls-key <path>` | `CLI_TLS_KEY` | לא מוגדר; מפתח PEM פרטי, דורש `--tls-cert`. |
| `--tls-cert <path>` | `CLI_TLS_CERT` | לא מוגדר; תעודת PEM, דורשת `--tls-key`. |
| `--tls-ca <path>` | `CLI_TLS_CA` | לא מוגדר; שרשרת CA ב־PEM אופציונלית לתעודות שסופקו. |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | לא מוגדר; שמות DNS/כתובות IP נוספים, מופרדים בפסיקים, לתעודות שנוצרות. |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | תיקיית העבודה של התהליך; תיקייה מקומית מוחלטת המשמשת כשורש לפתיחת סביבות עבודה. |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`; מאפשר עיון בכל מערכת הקבצים. אינו הגדרת ארגז חול לסוכן. |
| `--config <path>` | `CLI_CONFIG` | ברירת מחדל פעילה פתורה: `~/.config/codenomad/config.yaml`. מקבל תיקייה או קובץ YAML למיקום מפורש. |
| `--log-level <level>` | `CLI_LOG_LEVEL` | מתקבל לצורך תאימות CLI (`trace`,‏ `debug`,‏ `info`,‏ `warn`,‏ `error`). |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | מתקבל לצורך תאימות CLI. |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`; שם משתמש לאימות בזמן ריצה. קובץ אימות שמור שומר את שם המשתמש שלו כשאין סיסמת זמן ריצה שדורסת אותו. |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | לא מוגדר; סיסמה לזמן ריצה בלבד, גוברת על קובץ האימות המנוהל. |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`; תווים שאינם אותיות, ספרות, `_` ו־`-` הופכים ל־`_`. |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`; מדפיס אסימון אתחול מקומי לשימוש יחיד, ל־60 שניות. |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`; מפעיל שליטה מרחוק ללא צורך בסיסמה. מציג קישור צימוד חד־פעמי וקוד QR כאשר הפלט הסטנדרטי מחובר למסוף. |
| `pair [--config <path>]` | `CLI_CONFIG` | מציג קישור צימוד חדש לשליטה מרחוק וקוד QR. הריצו את הפקודה במסוף במארח שבו השרת פועל, באותו חשבון משתמש ועם אותה תצורה כמו `serve`. |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | מציג במסוף קישור להזמנה חד־פעמית וקוד QR. ברירת מחדל: 7 ימים; טווח: 1–30. |
| `pair --invites` | `CLI_CONFIG` | מציג את שמות ההזמנות, תאריכי היצירה והתפוגה, מצב השימוש והשימוש האחרון. |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | מבטל הזמנה. הוסיפו `--with-devices` כדי לבטל גם את הגישה של המכשיר שצומד באמצעותה. |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`; מדלג על כניסה בלולאה המקומית. HTTPS ישיר ושליטה מרחוק דורשים צימוד. ראו [אבטחה](security.md). |
| `--ui-dir <path>` | `CLI_UI_DIR` | `public/` לצד קובץ ההרצה (או `Contents/Resources/public` בחבילת `.app` ב־macOS); דריסה מפורשת מגישה את חבילת הממשק הזו ב־WebAssembly. |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | לא מוגדר; מתווך ממשק דרך מאזין ה־HTTP המקומי. לפיתוח, השתמשו ב־`--https=false --http=true`; מאזין HTTPS אינו מתווך את ממשק הפיתוח. |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | מתקבלים לצורך תאימות CLI; `codenomad-rs` מגיש ישירות את הממשק המצורף שלו או את `--ui-dir`. |

`--launch` (`CLI_LAUNCH`) אינו נתמך על ידי `codenomad-rs` ויוצא עם שגיאה אם מעבירים אותו. השתמשו ב־`--upgrade [stable|preview|alpha]` (או `codenomad-rs upgrade [stable|preview|alpha] [--check]`) כדי לעדכן התקנה עצמאית של `codenomad-rs` במקום מתוך `latest-rune.json` חתום.

### משתני פריסה נוספים {#deployment-environment}

| משתנה | ברירת מחדל והיקף |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | `NeuralNomadsAI/CodeNomad`; המאגר שנשאל לגבי הצעות גרסאות. |
| `CODENOMAD_REMOTE_CONTROL_API` | לא מוגדר: API של OpenTunnel המתארח בשירות. הגדירו מקור `http`/`https` לפריסת ממסר באירוח עצמי. |
| `CODENOMAD_REMOTE_CONTROL` | לא מוגדר: משתמשים יכולים להפעיל שליטה מרחוק. `disabled`: כובתה על ידי מנהל מערכת ([מדיניות](remote-control.md#administrator-policy)); ללא הגדרה או ריק: אין מדיניות, כל ערך אחר (כולל רווחים) מונע הפעלה. |
| `CODENOMAD_LOCKED_HOST` | לא מוגדר או ריק: `--host` חל; רווחים בלבד מונעים הפעלה. כתובת IP: השרת מאזין בה, ללא קשר ל־`--host`, ל־`CLI_HOST` או למתג ההאזנה ([מדיניות](remote-access.md#administrator-policy)). |
| `CODENOMAD_ALLOWED_ORIGINS` | מקורות HTTP(S) מדויקים המופרדים בפסיקים; ערכים שגויים מונעים הפעלה. רק ערכי HTTPS מתאימים מוסיפים כתובות לצימוד. ראו [מקורות מורשים](remote-access.md#upgrading). |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | מספרים שלמים חיוביים בשניות לתפוגת סשן ישיר (ברירת מחדל: `86400` בחוסר פעילות, `604800` מוחלט). |
| `NODE_EXTRA_CA_CERTS` | קובץ CA נוסף אופציונלי ב־PEM הנטען לאימות HTTPS מול שרתי יעד של SideCar ומועבר כשמפעילים דמון OpenCode חסר. אינו משנה דמון שכבר פועל. |

## בעלות על תצורה ואחסון {#storage}

נתיבי ברירת המחדל להלן משתמשים בתיקיית הבית של משתמש שרת הקצה. תיקיית `--config` מפורשת משנה את בסיס התצורה; שם קובץ YAML בוחר אותו עם מצב/אחסון לצדו. השתמשו בזהות תצורה מכוונת אחת לפריסה והגנו על כל התיקייה בהרשאות מערכת ההפעלה.

| בעלים/נתונים | מיקום ברירת מחדל או כלל |
| --- | --- |
| העדפות CodeNomad קבועות | `~/.config/codenomad/config.yaml` |
| מצב CodeNomad משתנה | `~/.config/codenomad/state.yaml` |
| מטא־נתוני מופעי CodeNomad | `~/.config/codenomad/instances/` |
| גיבוב סיסמה | `auth.json` לצד תצורת YAML הפעילה; מנוהל בידי היישום. |
| תעודות TLS ומפתחות פרטיים שנוצרו | `tls/` תחת בסיס התצורה. |
| נתיב שליטה מרחוק, בחירת הפעלה וגיבובי מכשירים | `remote-control-devices.json` תחת בסיס התצורה. |
| מרשם ותיקיות של סביבות עבודה זמניות | `temporary-workspaces.json` ו־`temporary-workspaces/` תחת אותו בסיס. |
| הרחבות לוח מותקנות וקבלות הרשאה | `panel-extensions/` ו־`permission-receipts/` תחת אותו בסיס. |
| שיחות OpenCode, הודעות, רישום שירות וחיבורי ספקים | האחסון הגלובלי של OpenCode עצמו במארח ההרצה, לא תיקיית מופע CodeNomad. |
| מצב שחזור שולחן עבודה | `<localData>/CodeNomad/rune/` (`%LOCALAPPDATA%\CodeNomad\rune` ב־Windows,‏ `~/Library/Application Support/CodeNomad/rune` ב־macOS,‏ `~/.local/share/CodeNomad/rune` ב־Linux); ראו [שולחן עבודה](desktop.md) להיקף פרופיל/חלון. |

סביבת ההפעלה משפיעה רק על דמון שזה עתה הופעל. בנפרד, סביבת הסשן המלאה המוגדרת מוחלת לפני כל קלט, פקודה מותאמת או בקשת מעטפת של סשן, לא כשמציגים או עורכים העדפות בלבד. ראו [הגדרת OpenCode](opencode.md).

## אירועים וחיבורים מחדש {#events}

חיבור מחדש אינו היתר לחזור על שליחה, מחיקה, תשובה או שינוי אחר שתשובתו אבדה. בדקו תחילה את המצב שנוצר. בקשות ממתינות ידועות וטיוטות נשמרות כשההתאוששות חלקית; ראו [אישורים](permissions.md) ו־[פתרון בעיות](troubleshooting.md).

## תחזוקה ועדכונים {#maintenance}

השתמשו בנתיב `--config` נפרד במכוון אם דרושות הגדרות CodeNomad מבודדות; הרצת קובץ בינארי אחר אינה מבודדת אחסון OpenCode משותף. **הגדרות → מידע → עדכונים → ערוץ עדכונים** שולט בגרסאות המוצעות, לא בזהות נתוני שרת הקצה או בקובץ הבינארי המותקן.

לעדכון פריסת `codenomad-rs` עצמאית, עצרו את התהליך הפועל, החליפו את קובץ ההרצה `codenomad-rs` ואת תיקיית `public/` של חבילת הממשק ב־WebAssembly (או בנו מחדש מקוד מקור), והפעילו מחדש עם התצורה והדגלים הרצויים. עדכון `codenomad-rs` אינו מפעיל מחדש ואינו מעדכן את שירות OpenCode המשותף.

ראו [עדכונים](updates.md) לתחזוקת שולחן העבודה ו־Android,‏ [בנייה מקוד מקור](support.md#build-from-source) לפקודות בנייה מקוד מקור, ו־[ספקים](providers.md) לשימוש בתוכניות ספקים.
