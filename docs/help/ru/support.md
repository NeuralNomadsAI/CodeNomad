# Сообщения об ошибках и сборка из исходников

Используйте репозиторий для сообщений об ошибках, текущих релизов и вклада в проект. [Руководство по устранению неполадок](troubleshooting.md) описывает безопасное восстановление до сообщения о проблеме.

## Сообщение об ошибке {#report-a-bug}

1. Откройте **Настройки → Информация → Диагностика**.
2. Выберите **Сообщить об ошибке** для открытия формы задачи GitHub.
3. Проверьте предзаполненную информацию версии/клиента. Добавьте минимальное воспроизведение, ожидаемое поведение и фактический результат, затем отправьте через GitHub.

Действие заполняет версии CodeNomad и OpenCode (включая работающую службу OpenCode, если её версия отличается от установленной), вашу операционную систему, тип клиента (с user agent браузера в веб-браузере) и операционную систему сервера. Оно не заполняет адреса слушателей, пути рабочего пространства, учётные данные или текст разговоров. Открытие формы не отправляет задачу.

Если нужна дополнительная диагностика, **Скопировать в буфер обмена** или **Скачать .txt** создаёт отдельный отчёт. Более полный отчёт может содержать локальные пути и сетевые адреса: проверьте и очистите перед прикреплением. Снимок экрана или фрагмент лога тоже может содержать секреты, даже если автоматический отчёт исключает секреты аутентификации.

## Сообщество и релизы {#community}

| Ресурс | Применение |
| --- | --- |
| [Репозиторий CodeNomad](https://github.com/NeuralNomadsAI/CodeNomad) | Исходники, активность проекта и документация. |
| [Задачи](https://github.com/NeuralNomadsAI/CodeNomad/issues) | Поищите существующие отчёты перед воспроизводимой ошибкой или запросом функции. |
| [Pull requests](https://github.com/NeuralNomadsAI/CodeNomad/pulls) | Проверяйте предлагаемые изменения или согласуйте вклад. |
| [Страница загрузки](download.md) | Последние стабильные настольные сборки для вашей платформы. |
| [Последний релиз](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | Стабильные файлы загрузки. |
| [Все релизы](https://github.com/NeuralNomadsAI/CodeNomad/releases) | Опубликованные предварительные версии и примечания. |
| [Neural Nomads](https://github.com/NeuralNomadsAI) | Организация проекта. |
| [Лицензия MIT](../../../LICENSE) | Условия лицензии. |

По вопросам нативной конфигурации OpenCode, а не управления CodeNomad, обратитесь к [документации OpenCode](https://opencode.ai/v2/docs/) и [релизам upstream](https://github.com/anomalyco/opencode/releases).

## Сборка из исходников {#build-from-source}

Используйте Rust `1.99.1` (`rustup`), Git, совместимый OpenCode CLI и версию Node.js, закреплённую в `.node-version` (для сценариев сборки бандлов и справки). На настольных хостах x86_64 и в Linux установите `nasm` для ассемблера AVIF; в Linux также требуются заголовочные файлы разработки Vulkan, Wayland/X11, `libxkbcommon`, GTK 3, WebKitGTK 4.1 и `pkg-config`. Выполните команды из рабочей копии разработки:

```sh
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
cargo build --locked -p codenomad-rune-app --bin codenomad-rune
cargo build --locked --manifest-path packages/server-rs/Cargo.toml
```

Для браузерного бандла WebAssembly добавьте цель `wasm32-unknown-unknown` (`rustup target add --toolchain 1.99.1 wasm32-unknown-unknown`), установите версию `wasm-bindgen-cli`, закреплённую в `Cargo.lock`, выполните сборку с `--profile wasm-dist` и упакуйте результат командой `node scripts/rune/bundle-web.mjs`. Для Android добавьте `aarch64-linux-android`, настройте Android SDK/NDK, соберите библиотечный пример `android` с `--features android` и соберите APK с помощью `node scripts/rune/bundle-android.mjs`.

Нативная упаковка требует соответствующих целевых инструментов; предпочитайте сборку на целевой ОС.

### Сборка и проверка {#build-and-validate}

| Команда из корня репозитория | Назначение |
| --- | --- |
| `cargo build --locked -p codenomad-rune-app --bin codenomad-rune` | Собрать настольный клиент (`codenomad-rune`). |
| `cargo build --locked --release --manifest-path packages/server-rs/Cargo.toml` | Собрать отдельный Rust-сервер (`codenomad-rs`). |
| `cargo build --locked --target wasm32-unknown-unknown --profile wasm-dist --no-default-features -p codenomad-rune-app` | Собрать WebAssembly-клиент для браузера и мобильного доступа. |
| `cargo build --locked --profile dist --target aarch64-linux-android --features android --example android -p codenomad-rune-app` | Собрать библиотеку Android arm64 (упаковывается через `scripts/rune/bundle-android.mjs`). |
| `cargo test --locked --workspace` | Запустить тесты Rust-клиента и общих крейтов. |
| `cargo test --locked --manifest-path packages/server-rs/Cargo.toml` | Запустить тесты Rust-сервера. |
| `cargo fmt --all -- --check` | Проверить форматирование рабочего пространства Rust (`--manifest-path packages/server-rs/Cargo.toml` для сервера). |
| `cargo clippy --locked --workspace --all-targets -- -D clippy::correctness -D clippy::suspicious` | Запустить проверки Clippy на корректность и подозрительный код. |
| `cargo run --locked -p rune-style-policy` | Проверить соблюдение токенов темы и политики стилей. |
| `npm run test:help` | Проверить все локали общедоступной справки и ссылки. |
| `npm run build:help` | Собрать отдельную общедоступную справку в `dist/help`. |

Сборке справки не нужна работающая служба CodeNomad или OpenCode. Упаковка описана в [BUILD.md](../../../BUILD.md), проверки по областям и правила PR — в [CONTRIBUTING.md](../../../CONTRIBUTING.md).

## Карта пакетов и вклад {#contribute}

| Пакет / крейт | Ответственность |
| --- | --- |
| `packages/rune-app` (`codenomad-rune-app`) | Нативный настольный, WebAssembly- и Android-клиент: рабочее пространство, элементы управления и платформенные адаптеры. |
| `packages/server-rs` (`codenomad-rs`) | Rust-сервер: управление рабочими пространствами/API/Git, подключение OpenCode, аутентификация, удалённое управление, события и речь. |
| `crates/rune-theme-codenomad` | Токены темы, общие UI-компоненты, отображение Markdown/формул и каталоги локализации на десяти языках. |
| `crates/codenomad-*` | Клиентский протокол (`codenomad-client`), среда скриптов PsychoScript (`codenomad-panel-script`), настольные веб-представления, хост-процесс, средство обновления, установщики и уведомления. |
| `crates/rune-style-policy` | Проверка токенов темы и политики стилей на этапе сборки. |

1. Обсудите область в соответствующей задаче перед реализацией пересекающейся работы.
2. Создайте ветку от `dev` и сохраняйте фокус изменения.
3. Выполните проверки затронутой области, обновите справку вместе с поведением и направьте PR в `dev`.

Исходники общедоступной справки находятся в `docs/help/<locale>/`. Сохраняйте явный ID, уровень и порядок каждого английского заголовка в переводах; переведённые заголовки не должны ломать глубокие ссылки. [Контракт сопровождения справки](../../../dev-docs/USER_HELP.md) описывает строгую полноту и конвейер статической публикации.
