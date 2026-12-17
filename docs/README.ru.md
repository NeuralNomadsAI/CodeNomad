# CodeNomad

[English](../README.md) · [Français](README.fr.md) · [Deutsch](README.de.md) · [Español](README.es.md) · **Русский** · [日本語](README.ja.md) · [简体中文](README.zh-CN.md) · [עברית](README.he.md) · [Türkçe](README.tr.md) · [नेपाली](README.ne.md)

## Нативный Rust-клиент OpenCode для разработчиков

**CodeNomad 2.0**: нативное рабочее пространство на **Rust** для OpenCode на компьютере, в браузере и на телефоне, объединяющее GPU-интерфейс на фреймворке [Rune](https://github.com/anomalyco/rune) и автономный сервер `codenomad-rs`. Одна кодовая база на Rust работает на **Windows, macOS, Linux, в браузерах WebAssembly, Android и iOS** без Electron, Chromium и Node.js: быстрый запуск, низкое потребление памяти и плавная работа с длинными диалогами и множеством проектов.

> OpenCode дает движок. CodeNomad дает рабочее пространство.

![Краткий обзор CodeNomad 2.0: рекурсивные Missions, фильтры сообщений в реальном времени, раздельные Git-диффы, встроенный веб-просмотр и нативные настройки](screenshots/codenomad-2.0-tour.gif)

*Интерфейс CodeNomad 2.0 (темная палитра Classic) с демонстрационными данными.*

[Скачать CodeNomad](https://codenomad.neuralnomadsai.org/ru/download.html) · [Справка (10 языков)](https://codenomad.neuralnomadsai.org/ru/) · [Читать руководство на русском на GitHub](help/ru/index.md)

---

## Что отличает CodeNomad 2.0

- **⚡ Нативная архитектура на Rust с Rune**: GPU-интерфейс и Rust-сервер (`codenomad-rs`) для десктопа, WebAssembly, Android и iOS. Быстрый старт, минимум ОЗУ, без Node.js и npm.
- **🌐 Несколько серверов в одном окне**: открывайте локальные проекты рядом с репозиториями на удаленных серверах во вкладках одного окна. Прямой HTTPS или **Remote Control** через [OpenTunnel](https://github.com/anomalyco/opentunnel) без открытия входящих портов.
- **🧭 Рекурсивные Missions (v3)**: делегируйте сложные и регулярные задачи дереву подзадач с плейбуками (`custom`, `debug`, `wayfinder`, `delivery`, `compare`), расписаниями и отчетами с доказательствами.
- **🧠 Масштаб, поиск по всей истории и Git worktrees**: сотни проектов и тысячи сессий во вкладках без тормозов, поиск по всей истории, фильтры в реальном времени и просмотр Git-диффов.
- **💬 Богатые диалоги и устойчивость к квотам**: Markdown, подсветка кода, inline/split диффы, диаграммы Mermaid, боковые вопросы `/btw` и автоповтор при сбросе квот.
- **🧩 Расширения панелей JS/TS в песочнице и SideCars**: подключаемые правые панели, плавающие окна и встроенные локальные или удаленные веб-инструменты.
- **🔎 Встроенный браузер для агентов**: нативный WebView на Windows (WebView2), macOS (WKWebView), Linux (WebKitGTK 4.1 на X11/XWayland) и Android WebView.
- **🎙️ Голосовой ввод и живая речь**: диктовка запросов, озвучивание ответов и голосовой режим локально и удаленно.
- **⌨️ Гибкая настройка**: многооконные профили, палитра команд, горячие клавиши, 17 тем и 10 языков интерфейса (включая RTL).

---

## Быстрый старт

### 🖥️ Приложения для ПК и смартфонов

Скачайте последнюю стабильную версию на [странице загрузки](https://codenomad.neuralnomadsai.org/ru/download.html) или в [GitHub Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases).

| Платформа | Пакет | Архитектуры | Примечания |
| --- | --- | --- | --- |
| Windows | `CodeNomad-windows-x64-<version>-setup.exe` | x64 | Установщик для пользователя, Windows 10+, просмотр WebView2 |
| macOS | `CodeNomad-macos-<arch>-<version>.app.tar.gz` | Apple Silicon (`arm64`), Intel (`x64`) | Распаковывает `CodeNomad.app`, WKWebView (изоляция профилей на macOS 14+) |
| Linux | `CodeNomad-linux-<arch>-<version>.AppImage` | x64, arm64 | glibc 2.35+ (x64) / 2.39+ (arm64), WebKitGTK 4.1 на X11/XWayland |
| Android | `CodeNomad-android-arm64-<version>.apk` | arm64 | Android 8.0+; удаленный клиент с обновлениями для `codenomad-rs` |
| iOS | `CodeNomad-ios-<version>-unsigned.ipa` | arm64 | iOS 16+; неподписанный пакет для sideloading |

### 💻 Автономный сервер (`codenomad-rs`)

Запустите `codenomad-rs` на любом хосте и подключайтесь с десктопа, браузера WebAssembly или мобильного приложения.

**Установка одной командой**:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

**Headless Remote Control** (без пароля и входящих портов):

```bash
codenomad-rs serve --remote-control
```

Подробные флаги CLI и TLS описаны в [руководстве по серверу](help/ru/server.md).

---

## Требования

- **[OpenCode V2](https://opencode.ai/v2/docs/)**: минимум **2.4.2**, рекомендуется **2.5.1**.
- **[Git](https://git-scm.com/downloads)**: нужен в `PATH` бэкенда для Git-операций и worktrees (без Git доступен режим обычной папки).

---

## Сборка из исходников

```bash
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
cargo +1.99.1 build --locked -p codenomad-rune-app --bin codenomad-rune
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml
```

См. [BUILD.md](../BUILD.md) и [CONTRIBUTING.md](../CONTRIBUTING.md).

---

## Сообщество

[![GitHub stars](https://img.shields.io/github/stars/NeuralNomadsAI/CodeNomad?style=flat-square&label=GitHub%20stars)](https://github.com/NeuralNomadsAI/CodeNomad)

---

**Сделано с ♥ в [Neural Nomads](https://neuralnomadsai.org)** · [Лицензия MIT](../LICENSE) · [Политика конфиденциальности](../PRIVACY.md) · [Политика подписи кода](../CODE_SIGNING.md)
