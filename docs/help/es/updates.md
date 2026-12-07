# Actualizaciones

## Elegir el canal de versiones {#feed}

1. Abre **Configuración → Info → Actualizaciones**.
2. Establece **Canal de actualizaciones** en **Versiones estables**, **Versiones preliminares y estables** o **Versiones alfa (Rune)**.
3. Elige **Actualizar** para buscar actualizaciones y revisa la versión ofrecida antes de aceptar una instalación.

El canal solo cambia las versiones ofrecidas. Los perfiles de datos de escritorio, borradores, ventanas, sesiones OpenCode y la configuración del servicio se mantienen sin cambios. Sin una selección explícita, las compilaciones `-alpha` usan alfa por defecto, las compilaciones `-dev` usan preliminares y las demás usan estables.

Estable selecciona la última versión final con `latest-rune.json`. Los canales preliminar y alfa siguen el orden de publicación porque las compilaciones preliminares pueden compartir número de versión base; se rechazan las degradaciones a versiones anteriores. Los paquetes preliminares son para pruebas; revisa las notas de la versión y protege los borradores importantes antes de reiniciar.

## Actualizar una instalación de escritorio o Android {#desktop-update}

1. En escritorio, usa **Ayuda → Buscar actualizaciones…**, la notificación de actualización o **Configuración → Info → Actualizaciones**. En Android, abre **Configuración → Info → Actualizaciones** o sigue la notificación de actualización en la aplicación.
2. En una instalación de escritorio elegible, revisa la oferta verificada y elige explícitamente **Instalar y reiniciar**.
3. En Android, elige **Instalar y reiniciar**. La primera vez, permite que CodeNomad instale aplicaciones en la página de ajustes que abre Android. En Android 12 y posteriores, las actualizaciones se instalan después normalmente sin confirmación; la aplicación se cierra y vuelves a abrirla.
4. Guarda el trabajo importante de todas las ventanas antes de instalar/reiniciar y verifica **Configuración → Info** tras volver a iniciar.

| Instalación | Comportamiento de actualización desde la aplicación |
| --- | --- |
| Windows x64 (`CodeNomad-Rune-windows-x64-<version>-setup.exe`) | Descarga el instalador de la versión, verifica SHA-256 y su firma Ed25519 minisign, y ejecuta el instalador preparado en modo silencioso (`--silent --launch`) para reemplazar y relanzar la aplicación. |
| macOS Apple Silicon / Intel (paquete `.app`) | Descarga y verifica el paquete `.app.tar.gz` firmado, sustituye atómicamente el paquete `.app` escribible y vuelve a iniciar. |
| AppImage Linux x64 / arm64 | Requiere un archivo `$APPIMAGE` escribible y una clave de actualizador integrada; descarga y verifica el `.AppImage` firmado, lo sustituye atómicamente y vuelve a iniciar. |
| APK `arm64` de Android | Verifica `latest-rune.json` y su firma Ed25519 minisign (`latest-rune.json.sig`) y ofrece **Instalar y reiniciar**: la aplicación descarga el APK, comprueba su firma y su SHA-256 y se instala sobre sí misma. |
| Binario no instalado, ubicación de solo lectura, compilación sin firma/clave o navegador | Muestra **Descargar actualización** (abre la página de la versión) en lugar de instalar desde la aplicación. |

En **Configuración → Info → Actualizaciones**, las instalaciones de escritorio elegibles y Android muestran **Instalar y reiniciar** cuando hay una versión verificada disponible, y el navegador o las compilaciones no elegibles muestran **Descargar actualización**. **Ayuda → Buscar actualizaciones…** ejecuta la comprobación nativa de actualizaciones y te avisa cuando hay una actualización lista.

Cada actualización de escritorio y Android verifica `latest-rune.json` y las firmas Ed25519 minisign (además del SHA-256 de la carga útil cuando se indica) antes de instalar o descargar. Las firmas del actualizador son distintas de las garantías de firma de código o notarización del sistema operativo.

La instalación en escritorio guarda el estado de las ventanas, cierra todas las ventanas del perfil y detiene el backend local propio `codenomad-rs` antes de reemplazar y reiniciar la aplicación. El daemon OpenCode de propiedad independiente no se detiene. Cerrar CodeNomad sigue interrumpiendo las funciones dependientes del backend hasta que vuelva; no deduzcas que los servicios de interfaz continúan sin interrupción porque una sesión OpenCode siga activa.

## Actualizar un servidor independiente {#standalone-update}

1. Identifica cómo ejecutas `codenomad-rs` (binario de versión o compilación desde el código fuente) y guarda el trabajo que dependa de ese backend.
2. Detén el proceso `codenomad-rs` en ejecución con su control habitual de proceso o servicio.
3. Reemplaza el binario `codenomad-rs` y su paquete hermano `public/` de interfaz WebAssembly (o compílalos de nuevo desde el código fuente; consulta [Compilar desde el código fuente](support.md#build-from-source)).
4. Reinicia `codenomad-rs` con la misma ruta `--config` y las mismas opciones de autenticación y TLS; consulta [Servidor independiente](server.md).

En instalaciones autónomas compatibles, `codenomad-rs --upgrade` sustituye el binario, la interfaz web y los plugins incluidos. Consulta [Servidor autónomo](server.md).

## Mantener separado el mantenimiento de OpenCode {#opencode-separate}

Actualizar CodeNomad no actualiza la CLI OpenCode seleccionada. Actualizar esa CLI no reinicia el daemon compartido en ejecución. Recargar la configuración nativa es otra operación explícita con sus propios efectos sobre Locations cargadas y solicitudes.

Las compilaciones de escritorio incluyen `codenomad-rune`, el backend nativo `codenomad-rs` y el paquete de interfaz WebAssembly; no se incluye ni se requiere un entorno Node.js o npm. Las herramientas del sistema, el WebView de la plataforma (WebView2, WKWebView o WebKitGTK) y el servicio OpenCode se gestionan de forma independiente.

Usa **Configuración → OpenCode** para selección del entorno, instalación/actualización y controles explícitos del servicio. Comprueba la [configuración de OpenCode](opencode.md) antes de reiniciar o recargar, sobre todo cuando otras ventanas/personas o Misiones comparten el daemon. Nunca repitas un mensaje o modificación inciertos solo porque terminó una actualización/reconexión.
