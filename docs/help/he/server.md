# שרת עצמאי

מריצים את CodeNomad על מכונה בלי אפליקציית שולחן העבודה, כמו שרת ביתי, ומשתמשים בו מדפדפן, מטלפון או מאפליקציית שולחן העבודה. הפרויקטים והסוכנים נשארים באותה מכונה.

## הפעלה או התקנה {#run}

1. [התקינו את השרת](download.md#standalone-server) ובדקו [מה הוא צריך](#prerequisites).
2. עברו לתיקייה שמכילה את הפרויקטים והפעילו אותו:

```sh
codenomad-rs serve --remote-control
```

3. פתחו בטלפון או במחשב את קישור הצימוד שהוא מדפיס.

הפקודה הזו משתמשת ב[שליטה מרחוק](remote-control.md#headless-server): בלי סיסמה, בלי פורט פתוח. הריצו `codenomad-rs --help` כדי לראות את כל האפשרויות. אם `codenomad-rs` לא ב־`PATH` שלכם, הפעילו אותו עם הנתיב המלא.

### שימוש בדפדפן באותה מכונה {#local-browser}

```sh
codenomad-rs serve --generate-token
```

אחר כך [הגדירו סיסמה](security.md#bootstrap) עם האסימון המודפס. בהפעלות הבאות, השמיטו את `--generate-token`, או הגדירו בכל פעם את `CODENOMAD_SERVER_PASSWORD`.

### שימוש ברשת שלכם {#local-network}

בלי `--remote-control`, השרת צריך סיסמה: [שמרו אחת](security.md#bootstrap) או הגדירו `CODENOMAD_SERVER_PASSWORD`. ואז, עם כתובת ה־IP של השרת:

```sh
codenomad-rs serve --host 0.0.0.0 --tlsSANs 192.0.2.10
```

לאחר מכן, [צמדו מכשיר](remote-access.md#headless-local-network).

### לשמור אותו פועל {#keep-running}

סגירת דפדפן משאירה את השרת רץ. סגירת המסוף שלו או Ctrl+C עוצרות אותו, ואת שליטה מרחוק איתו. כדי שירוץ ללא השגחה, השתמשו במנהל השירותים של המערכת, ואל תשאירו סיסמאות ביומנים ובקובצי שירות ציבוריים.

השיחות ממשיכות ב־OpenCode כש־CodeNomad עצור, אבל התכונות שלו מחכות לשובו. ראו [משימות](missions.md) לעבודה מתוזמנת.

## הכנת המארח {#prerequisites}

- OpenCode 2.6.7 ומעלה. ראו [הגדרת OpenCode](opencode.md).
- Git ב־`PATH` של השרת. ב־Windows, ‏Git בתוך WSL לא מספיק.
- התיקייה `public/` לצד התוכנית. הארכיון שהורדתם כולל אותה; אם אתם [בונים מקוד מקור](support.md#build-from-source), שימו אותה שם.

לא צריך Node.js. בלי Git אפשר להשתמש בשיחות רק בתיקייה שפתחתם, ופעולות Git ו־worktree נכשלות. הפעילו מחדש את השרת אחרי שינוי `PATH`.

`--workspace-root` מגביל אילו תיקיות אפשר לפתוח, לא את [מה שסוכנים יכולים לעשות](security.md#host-boundary).

## כתובות ופורטים {#addresses}

בהפעלה השרת מדפיס את Local Connection URL שלו, וכשיש, את Remote Connection URL. השתמשו בהם כפי שהודפסו: כתובת עם `127.0.0.1` או `localhost` עובדת רק בשרת עצמו.

HTTPS משתמש בפורט 9898, ו־HTTP, כשמפעילים אותו, בפורט 9899. אם הפורט תפוס, נבחר פורט פנוי. פורט שקבעתם בעצמכם חייב להיות פנוי; `0` בוחר פורט פנוי.

כדי לפתוח את השרת למכשירים אחרים, ראו [גישה מרוחקת ישירה](remote-access.md).

## תחזוקה ועדכונים {#maintenance}

בשרת שהותקן מהארכיון:

```sh
codenomad-rs upgrade --check
codenomad-rs upgrade
```

`--check` רק בודק, ועובד בזמן שהשרת רץ. עצרו את השרת לפני השדרוג, ואז הפעילו אותו שוב. השדרוג בודק את חתימת ההורדה ומחליף את התוכנית ואת התיקייה `public/` שלה.

להחלפת הקבצים בעצמכם, ראו [עדכונים](updates.md). OpenCode ממשיך לרוץ בגרסה הנוכחית שלו.

### פרטים ומגבלות {#upgrade-details}

- הוסיפו `stable`, `preview` או `alpha` כדי לבחור ערוץ. בלי זה חל `CODENOMAD_UPDATE_FEED`, ואחריו הערוץ של הגרסה המותקנת. `--upgrade` עושה אותו דבר כמו `upgrade`.
- שרת שנבנה מקוד מקור, או preview לא חתום, לא יכול לשדרג את עצמו. שרת ששייך לאפליקציית שולחן העבודה מתעדכן עם האפליקציה.
- [התקנת שירות חתום](../../../packages/server-rs/install/README.md) שומרת גרסאות זו לצד זו: פעלו לפי התהליך שלה, ואף פעם אל תשדרגו או תחליפו במקום את הגרסה הפעילה או את גרסת החזרה.
- כדי להפריד בין שני שרתים, תנו לכל `--config` תיקייה משלו. קבצים באותה תיקייה חולקים מצב, סיסמה ומכשירים מצומדים. נתוני OpenCode משותפים בכל מקרה.

## תיעוד ה־CLI הציבורי {#cli-reference}

לאפליקציית שולחן העבודה, ראו [ארגומנטים להפעלה](desktop.md#desktop-cli).

דגל גובר על משתנה הסביבה שלו. כתבו ערכים כ־`--flag <value>` או `--flag=<value>`; מתגים לא מקבלים ערך.

| דגל או פקודה | סביבה | ברירת מחדל והשפעה |
| --- | --- | --- |
| `-h, --help` | | הדפסת עזרה. |
| `-v, --version` | | הדפסת הגרסה. |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`. כתובת IP או `localhost`. HTTP נשאר ב־`127.0.0.1`. |
| `--https <enabled>` | `CLI_HTTPS` | `true`. חייבים להפעיל HTTPS או HTTP. |
| `--http <enabled>` | `CLI_HTTP` | `false`, או `true` עם `--http-port`. |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898`; `0` בוחר פורט פנוי. |
| `--http-port <number>` | `CLI_HTTP_PORT` | `9899`; מפעיל HTTP אלא אם `--http=false`; `0` בוחר פורט פנוי. |
| `--tls-key <path>` | `CLI_TLS_KEY` | המפתח הפרטי שלכם בפורמט PEM; דורש `--tls-cert`. |
| `--tls-cert <path>` | `CLI_TLS_CERT` | התעודה שלכם בפורמט PEM; דורשת `--tls-key`. |
| `--tls-ca <path>` | `CLI_TLS_CA` | שרשרת PEM אופציונלית. |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | שמות או כתובות IP נוספים לתעודה שנוצרת, מופרדים בפסיקים. |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | התיקייה הנוכחית. השורש לפתיחת פרויקטים. |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`. עיון בכל הדיסק. |
| `--config <path>` | `CLI_CONFIG` | `~/.config/codenomad/config.yaml`. תיקייה או קובץ YAML. |
| `--log-level <level>` | `CLI_LOG_LEVEL` | `trace`, `debug`, `info` (ברירת מחדל), `warn` או `error`. |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | `logs/server.log` בתיקיית התצורה; `stdout` לא כותב קובץ. |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`. סיסמה שמורה שומרת את שם המשתמש שלה. |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | סיסמה להרצה הזו בלבד; גוברת על השמורה. |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`. תווים שאינם אותיות, ספרות, `_` ו־`-` הופכים ל־`_`. |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`. מדפיס אסימון התחברות, תקף פעם אחת למשך 60 שניות. |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`. מפעיל שליטה מרחוק, בלי לדרוש סיסמה. |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`. מסיר את הסיסמה: קראו קודם על [הסיכון](security.md#transport). |
| `--ui-dir <path>` | `CLI_UI_DIR` | `public/` לצד התוכנית (`Contents/Resources/public` ב־`.app` של macOS). |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | לפיתוח: מעביר את הממשק דרך HTTP מקומי (`--https=false --http=true`). |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | מתקבלים, בלי השפעה. |
| `upgrade [stable\|preview\|alpha] [--check]` | `CODENOMAD_UPDATE_FEED` | ראו [עדכונים](#maintenance). |
| `pair [--address <address>] [--config <path>]` | `CLI_CONFIG` | מדפיס קישור צימוד חד־פעמי לשרת הפעיל: דרך שליטה מרחוק, או ישירות עם `--address` או כשהמנהרה כבויה. |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | מדפיס הזמנה למנהרה, תקפה 7 ימים (1 עד 30). |
| `pair --invites` | `CLI_CONFIG` | מציג את ההזמנות. |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | מבטל הזמנה, ועם `--with-devices` גם את המכשיר שלה. |

`--launch` ‏(`CLI_LAUNCH`) לא נתמך ועוצר עם שגיאה.

`CLI_HTTPS` ו־`CLI_HTTP` מופעלים עם `1`, `true`, `yes`, `y` או `on`. `CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` ו־`CODENOMAD_SKIP_AUTH` מופעלים עם `1`, `true`, `yes` או `on`, וכבויים עם `0`, `false`, `no`, `off`, ריק או לא מוגדר. אין חשיבות לרישיות ולרווחים מסביב. כל ערך אחר מכבה את `CLI_HTTPS` או את `CLI_HTTP`; בששת האחרים הוא מונע מהשרת לעלות.

### משתני סביבה נוספים לפריסה {#deployment-environment}

| משתנה | השפעה |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | המאגר שנבדקות בו גרסאות. ברירת מחדל: `NeuralNomadsAI/CodeNomad`. |
| `CODENOMAD_REMOTE_CONTROL_API` | origin בפרוטוקול `http` או `https` של ממסר באירוח עצמי. |
| `CODENOMAD_REMOTE_CONTROL` | `disabled` [מכבה את שליטה מרחוק](remote-control.md#administrator-policy). לא מוגדר או ריק: בלי השפעה. ערכים אחרים מונעים הפעלה. |
| `CODENOMAD_LOCKED_HOST` | [מקבע את כתובת ההאזנה](remote-access.md#administrator-policy). רווחים בלבד מונעים הפעלה. כתובת שאינה `127.0.0.1` מונעת הפעלה עם HTTP בלבד. |
| `CODENOMAD_ALLOWED_ORIGINS` | [כתובות מותרות נוספות](remote-access.md#upgrading). רשומות לא תקינות מונעות הפעלה. |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | תפוגת התחברות בשניות. ברירות מחדל: `86400` בלי שימוש, `604800` בסך הכול. |
| `NODE_EXTRA_CA_CERTS` | רשות אישורים נוספת בפורמט PEM ל־HTTPS של SideCar, שניתנת גם לשירות OpenCode ש־CodeNomad מפעיל. |

## תצורה ובעלות על אחסון {#storage}

הגנו על כל תיקיית התצורה בעזרת ההרשאות של המערכת. הנתיבים האלה בתיקיית הבית של המשתמש שמריץ את השרת; `--config` מזיז אותם.

| נתונים | היכן |
| --- | --- |
| העדפות | `~/.config/codenomad/config.yaml` |
| מצב | `~/.config/codenomad/state.yaml` |
| מופעים פעילים | `~/.config/codenomad/instances/` |
| סיסמה (נשמרת כ־hash) | `auth.json`, לצד קובץ התצורה |
| תעודות ומפתחות פרטיים | `tls/` |
| שליטה מרחוק ומכשירים מצומדים | `remote-control-devices.json` |
| פרויקטים זמניים | `temporary-workspaces.json` ו־`temporary-workspaces/` |
| הרחבות לוח ורשומות הרשאה | `panel-extensions.json` ו־`permission-receipts/` |
| שיחות וחיבורים לספקים | האחסון של OpenCode, לא התיקייה של CodeNomad |
| נתוני שחזור של אפליקציית שולחן העבודה | `%LOCALAPPDATA%\CodeNomad\rune` ב־Windows,‏ `~/Library/Application Support/CodeNomad/rune` ב־macOS,‏ `~/.local/share/CodeNomad/rune` ב־Linux. ראו [שולחן עבודה](desktop.md). |

משתני סביבה לפקודות של הסוכנים מוגדרים ב[הגדרת OpenCode](opencode.md#session-environment).

## אירועים והתחברות מחדש {#events}

אחרי ניתוק, בדקו אם שליחה, מחיקה או מענה כבר בוצעו לפני שתעשו אותם שוב. טיוטות ובקשות ממתינות נשארות. ראו [הרשאות](permissions.md) ו[פתרון בעיות](troubleshooting.md).
