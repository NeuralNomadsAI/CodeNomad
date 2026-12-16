# Informes de errores y compilaciones desde el código fuente

Usa el repositorio para informes de errores, versiones actuales y contribuciones. La [guía de solución de problemas](troubleshooting.md) cubre la recuperación segura antes de informar de una incidencia.

## Informar de un error {#report-a-bug}

1. Abre **Configuración → Info → Diagnósticos**.
2. Selecciona **Informar de un error** para abrir el formulario de incidencias de GitHub.
3. Revisa la información de versión/cliente rellenada. Añade una reproducción mínima, el comportamiento esperado y el resultado real y envíalo mediante GitHub.

La acción rellena las versiones de CodeNomad y OpenCode (incluido el servicio activo si difiere del instalado), el sistema y el tipo de cliente, el contexto de la ventana, el origen de la interfaz y el sistema y la arquitectura del servidor. En el navegador también incluye el agente de usuario. Revisa el borrador antes de enviarlo en GitHub.

Si necesitas más diagnósticos, **Copiar al portapapeles** o **Descargar .txt** produce un informe separado. Ese informe más completo puede contener rutas locales y direcciones de red: revísalo y oculta datos antes de adjuntarlo. Una captura o fragmento de registro puede contener secretos aunque el informe automático de diagnóstico excluya los secretos de autenticación.

## Comunidad y versiones {#community}

