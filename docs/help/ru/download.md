# Скачать CodeNomad

Бесплатное ПО с открытым кодом (MIT). Настольное приложение включает `codenomad-rs` и подключается к службе OpenCode; проверьте [требования](install.md#requirements).

## Настольные и мобильные приложения {#desktop}

Руководство относится к CodeNomad 2.0. На [странице релизов](https://github.com/NeuralNomadsAI/CodeNomad/releases) найдите новейший предварительный выпуск 2.0 и выберите файл из столбца предварительных выпусков. В именах файлов ниже `<version>` — выбранный тег релиза без начальной `v`. На компьютере автоматическая кнопка и столбец стабильных выпусков ведут к последнему стабильному релизу. На телефоне и планшете автоматическая кнопка открывает [руководство по мобильному доступу](mobile.md).

{{release}}

{{download-button}}

| Платформа | Файл предварительной версии 2.0 | Стабильная версия | Примечания |
| --- | --- | --- | --- |
| Windows 10 или новее | `CodeNomad-Rune-windows-x64-<version>-setup.exe` | [Установщик, x64](release:rune-windows-x64) | Пользовательский установщик (`setup.exe`); встроенные предпросмотры используют WebView2. |
| macOS 14 или новее (предпросмотры по профилям) | `CodeNomad-Rune-macos-<arch>-<version>.app.tar.gz` (`arm64` / `x64`) | [Архив, Apple Silicon](release:rune-macos-arm64) · [Архив, Intel](release:rune-macos-x64) | Распаковывает `CodeNomad Rune.app`; встроенные предпросмотры используют WKWebView. |
| Linux (glibc 2.35+ x64 / 2.39+ arm64) | `CodeNomad-Rune-linux-<arch>-<version>.AppImage` (`x64` / `arm64`) | [AppImage, x64](release:rune-linux-x64) · [AppImage, arm64](release:rune-linux-arm64) | Требуются драйверы Vulkan/OpenGL и WebKitGTK 4.1 для встроенных предпросмотров. |
| Android 8.0 (API 26) или новее | `CodeNomad-Rune-android-arm64-<version>.apk` | [Подписанный APK, arm64](release:rune-android-arm64) | Удалённый клиент для работающего хоста CodeNomad; см. [Мобильный доступ](mobile.md#android-app). |
| iPhone и iPad | `CodeNomad-Rune-ios-<version>-unsigned.ipa` | [Стабильная версия](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | См. [Установка на iPhone и iPad](mobile.md#ios-app). |

Настольные релизы включают нативное приложение, бэкенд `codenomad-rs` и браузерный пакет WebAssembly, поддерживают обновления внутри приложения и не требуют Node.js или npm. Нативная автоматизация браузера агентами поддерживается в Windows, macOS и Linux; macOS и Linux используют предпросмотры WebKit с ограничениями плотности пикселей и ввода, зависящими от движка. В Linux для встроенных предпросмотров нужно окно X11; нативные окна Wayland не поддерживаются. [Подробности по платформам](install.md#desktop-downloads).

## Автономный Rust-сервер {#standalone-server}

Чтобы установить CodeNomad 2.0 без графического интерфейса, найдите новейший предварительный выпуск 2.0 на [странице релизов](https://github.com/NeuralNomadsAI/CodeNomad/releases) и выберите подходящий архив. В каждом архиве есть `codenomad-rs`, его веб-интерфейс и плагины.

| Платформа | Файл предварительной версии 2.0 | Стабильная версия |
| --- | --- | --- |
| Windows 10 или новее | `CodeNomad-Server-windows-x64-<version>.zip` | [ZIP, x64](release:server-windows-x64) |
| macOS 14+ | `CodeNomad-Server-macos-<arch>-<version>.tar.gz` (`arm64` / `x64`) | [Архив, Apple Silicon](release:server-macos-arm64) · [Архив, Intel](release:server-macos-x64) |
| Linux | `CodeNomad-Server-linux-<arch>-<version>.tar.gz` (`x64` / `arm64`) | [Архив, x64](release:server-linux-x64) · [Архив, arm64](release:server-linux-arm64) |

Для установки одной командой явно выберите канал предварительных выпусков. Он следует за новейшим подходящим релизом; для конкретной версии используйте её архив. В macOS и Linux в `PATH` должны быть `python3`, `curl` и `tar`. Установщик проверяет SHA-256 архива, если хеш указан в `latest-rune.json`:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh -s -- --channel preview

# Windows (PowerShell)
& ([scriptblock]::Create((irm 'https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1'))) -Channel preview
```

## Менеджеры пакетов и отдельный сервер {#package-managers}

В WinGet доступна CodeNomad 1.x под именем `NeuralNomadsAI.CodeNomad`. Для CodeNomad 2.0 в Windows используйте [установщик предварительной версии](#desktop) выше.

Чтобы запустить CodeNomad как отдельный сервер и использовать его в браузере, запустите `codenomad-rs` на хосте вместе с его пакетом интерфейса WebAssembly `public/`:

```sh
codenomad-rs serve --generate-token
```

В Windows после установки одной командой откройте терминал заново, чтобы загрузить пользовательский `PATH`. При необходимости вместо `codenomad-rs` используйте в PowerShell `& "$env:LOCALAPPDATA\Programs\CodeNomad Server\codenomad-rs.exe"`. В macOS и Linux символическая ссылка по умолчанию — `~/.local/bin/codenomad-rs`; используйте этот путь, если `~/.local/bin` отсутствует в `PATH`. В macOS и Linux установщик оставляет `PATH` без изменений.

Страница [отдельного сервера](server.md#run) описывает первый вход, размещение пакета интерфейса, адреса и аутентификацию; в [требованиях](install.md#requirements) перечислены Git и OpenCode (среда выполнения Node.js на сервере не требуется).

## Установка и первый запуск {#verify-and-install}

Скачивайте только с этой страницы или из [официальных релизов](https://github.com/NeuralNomadsAI/CodeNomad/releases) и никогда не запускайте недоверенный архив только ради обхода предупреждения.

- **Linux**: сделайте AppImage исполняемым (или запустите с `--appimage-extract-and-run`, если FUSE недоступен); см. [Установка в Linux](install.md#linux-install).
- **macOS**: распакуйте `CodeNomad Rune.app`; если macOS блокирует первый запуск, см. [Карантин macOS](troubleshooting.md#macos-quarantine).
- **Android**: установите подписанный APK и выполните сопряжение с хостом; см. [Приложение Android](mobile.md#android-app).
- **Хост сервера**: установите Git и совместимую CLI OpenCode согласно [требованиям](install.md#requirements). В настольном приложении [выберите OpenCode при первом запуске](install.md#first-launch).

## Поддержать разработку {#support-development}

На странице [Поддержать CodeNomad](sponsor.md) объясняется, почему спонсорство важно и как оно устроено.

{{funding}}
