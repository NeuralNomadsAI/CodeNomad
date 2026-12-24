# Actualizaciones

## Elegir el canal de versiones {#feed}

1. Abre **Configuración → Info → Actualizaciones**.
2. Establece **Canal de actualizaciones** en **Versiones estables**, **Versiones preliminares y estables** o **Versiones alfa (Rune)**.
3. Elige **Actualizar** para buscar actualizaciones y revisa la versión ofrecida antes de aceptar una instalación.

El canal solo cambia las versiones ofrecidas. Los perfiles de datos de escritorio, borradores, ventanas, sesiones OpenCode y la configuración del servicio se mantienen sin cambios. Sin una selección explícita, las compilaciones `-alpha` usan alfa por defecto, las compilaciones `-dev` usan preliminares y las demás usan estables.

El canal estable selecciona la última versión final con `latest-rune.json` y rechaza una versión semántica inferior. Vista previa y alfa usan la fecha de publicación si está disponible, así que pueden ofrecer una publicación posterior con un número inferior. Revisa las notas y guarda los borradores antes de reiniciar.

## Actualizar una instalación de escritorio o Android {#desktop-update}

1. En escritorio, usa **Ayuda → Buscar actualizaciones…**, la notificación de actualización o **Configuración → Info → Actualizaciones**. En Android, abre **Configuración → Info → Actualizaciones** o sigue la notificación de actualización en la aplicación.
2. En una instalación de escritorio elegible, revisa la oferta verificada y elige explícitamente **Instalar y reiniciar**.
3. En Android, elige **Instalar y reiniciar**. La primera vez, permite que CodeNomad instale aplicaciones en la página de ajustes que abre Android. En Android 12 y posteriores, las actualizaciones se instalan después normalmente sin confirmación; la aplicación se cierra y vuelves a abrirla.
4. Guarda el trabajo importante de todas las ventanas antes de instalar/reiniciar y verifica **Configuración → Info** tras volver a iniciar.

| Instalación | Comportamiento de actualización desde la aplicación |
| --- | --- |
| Windows x64 (`CodeNomad-windows-x64-<version>-setup.exe`) | Verifica la firma del instalador y el SHA-256 si se facilita, luego ejecuta el instalador preparado para sustituir y reiniciar la aplicación. |
| macOS Apple Silicon / Intel (paquete `.app`) | Descarga y verifica el paquete `.app.tar.gz` firmado, sustituye atómicamente el paquete `.app` escribible y vuelve a iniciar. |
| AppImage Linux x64 / arm64 | Requiere una clave de actualización integrada y que `$APPIMAGE` apunte a un archivo regular en un directorio padre con permiso de escritura. Ni el archivo ni su directorio padre pueden ser enlaces simbólicos. El actualizador descarga y verifica el `.AppImage` firmado, lo reemplaza de forma atómica y vuelve a iniciar la aplicación. |
| APK `arm64` de Android | Verifica `latest-rune.json` y su firma Ed25519 minisign (`latest-rune.json.sig`) y ofrece **Instalar y reiniciar**: la aplicación descarga el APK, comprueba su firma y su SHA-256 y se instala sobre sí misma. |
| Descarga manual | En Android, usa **Descargar APK** si aparece. En el escritorio y el navegador, **Descargar actualización** abre la página de la versión. |

En **Configuración → Info → Actualizaciones**, las instalaciones de escritorio aptas y Android muestran **Instalar y reiniciar** si hay una versión verificada. **Ayuda → Buscar actualizaciones…** inicia la comprobación en el escritorio y avisa cuando hay una actualización.

La instalación integrada verifica la firma del paquete y su SHA-256 si se incluye. Las versiones estables y Android también requieren verificar la firma separada de `latest-rune.json` y contar con un SHA-256 del paquete. Una compilación de escritorio sin clave de actualización puede ofrecer **Descargar actualización**, que abre la página de la versión sin verificar el manifiesto.

La instalación de escritorio guarda el estado de las ventanas, cierra las del perfil y detiene `codenomad-rs` local antes de sustituir y reiniciar la aplicación. El servicio compartido de OpenCode sigue activo mientras las funciones de CodeNomad esperan al reinicio.

## Actualizar desde CodeNomad 2.0.x {#from-2-0}

CodeNomad 2.1 no necesita ningún plugin en OpenCode. Elimina una sola vez el que instalaban las versiones anteriores y traslada tus Misiones al servidor CodeNomad.

Detén todos los CodeNomad 2.0.x que sigan en marcha, servidores incluidos: hasta entonces, las Misiones no se trasladan y el plugin permanece. Si vuelves a 2.0.x, esa versión muestra las Misiones tal como estaban al actualizar, en pausa: reanuda las que quieras. Lo que hicieron en 2.1 no se traslada de vuelta. Consulta [Misiones](missions.md#lifetime).

## Actualizar un servidor independiente {#standalone-update}

1. Identifica cómo ejecutas `codenomad-rs` (binario de versión o compilación desde el código fuente) y guarda el trabajo que dependa de ese backend.
2. Detén el proceso `codenomad-rs` en ejecución con su control habitual de proceso o servicio.
3. Sustituye el binario `codenomad-rs` y el directorio contiguo `public/` por los del mismo archivo del servidor. Para compilar, consulta [Compilar desde el código fuente](support.md#build-from-source).
4. Reinicia `codenomad-rs` con la misma ruta `--config` y las mismas opciones de autenticación y TLS; consulta [Servidor independiente](server.md).

En instalaciones autónomas compatibles, `codenomad-rs --upgrade` sustituye el binario y la interfaz web. El canal se toma primero del argumento, luego de `CODENOMAD_UPDATE_FEED` y, si no, de la versión instalada. **Canal de actualizaciones** en los ajustes controla las versiones ofrecidas en la aplicación. Consulta [Servidor autónomo](server.md).

## Mantener separado el mantenimiento de OpenCode {#opencode-separate}

Actualizar CodeNomad, actualizar la CLI de OpenCode, reiniciar el servicio compartido y recargar la configuración nativa son operaciones independientes. La recarga afecta a las ubicaciones cargadas y a las solicitudes.

Las compilaciones de escritorio incluyen `CodeNomad`, el backend nativo `codenomad-rs` y el paquete de interfaz WebAssembly; no se incluye ni se requiere un entorno Node.js o npm. Las herramientas del sistema, el WebView de la plataforma (WebView2, WKWebView o WebKitGTK) y el servicio OpenCode se gestionan de forma independiente.

Usa **Configuración → OpenCode** para selección del entorno, instalación/actualización y controles explícitos del servicio. Comprueba la [configuración de OpenCode](opencode.md) antes de reiniciar o recargar, sobre todo cuando otras ventanas/personas o Misiones comparten el daemon. Nunca repitas un mensaje o modificación inciertos solo porque terminó una actualización/reconexión.