| Recurso | Uso |
| --- | --- |
| [Repositorio de CodeNomad](https://github.com/NeuralNomadsAI/CodeNomad) | Código fuente, actividad del proyecto y documentación. |
| [Incidencias](https://github.com/NeuralNomadsAI/CodeNomad/issues) | Busca informes existentes antes de abrir un error reproducible o una petición de función. |
| [Pull requests](https://github.com/NeuralNomadsAI/CodeNomad/pulls) | Revisa cambios propuestos o coordina una contribución. |
| [Página de descarga](download.md) | Las últimas compilaciones de escritorio estables para tu plataforma. |
| [Última versión](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | Artefactos de descarga estables. |
| [Todas las versiones](https://github.com/NeuralNomadsAI/CodeNomad/releases) | Versiones preliminares publicadas y notas de versión. |
| [Neural Nomads](https://github.com/NeuralNomadsAI) | Organización del proyecto. |
| [Licencia MIT](../../../LICENSE) | Condiciones de licencia. |

Para problemas de configuración nativa de OpenCode en lugar de controles de CodeNomad, consulta la [documentación de OpenCode](https://opencode.ai/v2/docs/) y las [versiones del proyecto original](https://github.com/anomalyco/opencode/releases).

## Compilar desde el código fuente {#build-from-source}

En Windows, instala Visual Studio Build Tools con la cadena de herramientas C++ de MSVC. En macOS, instala las herramientas de línea de comandos de Xcode (`xcode-select --install`). Usa Rust `1.99.1` (`rustup`), Git, una CLI OpenCode compatible y el Bun integrado de OpenCode fijado en `.opencode-bun` (para scripts de empaquetado y ayuda; no se requiere Node.js). En equipos de escritorio x86_64 y en Linux, instala `nasm` para el ensamblado AVIF; Linux requiere además cabeceras de desarrollo de Vulkan, Wayland/X11, `libxkbcommon`, GTK 3, WebKitGTK 4.1 y `pkg-config`. Ejecuta los comandos desde una copia de desarrollo:

```sh
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
export PATH="$(bash scripts/setup-opencode-bun.sh):$PATH"
bun install --frozen-lockfile --ignore-scripts
cargo build --locked -p codenomad-rune-app --bin codenomad-rune
cargo build --locked --manifest-path packages/server-rs/Cargo.toml
```

Sigue los comandos completos de BUILD.md para el [paquete WebAssembly](../../../BUILD.md#web--webassembly-bundle) o el [APK de Android](../../../BUILD.md#android-apk-arm64). Usa un `CARGO_TARGET_DIR` absoluto; el empaquetador web requiere `--wasm` y el de Android `--lib` y `--abi`.

El empaquetado nativo necesita las herramientas adecuadas del destino; prefiere compilar en el sistema operativo de destino.

### Compilar y validar {#build-and-validate}

| Comando, desde la raíz del repositorio | Finalidad |
| --- | --- |
| `cargo build --locked -p codenomad-rune-app --bin codenomad-rune` | Compilar el cliente de escritorio (`codenomad-rune`). |
| `cargo build --locked --release --manifest-path packages/server-rs/Cargo.toml` | Compilar el servidor Rust independiente (`codenomad-rs`). |
| `cargo build --locked --target wasm32-unknown-unknown --profile wasm-dist --no-default-features -p codenomad-rune-app` | Compilar el cliente WebAssembly para navegador y móvil. |
| `cargo build --locked --profile dist --target aarch64-linux-android --features android --example android -p codenomad-rune-app` | Compilar la biblioteca Android arm64 (empaquetada con `scripts/rune/bundle-android.mjs`). |
| `cargo test --locked --workspace` | Ejecutar las pruebas del cliente Rust y los crates compartidos. |
| `cargo test --locked --manifest-path packages/server-rs/Cargo.toml` | Ejecutar las pruebas del servidor Rust. |
| `cargo fmt --all -- --check` | Comprobar el formato del espacio de trabajo Rust (`--manifest-path packages/server-rs/Cargo.toml` para el servidor). |
| `cargo clippy --locked --workspace --all-targets -- -D clippy::correctness -D clippy::suspicious` | Ejecutar los avisos de corrección y código sospechoso de Clippy. |
| `cargo run --locked -p rune-style-policy` | Verificar el cumplimiento de tokens de tema y política de estilo. |
| `bun run test:help` | Validar todos los idiomas y enlaces de la ayuda pública. |
| `bun run build:help` | Compilar la ayuda pública independiente en `dist/help`. |

La compilación de ayuda no necesita un servicio CodeNomad u OpenCode en ejecución. Consulta [BUILD.md](../../../BUILD.md) para detalles de empaquetado y [CONTRIBUTING.md](../../../CONTRIBUTING.md) para validación acotada y convenciones de PR.

## Mapa de paquetes y contribución {#contribute}

| Paquete / crate | Responsabilidad |
| --- | --- |
| `packages/rune-app` (`codenomad-rune-app`) | Clientes de escritorio, WebAssembly, Android e iOS, controles y adaptadores. |
| `packages/server-rs` (`codenomad-rs`) | Servidor Rust: controles de espacio de trabajo/API/Git, conexión OpenCode, autenticación, Control remoto, eventos y voz. |
| `crates/rune-theme-codenomad` | Tokens de tema, componentes compartidos de interfaz, renderizado de Markdown/matemáticas y catálogos en diez idiomas. |
| `crates/codenomad-*` | Protocolo cliente (`codenomad-client`), motor de scripts PsychoScript (`codenomad-panel-script`), vistas web de escritorio, proceso anfitrión, actualizador, instaladores y notificaciones. |
| `crates/rune-style-policy` | Comprobador en compilación de tema y política de estilo. |

1. Comenta el ámbito en la incidencia correspondiente antes de implementar trabajo que se solape.
2. Crea una rama desde `dev` y mantén el cambio centrado.
3. Ejecuta las comprobaciones del área afectada, actualiza la ayuda de usuario junto con el comportamiento y dirige tu PR a `dev`.

Las fuentes de la ayuda pública están en `docs/help/<locale>/`. Conserva el ID explícito, el nivel y el orden de cada encabezado inglés en todas las traducciones; los encabezados traducidos no deben romper enlaces profundos. El [contrato de mantenimiento de ayuda](../../../dev-docs/USER_HELP.md) describe las comprobaciones estrictas de integridad y el proceso de publicación estática.
