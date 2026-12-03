# Скачать CodeNomad

Бесплатное настольное приложение с открытым исходным кодом (MIT) для Windows, macOS и Linux, а также удалённое приложение для Android. Оно подключается к вашей службе OpenCode; сначала проверьте [требования](install.md#requirements).

## Настольные приложения и Android {#desktop}

{{release}}

{{download-button}}

| Платформа | Rune (новое нативное) | Tauri | Electron |
| --- | --- | --- | --- |
| Windows 10 или новее | [Установщик, x64](release:rune-windows-x64) | [Установщик, x64](release:tauri-windows-x64) | [ZIP, x64](release:electron-windows-x64) |
| macOS — Rune и Tauri 14+; Electron 13.5+ | [Архив, Apple Silicon](release:rune-macos-arm64) · [Архив, Intel](release:rune-macos-x64) | [ZIP, Apple Silicon](release:tauri-macos-arm64) · [ZIP, Intel](release:tauri-macos-x64) | [ZIP, Apple Silicon](release:electron-macos-arm64) · [ZIP, Intel](release:electron-macos-x64) |
| Linux (проверено на Ubuntu 24.04) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | [AppImage, x64](release:tauri-linux-x64) | [Пакет Debian, x64](release:electron-linux-x64) |
| Android 8.0 (API 26) или новее | [Подписанный APK, arm64](release:rune-android-arm64) | — | — |

Все три настольные сборки предоставляют одинаковое рабочее пространство и нативную автоматизацию браузера агентами в Windows, macOS и Linux. Rune — новое нативное приложение на Rust (включает бэкенд `codenomad-rs` без среды Node.js, а также сборки Linux arm64 и удалённый Android APK); Rune и Tauri устанавливают обновления внутри приложения, а Electron обновляется загрузкой нового релиза. Rune и Tauri в macOS/Linux используют нативные предпросмотры WebKit с ограничениями плотности пикселей и ввода, зависящими от движка. [Сравните сборки](install.md#desktop-downloads).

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

## Менеджеры пакетов {#package-managers}

В Windows winget устанавливает сборку Rune или сборку Tauri:

```sh
winget install NeuralNomadsAI.CodeNomadRune
winget install NeuralNomadsAI.CodeNomad
```

Чтобы запустить CodeNomad как отдельный сервер и использовать его в браузере, запустите его через npm на хосте с Node.js 24:

```sh
npx @neuralnomads/codenomad --generate-token --launch
```

Страница [отдельного сервера](server.md#run) описывает первый вход, глобальную установку, адреса и аутентификацию; в [требованиях](install.md#requirements) перечислены Node.js, Git и OpenCode.

## Установка и первый запуск {#verify-and-install}

Скачивайте только с этой страницы или из [официальных релизов](https://github.com/NeuralNomadsAI/CodeNomad/releases) и никогда не запускайте недоверенный архив только ради обхода предупреждения.

- **Linux**: сделайте AppImage исполняемым (Rune x64/arm64 или Tauri x64) или установите пакет Debian для Electron; см. [Установка в Linux](install.md#linux-install).
- **macOS**: если macOS блокирует первый запуск, см. [Карантин macOS](troubleshooting.md#macos-quarantine).
- **Android**: установите подписанный APK Rune и выполните сопряжение с работающим хостом CodeNomad; см. [Мобильные устройства и PWA](mobile.md).
- **Все платформы**: установите Git и совместимый OpenCode CLI, как указано в [требованиях](install.md#requirements), затем [выберите OpenCode при первом запуске](install.md#first-launch). Другие проблемы запуска описаны в разделе [устранения неполадок](troubleshooting.md#desktop-launch).

## Поддержать разработку {#support-development}

На странице [Поддержать CodeNomad](sponsor.md) объясняется, почему спонсорство важно и как оно устроено.

{{funding}}
