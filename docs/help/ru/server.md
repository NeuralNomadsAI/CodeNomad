# Автономный сервер

Запустите CodeNomad на машине без настольного приложения, например на домашнем сервере, и пользуйтесь им из браузера, с телефона или из настольного приложения. Проекты и агенты остаются на этой машине.

## Запуск и установка {#run}

1. [Установите сервер](download.md#standalone-server) и проверьте, [что ему нужно](#prerequisites).
2. Перейдите в папку с проектами и запустите:

```sh
codenomad-rs serve --remote-control
```

3. Откройте напечатанную ссылку сопряжения на телефоне или компьютере.

Так используется [Удалённое управление](remote-control.md#headless-server): без пароля и открытого порта. Все параметры показывает `codenomad-rs --help`. Если `codenomad-rs` нет в `PATH`, запускайте его по полному пути.

### Браузер на той же машине {#local-browser}

```sh
codenomad-rs serve --generate-token
```

Затем [задайте пароль](security.md#bootstrap) с помощью напечатанного токена. При следующих запусках опускайте `--generate-token` или каждый раз задавайте `CODENOMAD_SERVER_PASSWORD`.

### Собственная сеть {#local-network}

Без `--remote-control` серверу нужен пароль: [сохраните его](security.md#bootstrap) или задайте `CODENOMAD_SERVER_PASSWORD`. Затем, подставив IP-адрес сервера:

```sh
codenomad-rs serve --host 0.0.0.0 --tlsSANs 192.0.2.10
```

После этого [выполните сопряжение устройства](remote-access.md#headless-local-network).

### Постоянная работа {#keep-running}

Закрытие браузера не останавливает сервер. Закрытие его терминала или Ctrl+C останавливает его, а с ним и Удалённое управление. Чтобы он работал без присмотра, используйте менеджер служб своей системы и не допускайте попадания паролей в журналы и общедоступные файлы служб.

Пока CodeNomad остановлен, разговоры продолжаются в OpenCode, но собственные функции CodeNomad ждут его запуска. О работе по расписанию см. [Миссии](missions.md).

## Подготовка хоста {#prerequisites}

- OpenCode 2.6.7 или новее. См. [Настройка OpenCode](opencode.md).
- Git в `PATH` сервера. В Windows Git внутри WSL недостаточно.
- Папка `public/` рядом с программой. Скачанный архив содержит её; при [сборке из исходников](support.md#build-from-source) положите её туда.

Node.js не нужен. Без Git разговоры доступны только в открытой вами папке, а действия с Git и worktree не выполняются. После изменения `PATH` перезапустите сервер.

`--workspace-root` ограничивает, какие папки можно открыть, но не [что могут агенты](security.md#host-boundary).

## Адреса и порты {#addresses}

При запуске сервер печатает свой Local Connection URL и, если он есть, Remote Connection URL. Используйте их в том виде, в каком напечатаны: адрес с `127.0.0.1` или `localhost` работает только на самом сервере.

HTTPS использует порт 9898, а HTTP, если вы его включите, — порт 9899. Если этот порт занят, берётся свободный. Заданный вами порт должен быть свободен; `0` выбирает свободный.

Чтобы открыть сервер другим устройствам, см. [Прямой удалённый доступ](remote-access.md).

## Обслуживание и обновления {#maintenance}

На сервере, установленном из архива:

```sh
codenomad-rs upgrade --check
codenomad-rs upgrade
```

`--check` только проверяет и работает при запущенном сервере. Перед обновлением остановите сервер, затем запустите снова. Обновление проверяет подпись загрузки и заменяет программу и её папку `public/`.

Чтобы заменить файлы самостоятельно, см. [Обновления](updates.md). OpenCode продолжает работать в текущей версии.

### Подробности и ограничения {#upgrade-details}

- Добавьте `stable`, `preview` или `alpha`, чтобы выбрать канал. Без этого действует `CODENOMAD_UPDATE_FEED`, а затем канал установленной версии. `--upgrade` делает то же, что `upgrade`.
- Сервер, собранный из исходников, или неподписанная предварительная версия не могут обновить себя сами. Сервер, входящий в настольное приложение, обновляется вместе с приложением.
- [Установка в виде подписанной службы](../../../packages/server-rs/install/README.md) хранит релизы рядом: следуйте её порядку и никогда не обновляйте и не заменяйте на месте активный релиз или релиз для отката.
- Чтобы два сервера не пересекались, дайте каждому `--config` собственную папку. Файлы в одной папке означают общее состояние, пароль и сопряжённые устройства. Данные OpenCode общие в любом случае.

## Справочник по командной строке {#cli-reference}

Для настольного приложения см. [Аргументы запуска](desktop.md#desktop-cli).

Флаг перекрывает соответствующую переменную окружения. Значения записываются как `--flag <value>` или `--flag=<value>`; переключатели значения не принимают.

| Флаг или команда | Переменная | По умолчанию и действие |
| --- | --- | --- |
| `-h, --help` | | Показать справку. |
| `-v, --version` | | Показать версию. |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`. IP-адрес или `localhost`. HTTP остаётся на `127.0.0.1`. |
| `--https <enabled>` | `CLI_HTTPS` | `true`. Должен быть включён HTTPS или HTTP. |
| `--http <enabled>` | `CLI_HTTP` | `false` или `true` вместе с `--http-port`. |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898`; `0` выбирает свободный порт. |
| `--http-port <number>` | `CLI_HTTP_PORT` | `9899`; включает HTTP, если не задано `--http=false`; `0` выбирает свободный порт. |
| `--tls-key <path>` | `CLI_TLS_KEY` | Ваш закрытый ключ PEM; требует `--tls-cert`. |
| `--tls-cert <path>` | `CLI_TLS_CERT` | Ваш сертификат PEM; требует `--tls-key`. |
| `--tls-ca <path>` | `CLI_TLS_CA` | Необязательная цепочка PEM. |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | Дополнительные имена или IP для созданного сертификата, через запятую. |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | Текущая папка. Корень для открытия проектов. |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`. Обзор всего диска. |
| `--config <path>` | `CLI_CONFIG` | `~/.config/codenomad/config.yaml`. Папка или файл YAML. |
| `--log-level <level>` | `CLI_LOG_LEVEL` | `trace`, `debug`, `info` (по умолчанию), `warn` или `error`. |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | `logs/server.log` в папке конфигурации; `stdout` не пишет файл. |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`. У сохранённого пароля своё имя пользователя. |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | Пароль только на этот запуск; перекрывает сохранённый. |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`. Символы, кроме букв, цифр, `_` и `-`, заменяются на `_`. |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`. Напечатать токен входа, действующий один раз 60 секунд. |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`. Запустить Удалённое управление без требования пароля. |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`. Убирает пароль: сначала прочитайте [о риске](security.md#transport). |
| `--ui-dir <path>` | `CLI_UI_DIR` | `public/` рядом с программой (`Contents/Resources/public` в `.app` для macOS). |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | Для разработки: проксировать интерфейс по локальному HTTP (`--https=false --http=true`). |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | Принимаются, но ни на что не влияют. |
| `upgrade [stable\|preview\|alpha] [--check]` | `CODENOMAD_UPDATE_FEED` | См. [обновления](#maintenance). |
| `pair [--address <address>] [--config <path>]` | `CLI_CONFIG` | Напечатать одноразовую ссылку сопряжения для работающего сервера: через Удалённое управление или напрямую с `--address` либо при выключенном туннеле. |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | Напечатать приглашение через туннель, действующее 7 дней (от 1 до 30). |
| `pair --invites` | `CLI_CONFIG` | Перечислить приглашения. |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | Отозвать приглашение, а с `--with-devices` — и его устройство. |

`--launch` (`CLI_LAUNCH`) не поддерживается и завершает работу с ошибкой.

`CLI_HTTPS` и `CLI_HTTP` включаются значениями `1`, `true`, `yes`, `y` или `on`. `CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` и `CODENOMAD_SKIP_AUTH` включаются значениями `1`, `true`, `yes` или `on`, выключаются значениями `0`, `false`, `no`, `off`, пустым или незаданным. Регистр и пробелы по краям игнорируются. Любое другое значение выключает `CLI_HTTPS` или `CLI_HTTP`, а для остальных шести не даёт серверу запуститься.

### Дополнительные переменные развёртывания {#deployment-environment}

| Переменная | Действие |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | Репозиторий, где проверяются релизы. По умолчанию: `NeuralNomadsAI/CodeNomad`. |
| `CODENOMAD_REMOTE_CONTROL_API` | Адрес (`http` или `https` origin) собственного ретранслятора. |
| `CODENOMAD_REMOTE_CONTROL` | `disabled` [выключает Удалённое управление](remote-control.md#administrator-policy). Не задано или пусто: без эффекта. Другие значения останавливают запуск. |
| `CODENOMAD_LOCKED_HOST` | [Фиксирует адрес прослушивания](remote-access.md#administrator-policy). Значение из одних пробелов останавливает запуск. Адрес, отличный от `127.0.0.1`, не позволяет запуск только по HTTP. |
| `CODENOMAD_ALLOWED_ORIGINS` | [Дополнительные разрешённые адреса](remote-access.md#upgrading). Неверные записи останавливают запуск. |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | Срок действия входа в секундах. По умолчанию: `86400` без использования, `604800` всего. |
| `NODE_EXTRA_CA_CERTS` | Дополнительный центр сертификации PEM для HTTPS SideCar, также передаётся службе OpenCode, которую запускает CodeNomad. |

## Где хранятся конфигурация и данные {#storage}

Защитите всю папку конфигурации правами доступа своей системы. Эти пути находятся в домашней папке пользователя, под которым работает сервер; `--config` переносит их.

| Данные | Где |
| --- | --- |
| Настройки | `~/.config/codenomad/config.yaml` |
| Состояние | `~/.config/codenomad/state.yaml` |
| Запущенные экземпляры | `~/.config/codenomad/instances/` |
| Пароль (хранится как хеш) | `auth.json` рядом с файлом конфигурации |
| Сертификаты и закрытые ключи | `tls/` |
| Удалённое управление и сопряжённые устройства | `remote-control-devices.json` |
| Временные проекты | `temporary-workspaces.json` и `temporary-workspaces/` |
| Расширения панели и записи о разрешениях | `panel-extensions.json` и `permission-receipts/` |
| Разговоры и подключения провайдеров | Собственное хранилище OpenCode, не папка CodeNomad |
| Данные восстановления настольного приложения | `%LOCALAPPDATA%\CodeNomad\rune` в Windows, `~/Library/Application Support/CodeNomad/rune` в macOS, `~/.local/share/CodeNomad/rune` в Linux. См. [Настольное приложение](desktop.md). |

Переменные окружения для команд агентов задаются в разделе [Настройка OpenCode](opencode.md#session-environment).

## События и переподключения {#events}

После обрыва связи проверьте, выполнилась ли отправка, удаление или ответ, прежде чем повторять. Черновики и ожидающие запросы сохраняются. См. [Разрешения](permissions.md) и [Устранение неполадок](troubleshooting.md).
