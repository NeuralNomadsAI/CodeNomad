# Скачать CodeNomad

Бесплатное ПО с открытым кодом (MIT). Настольное приложение включает `codenomad-rs` и подключается к службе OpenCode; проверьте [требования](install.md#requirements).

## Настольные и мобильные приложения {#desktop}

На компьютере автоматическая кнопка и таблица ниже загружают последний стабильный релиз CodeNomad. На телефоне и планшете автоматическая кнопка открывает [руководство по мобильному доступу](mobile.md). Предварительные и альфа-сборки доступны на [странице релизов](https://github.com/NeuralNomadsAI/CodeNomad/releases).

{{release}}

{{download-button}}

| Платформа | Загрузка | Примечания |
| --- | --- | --- |
| Windows 10 или новее | [Установщик, x64](release:rune-windows-x64) | Пользовательский установщик (`setup.exe`); встроенные предпросмотры используют WebView2. |
| macOS 14 или новее (предпросмотры по профилям) | [Архив, Apple Silicon](release:rune-macos-arm64) · [Архив, Intel](release:rune-macos-x64) | Распаковывает `CodeNomad.app`; встроенные предпросмотры используют WKWebView. |
| Linux (glibc 2.35+ x64 / 2.39+ arm64) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | Требуются драйверы Vulkan/OpenGL и WebKitGTK 4.1 для встроенных предпросмотров. |
| Android 8.0 (API 26) или новее | [Подписанный APK, arm64](release:rune-android-arm64) | Удалённый клиент для работающего хоста CodeNomad; см. [Мобильный доступ](mobile.md#android-app). |
| iPhone и iPad | [Последний релиз](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | Неподписанный `CodeNomad-ios-<version>-unsigned.ipa`; см. [Установка на iPhone и iPad](mobile.md#ios-app). |

Настольные релизы включают нативное приложение, бэкенд `codenomad-rs` и браузерный пакет WebAssembly, поддерживают обновления внутри приложения и не требуют Node.js или npm. Нативная автоматизация браузера агентами поддерживается в Windows, macOS и Linux; macOS и Linux используют предпросмотры WebKit с ограничениями плотности пикселей и ввода, зависящими от движка. В Linux для встроенных предпросмотров нужно окно X11; нативные окна Wayland не поддерживаются. [Подробности по платформам](install.md#desktop-downloads).

## Автономный Rust-сервер {#standalone-server}

Чтобы установить CodeNomad без графического интерфейса, скачайте архив для вашей платформы. В каждом архиве есть `codenomad-rs`, его веб-интерфейс и плагины.

| Платформа | Загрузка |
| --- | --- |
| Windows 10 или новее | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | [Архив, Apple Silicon](release:server-macos-arm64) · [Архив, Intel](release:server-macos-x64) |
| Linux | [Архив, x64](release:server-linux-x64) · [Архив, arm64](release:server-linux-arm64) |

Чтобы установить последний стабильный сервер одной командой (для предварительных выпусков задайте `CODENOMAD_UPDATE_FEED=preview` или передайте вывод в `sh -s -- --channel preview` в macOS и Linux), используйте скрипт ниже. В macOS и Linux в `PATH` должны быть `python3`, `curl` и `tar`. Установщик проверяет SHA-256 архива, если хеш указан в `latest-rune.json`:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## Менеджеры пакетов и отдельный сервер {#package-managers}

В Windows стабильные подписанные выпуски можно установить через WinGet командой `winget install NeuralNomadsAI.CodeNomad` или с помощью [установщика](#desktop) выше.

Чтобы запустить CodeNomad как отдельный сервер и использовать его в браузере, запустите `codenomad-rs` на хосте вместе с его пакетом интерфейса WebAssembly `public/`:

```sh
codenomad-rs serve --generate-token
```

В Windows после установки одной командой откройте терминал заново, чтобы загрузить пользовательский `PATH`. При необходимости вместо `codenomad-rs` используйте в PowerShell `& "$env:LOCALAPPDATA\Programs\CodeNomad Server\codenomad-rs.exe"`. В macOS и Linux символическая ссылка по умолчанию — `~/.local/bin/codenomad-rs`; используйте этот путь, если `~/.local/bin` отсутствует в `PATH`. В macOS и Linux установщик оставляет `PATH` без изменений.

Страница [отдельного сервера](server.md#run) описывает первый вход, размещение пакета интерфейса, адреса и аутентификацию; в [требованиях](install.md#requirements) перечислены Git и OpenCode (среда выполнения Node.js на сервере не требуется).

## Установка и первый запуск {#verify-and-install}

Скачивайте только с этой страницы или из [официальных релизов](https://github.com/NeuralNomadsAI/CodeNomad/releases) и никогда не запускайте недоверенный архив только ради обхода предупреждения.

- **Linux**: сделайте AppImage исполняемым (или запустите с `--appimage-extract-and-run`, если FUSE недоступен); см. [Установка в Linux](install.md#linux-install).
- **macOS**: распакуйте `CodeNomad.app`; если macOS блокирует первый запуск, см. [Карантин macOS](troubleshooting.md#macos-quarantine).
- **Android**: установите APK и выполните сопряжение с хостом. Для предварительных версий с суффиксом `-debug.apk` устанавливайте обновления вручную. См. [Приложение Android](mobile.md#android-app).
- **Хост сервера**: установите Git и совместимую CLI OpenCode согласно [требованиям](install.md#requirements). В настольном приложении [выберите OpenCode при первом запуске](install.md#first-launch).
