# Ventanas y datos de escritorio

## Ventanas, pestañas y servicio compartido {#windows-tabs}

En Windows y Linux, abre un menú y pasa el puntero sobre el título de otro para cambiar de menú.

1. Usa **Nueva pestaña** para abrir una pestaña vacía en la ventana actual y elige un proyecto.
2. Usa **Ventana → Nueva ventana** para abrir una ventana independiente: `Ctrl+Shift+N` en Windows, `Ctrl+Alt+N` en Linux o `Cmd+Option+N` en macOS.
3. En **Configuración → Avanzado**, activa **Enfocar la ventana existente en el segundo inicio** para volver a una ventana abierta en lugar de abrir una nueva.

En un proyecto local, el menú **Archivo** y la **Paleta de comandos** permiten abrir el árbol de trabajo activo en el gestor de archivos, la terminal o un editor compatible. Usa las acciones de cada fila en **Archivos → Espacio de trabajo** para abrir un archivo o una carpeta en el sistema.

Las pestañas de proyectos, conversaciones seleccionadas y disposición pertenecen a una ventana. Las sesiones/mensajes OpenCode pertenecen al servicio nativo compartido de OpenCode: otra ventana puede ver la misma conversación. Cerrar una pestaña de proyecto cierra ese proyecto en CodeNomad, no sus sesiones OpenCode; vuelve a abrirlo para encontrarlas. Otra ventana que muestre la misma conexión de proyecto también cierra su pestaña y muestra una notificación; las pestañas de la misma carpeta abiertas por separado no se ven afectadas. Al cerrar o recargar una ventana, o salir de la aplicación, CodeNomad libera las conexiones de proyecto del servidor una vez guardado el estado de la ventana. La restauración al iniciar vuelve a conectar las pestañas guardadas; consulta [Proyectos](projects.md). El trabajo de OpenCode y las Misiones programadas pueden continuar después de cerrar la ventana.

La automatización de escritorio permanece en la ventana inspeccionada por el agente, aunque cambies de ventana. Con `codenomad.inspect({targets:true})`, el agente puede enumerar las ventanas disponibles, incluidas las de otros ordenadores conectados a este servidor, e inspeccionar otra por su identificador.

El agente puede abrir **Ajustes** desde la ventana principal, seleccionar la ventana `settings`, modificar las preferencias y cerrarla. Los cambios sin guardar requieren las mismas confirmaciones que al usar la interfaz manualmente.
La entrada nativa con puntero y teclado en la ventana de la aplicación se limita a su página principal. Usa las herramientas de vista previa web para la vista previa de una conversación.

Los menús de la aplicación usan el idioma de la interfaz de CodeNomad en cuanto se ha cargado una ventana. **Ayuda → Acerca de CodeNomad** abre **Configuración → Info** con la versión, las actualizaciones y los diagnósticos. **Ayuda → Apoyar a CodeNomad** abre la página [Apoyar a CodeNomad](sponsor.md) en el navegador.

## Argumentos de inicio de escritorio {#desktop-cli}

Añade estos argumentos después del ejecutable de escritorio (`CodeNomad`), en una terminal o en el campo **Destino** de un acceso directo de Windows. Sustituye las rutas de ejemplo por la de tu ejecutable.

| Argumento | Efecto |
| --- | --- |
| `--new-window` | Solicita una nueva ventana de la aplicación en el mismo perfil (conectándose al backend local en ejecución), incluso cuando **Enfocar la ventana existente en el segundo inicio** está activado. |
| `--uninstall` *(Windows)* | Elimina una instalación por usuario en Windows. Añade `--quiet` para una desinstalación silenciosa. |

En **PowerShell**:

```powershell
& "$env:LOCALAPPDATA\Programs\CodeNomad\CodeNomad.exe" --new-window
```

En el **Destino** del acceso directo de Windows, escribe `"C:\path\to\CodeNomad.exe" --new-window` (`&` corresponde a PowerShell). En Linux usa el ejecutable AppImage, por ejemplo `./CodeNomad-linux-x64-<version>.AppImage --new-window`.

