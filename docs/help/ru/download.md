# Скачать CodeNomad

Бесплатное нативное приложение с открытым исходным кодом (MIT) для Windows, macOS, Linux и Android. Настольные сборки включают бэкенд `codenomad-rs` и подключаются к вашей службе OpenCode; сначала проверьте [требования](install.md#requirements).

## Настольные приложения и Android {#desktop}

{{release}}

{{download-button}}

| Платформа | Загрузка | Примечания |
| --- | --- | --- |
| Windows 10 или новее | [Установщик, x64](release:rune-windows-x64) | Пользовательский установщик (`setup.exe`); встроенные предпросмотры используют WebView2. |
| macOS 14 или новее (предпросмотры по профилям) | [Архив, Apple Silicon](release:rune-macos-arm64) · [Архив, Intel](release:rune-macos-x64) | Распаковывает `CodeNomad Rune.app`; встроенные предпросмотры используют WKWebView. |
| Linux (glibc 2.35+ x64 / 2.39+ arm64) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | Требуются драйверы Vulkan/OpenGL и WebKitGTK 4.1 для встроенных предпросмотров. |
| Android 8.0 (API 26) или новее | [Подписанный APK, arm64](release:rune-android-arm64) | Удалённый клиент для работающего хоста CodeNomad; см. [Мобильные устройства и PWA](mobile.md#android-app). |

Настольные релизы включают нативное приложение, бэкенд `codenomad-rs` и браузерный пакет WebAssembly, поддерживают обновления внутри приложения и не требуют Node.js или npm. Нативная автоматизация браузера агентами поддерживается в Windows, macOS и Linux; macOS и Linux используют предпросмотры WebKit с ограничениями плотности пикселей и ввода, зависящими от движка. [Подробности по платформам](install.md#desktop-downloads).

## Автономный Rust-сервер {#standalone-server}

Запускайте CodeNomad без Node.js из нативного архива `codenomad-rs` (с веб-интерфейсом и плагинами в комплекте):

| Платформа | Автономный Rust-сервер (`codenomad-rs`) |
| --- | --- |
| Windows 10 или новее | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | [Архив, Apple Silicon](release:server-macos-arm64) · [Архив, Intel](release:server-macos-x64) |
| Linux | [Архив, x64](release:server-linux-x64) · [Архив, arm64](release:server-linux-arm64) |

Установите одной командой (проверяет SHA-256 по `latest-rune.json`), а затем обновляйте на месте с помощью `codenomad-rs --upgrade`:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## Менеджеры пакетов и отдельный сервер {#package-managers}

В Windows winget устанавливает настольное приложение для Windows:

```sh
winget install NeuralNomadsAI.CodeNomadRune
```

Чтобы запустить CodeNomad как отдельный сервер и использовать его в браузере, запустите `codenomad-rs` на хосте вместе с его пакетом интерфейса WebAssembly `public/`:

```sh
codenomad-rs serve --generate-token
```

Страница [отдельного сервера](server.md#run) описывает первый вход, размещение пакета интерфейса, адреса и аутентификацию; в [требованиях](install.md#requirements) перечислены Git и OpenCode (среда выполнения Node.js на сервере не требуется).

## Установка и первый запуск {#verify-and-install}

Скачивайте только с этой страницы или из [официальных релизов](https://github.com/NeuralNomadsAI/CodeNomad/releases) и никогда не запускайте недоверенный архив только ради обхода предупреждения.

- **Linux**: сделайте AppImage исполняемым (или запустите с `--appimage-extract-and-run`, если FUSE недоступен); см. [Установка в Linux](install.md#linux-install).
- **macOS**: распакуйте `CodeNomad Rune.app`; если macOS блокирует первый запуск, см. [Карантин macOS](troubleshooting.md#macos-quarantine).
- **Android**: установите подписанный APK и выполните сопряжение с хостом; см. [Приложение Android](mobile.md#android-app).
- **Все платформы**: установите Git и совместимый OpenCode CLI, как указано в [требованиях](install.md#requirements), затем [выберите OpenCode при первом запуске](install.md#first-launch). Другие проблемы запуска описаны в разделе [устранения неполадок](troubleshooting.md#desktop-launch).

## Поддержать разработку {#support-development}

На странице [Поддержать CodeNomad](sponsor.md) объясняется, почему спонсорство важно и как оно устроено.

{{funding}}