Para conectarte a otro servidor de CodeNomad o abrir proyectos locales y remotos en pestañas, usa **Explorar** en una pestaña vacía o **Configuración → Servidores**; consulta [servidores guardados](remote-access.md#saved-servers) y [pestañas de proyectos remotos](remote-access.md#remote-project-tabs).

Para perfiles y configuración, define `CODENOMAD_PROFILE` y `CLI_CONFIG` antes de iniciar; consulta [Perfiles de datos](#data-profiles). Las opciones del backend sobre escucha, TLS y autenticación están en la [referencia CLI del servidor](server.md#cli-reference).

## Configuración y restauración al iniciar {#preferences-startup}

1. Abre **Configuración** desde la ventana de escritorio que quieras configurar. La ventana nativa usa la ubicación del proyecto activo, incluidos los proyectos remotos guardados.
2. En **General**, activa o desactiva **Restaurar el estado anterior**. Si el interruptor se deshabilita mientras la ventana aplica un cambio, espera a que vuelva a estar disponible antes de salir.
3. Antes de elegir **Borrar el estado de inicio guardado**, guarda en otro lugar los borradores importantes sin enviar de todas las ventanas abiertas de este perfil. La acción restablece la lista de ventanas y borra los datos de inicio y las posiciones guardadas sin pedir confirmación.

La restauración puede recuperar pestañas de espacios de trabajo o SideCars, sesiones activas, texto sin enviar, posiciones de desplazamiento, paneles, posición de ventanas y zoom. Las pestañas, los borradores y la disposición se guardan por ventana. Cada ventana abierta aplica el borrado por separado. Se conservan la configuración de CodeNomad y las conversaciones de OpenCode.

Cada pestaña de proyecto restaura su propia selección del panel derecho, modo de Archivos y lector y selección de Misión, incluidas las pestañas duplicadas de la misma conversación.

Al borrar el estado de inicio o desactivar la restauración, se elimina el historial de las [vistas previas web](browser-sidecars.md#session-browser) cerradas en todas las ventanas abiertas del perfil. Las vistas previas abiertas conservan la página y el historial de navegación.

En **Configuración**, los controles de inicio usan la ventana desde la que se abrieron o la usada más recientemente si aquella está cerrada o se desconoce. Antes de aplicar cambios, muestran los valores de la ventana actual. Abre **Configuración** desde la ventana o ubicación del proyecto que quieras configurar. Si se reabre al iniciar, los controles de proyecto se conectan cuando se abra el proyecto. Si la carpeta está en varias pestañas, abre **Configuración** desde la pestaña correspondiente.

Las aplicaciones móviles y de navegador muestran los ajustes en la vista principal.

[Restaurar pestañas remotas](projects.md#restore-remote-tabs).

## Perfiles de datos de escritorio {#data-profiles}

1. En **Configuración → General** nativo, bajo **Restaurar el estado anterior**, despliega **Perfil de datos**. Muestra todos los perfiles de este equipo con su tamaño, fecha de creación y último uso, con el abierto primero.
2. Selecciona el perfil que abrirá el siguiente inicio, o elige **Nuevo perfil** e introduce un nombre de 1–64 letras minúsculas, dígitos, puntos, guiones o guiones bajos, que empiece por una letra o un dígito.
3. Elige **Reiniciar en** para cambiar ahora; si no, el perfil elegido se abre en el siguiente inicio. Volver a seleccionar el perfil abierto cancela el cambio.

Los perfiles de otra configuración aparecen en la lista, pero no se pueden elegir aquí. Sin una elección recordada, un inicio empaquetado busca trabajo restaurable en los perfiles predeterminado, `dev` y `dev-v2` y abre el usado más recientemente, o el predeterminado si ninguno lo tiene. Elegir un perfil no mueve, combina ni elimina datos de perfiles.

`CODENOMAD_PROFILE` establecido antes de iniciar el ejecutable prevalece sobre la elección; **Perfil de datos** muestra entonces los perfiles sin permitir elegir uno. `default` o `stable` selecciona el perfil predeterminado, y un nombre inválido impide el inicio en lugar de seleccionar otro perfil. Por ejemplo, en PowerShell, antes de iniciar el ejecutable de escritorio deseado:

```powershell
$env:CODENOMAD_PROFILE = "review"
```

Para una configuración de servidor independiente, establece también `CLI_CONFIG` en un archivo de configuración separado antes de iniciar. El predeterminado es `~/.config/codenomad/config.yaml`. Un nombre de perfil por sí solo no cambia ese archivo ni el servicio compartido de OpenCode.

| Aislado por un perfil de datos de escritorio | No aislado automáticamente |
| --- | --- |
| Estado de restauración de ventanas/pestañas, borradores sin enviar y ámbito de singleton/backend de escritorio | Sesiones OpenCode, mensajes, credenciales de proveedores y ejecución |
| Almacenamiento de vistas previas WebView integradas y SideCars asociado a ese perfil, sujeto a límites del sistema operativo | Configuración/preferencias de CodeNomad, claves de voz, SideCars y activación de extensiones cuando la configuración es compartida |
| Almacenamiento de vistas previas nativas dentro de su ámbito de perfil/configuración | Archivos de proyectos abiertos; datos de servidores remotos |

En macOS 14 y posteriores, las vistas previas WebKit integradas y los SideCars usan contenedores `WKWebsiteDataStore` por perfil gestionados por macOS fuera de las carpetas de perfil. En versiones anteriores, las vistas previas web usan almacenamiento WebKit compartido y los SideCars usan almacenamiento no persistente. No uses nombres de perfil como aislamiento entre cuentas. La versión instalada y **Canal de actualizaciones** nunca seleccionan otro perfil de datos. Las compilaciones de depuración sin empaquetar usan el perfil `dev` salvo selección explícita.

## Eliminar un perfil guardado {#delete-profiles}

1. Despliega **Perfil de datos** como se indica arriba y actualiza la lista si es necesario.
2. Elige el botón de eliminar del perfil que quieras quitar. El perfil abierto no lo tiene.
3. Confirma solo después de guardar en otro lugar los borradores que necesites y conservar los inicios de sesión necesarios. Eliminar un perfil borra definitivamente sus borradores sin enviar. Revisa cualquier informe de eliminación incompleta antes de reintentar.

La eliminación borra las pestañas, borradores, disposición y datos web de las carpetas del perfil, incluso si es un perfil de otra configuración que aparece en la lista. Conserva el perfil abierto, las conversaciones de OpenCode y los archivos del proyecto. Si el perfil está abierto o su estado se desconoce, cierra las ventanas de CodeNomad correspondientes, actualiza la lista y vuelve a intentarlo. El contenido no reconocido se conserva y se notifica.

En macOS, borrar un perfil deja intactos su almacén WebKit gestionado por el sistema y los datos de sitios web. Para restablecer los datos de inicio del perfil abierto, consulta [**Borrar el estado de inicio guardado**](#preferences-startup).

## Zoom y geometría de paneles {#zoom-panels}

Pasa el puntero sobre el contenido que no cabe para ver la barra de desplazamiento. En una tabla Markdown ancha, arrastra la barra inferior para ver las demás columnas sin mover la conversación.

1. Usa **Ver → Acercar**, **Alejar** o **Tamaño real** (`Ctrl++`, `Ctrl+-`, `Ctrl+0` en Windows y Linux; `Cmd++`, `Cmd+-`, `Cmd+0` en macOS).
2. Usa **Panel izquierdo** y **Panel derecho** en las esquinas fijas de la cabecera exterior para alternar paneles. Fija/desfija los cajones cuando la disposición lo permita.
3. Si los controles ya no caben, reduce el zoom o ensancha la ventana; las disposiciones estrechas trasladan controles a menús y cierran los paneles que ya no caben.

Las ventanas principales de escritorio aplican un tamaño mínimo de contenido (480 × 360 píxeles lógicos) y el zoom de la aplicación escala entre el 50 % y el 200 %. La ventana de **Configuración** y las de vista previa web tienen reglas de tamaño propias.

Los paneles dejan un ancho mínimo de 390 píxeles para la conversación. Si un panel acoplado deja de caber, se cierra, primero el derecho, y vuelve cuando hay espacio, salvo si lo cerraste mientras estaba acoplado. Si abres un panel sin espacio, flota sobre la conversación. Por debajo de 420 píxeles de ancho de conversación, se oculta la cronología y se conserva su preferencia. Por debajo de 480 píxeles, las acciones del encabezado siempre pasan al menú de desbordamiento; también pueden pasar a él con más ancho si falta espacio. Estos cambios de disposición conservan el borrador y la sesión nativa. Consulta [Configuración y disposición](settings.md) y [Vistas previas del navegador y SideCars](browser-sidecars.md).
