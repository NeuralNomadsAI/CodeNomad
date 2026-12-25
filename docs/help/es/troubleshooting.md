# Solución de problemas

## Problemas al iniciar el escritorio {#desktop-launch}

### Cuarentena de macOS {#macos-quarantine}

macOS puede bloquear el primer inicio de una compilación en cuarentena, por ejemplo si Apple no la ha notarizado. Verifica el archivo con la versión oficial antes de permitir que se ejecute.

1. Comprueba el origen de la descarga y la ruta de la aplicación instalada.
2. Si la aplicación está instalada en `/Applications/CodeNomad.app`, retira su atributo de cuarentena:

```sh
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

3. Vuelve a iniciar. Con el mensaje **Not Opened** también puedes, tras el inicio bloqueado, elegir **Open Anyway** para CodeNomad en **System Settings → Privacy & Security** y confirmar con tu contraseña de administrador.

Esto cambia el atributo de cuarentena de macOS en esa aplicación. No repara una descarga corrupta ni convierte un binario desconocido en fiable.

### Gráficos de Linux y FUSE {#linux-graphics}

Si la AppImage no puede montarse porque FUSE no está disponible, usa el modo de extracción y ejecución (sustituye `x64` por `arm64` en equipos ARM64); consulta [Instalación en Linux](install.md#linux-install):

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Si la ventana de Linux no se abre o queda en blanco, comprueba los controladores gráficos. En Debian o Ubuntu, instala el cargador Vulkan y los controladores Mesa adecuados (`libvulkan1`, `mesa-vulkan-drivers`). Para diagnosticar el arranque de la GPU, inicia CodeNomad con prioridad a la CPU:

```sh
RUNE_CPU_FIRST=only ./CodeNomad-linux-x64-<version>.AppImage
```

Las ventanas opacas aptas siguen usando la CPU hasta que un fotograma requiera una función de GPU. Las ventanas transparentes aún pueden usar la GPU. Si `codenomad-rs` no arranca, ejecuta el AppImage en un terminal para leer los errores y comprobar la arquitectura y la versión de glibc.

## Disponibilidad de Git y del espacio de trabajo {#git-and-workspaces}

1. Comprueba Git en el `PATH` de la cuenta del backend, no solo dentro del shell del agente.
2. Instala Git en ese equipo/cuenta si falta y reinicia después el backend de CodeNomad para que herede el entorno actualizado.
3. Reabre/actualiza el espacio de trabajo y comprueba el estado del repositorio.

Las conversaciones limitadas al directorio siguen disponibles sin Git; los controles de worktree y Git no. En Windows, Git instalado solo dentro de WSL no basta para el backend Windows. Una carpeta conocida sin repositorio puede mostrar **Inicializar Git**; que falte el ejecutable de Git es una condición distinta que debe resolverse primero. Consulta [requisitos](install.md#requirements) y [Archivos](files.md).

Si no puede verificarse un worktree propio o la ubicación de una conversación, abre explícitamente su carpeta física en lugar de probar rutas arbitrarias o editar almacenamiento nativo. Forzar la eliminación de un worktree puede destruir archivos sin confirmar; no lo uses para reparar una conexión.

## Entorno de ejecución OpenCode y WSL {#opencode-runtime}

Para ajustar las variables de entorno, usa **Avanzado → Variables de entorno**.

1. Abre **Configuración → OpenCode**. Comprueba la versión instalada y el estado del servicio en **Versión de OpenCode** y el ejecutable seleccionado en **Binario de OpenCode**.
2. Usa la acción compatible de instalación/actualización si falta el entorno requerido. Mínimo actual: **2.6.7**.
3. Si la CLI instalada difiere del servicio en ejecución, decide explícitamente si reiniciar el servicio compartido.

Si OpenCode no está instalado, al abrir un proyecto se indica y se ofrece **Abrir Configuración de OpenCode**. Elija allí **Instalar e iniciar OpenCode** y luego el proyecto se abre solo.

Si OpenCode es anterior al mínimo, al abrir un proyecto se muestran ambas versiones y se ofrece **Abrir Configuración de OpenCode**. Tras la actualización, el mismo mensaje ofrece **Reiniciar servicio compartido** y luego el proyecto se abre solo.

**Reiniciar servicio OpenCode**, en **Solución de problemas**, reinicia de inmediato. Interrumpe el trabajo de todos los clientes conectados y conserva el historial de las sesiones. **Recargar la configuración de OpenCode** también se ejecuta de inmediato; mantiene el proceso, reconstruye las ubicaciones cargadas y cancela las preguntas y permisos pendientes. Planifica una interrupción del trabajo antes de usar cualquiera de estas acciones.

Para un ejecutable WSL, confirma la distribución prevista y el reenvío de localhost de Windows. El ciclo de vida del servicio se ejecuta dentro de Linux; CodeNomad aún debe alcanzar su endpoint loopback desde Windows. Nunca edites el registro/base de datos del servicio ni envíes señales desde Windows a identificadores de proceso Linux adivinados.

## Inicio de sesión, TLS y conectividad directa {#login-and-tls}

| Síntoma | Comprobación y recuperación seguras |
| --- | --- |
| **Volver a iniciar sesión en CodeNomad** | En HTTP de bucle local, introduce tus credenciales y elige **Iniciar sesión**. En una conexión emparejada, [empareja de nuevo](remote-control.md#re-pair). Deja abierta la página para conservar borradores. |
| Servidor inaccesible | Verifica que el backend esté en ejecución y usa su dirección indicada/puerto real. |
| Error de nombre/confianza del certificado | En un navegador, comprueba la IP o el nombre del host contra los SAN del certificado y confía en la CA emisora. En CodeNomad, si cambia el certificado generado fijado, empareja de nuevo con un enlace nuevo. Consulta [CA local generada](remote-access.md#generated-certificates). |
| Conexión directa rechazada | Comprueba las direcciones efectivas de escucha HTTP/HTTPS, el cortafuegos y el enrutamiento. |

Las contraseñas de ejecución deben proporcionarse en cada inicio del backend; una contraseña guardada en configuración persiste. Consulta [seguridad](security.md), [reglas TLS/de escucha](remote-access.md) y [referencia del servidor](server.md).

## Emparejamiento de Control remoto {#pairing}

1. En el anfitrión, crea otro enlace para la conexión original ([Control remoto](remote-control.md#start-and-pair) o [HTTPS directo](remote-control.md#direct-https)). Escanea el QR o abre el enlace en el dispositivo previsto antes de que caduque.
2. Si el cliente muestra **Vincular de nuevo este dispositivo**, empareja desde el anfitrión y selecciona después **Comprobar conexión** en el cliente.

Las credenciales de dispositivo revocadas o caducadas por inactividad requieren emparejar de nuevo. Al cerrar las ventanas de escritorio, el servidor y Control remoto siguen activos; **Archivo → Salir por completo** detiene ambos, y un servicio activado se reanuda en el siguiente inicio de la aplicación. Consulta [Control remoto](remote-control.md) para las superficies exclusivas del anfitrión no disponibles y la revocación.

## Estado de proveedores, plugins y extensiones {#providers-and-addons}

- Un plugin añadido falló o muestra **Sin confirmar** — Comprueba el nombre del paquete, su versión y el acceso al registro desde el equipo de OpenCode. Busca en el registro de OpenCode la referencia de error de la información emergente del plugin. **Sin confirmar** también aparece para un plugin desactivado.
- Falta una extensión instalada — Actívala en la personalización del panel.
- **Cronología completa no disponible** — Elige **Reintentar**.

Consulta [Proveedores](providers.md), [Integraciones](integrations.md) y [Extensiones](extensions.md).

## Historial, solicitudes pendientes y limpieza {#history-and-requests}

La búsqueda en todo el historial no se limita a las filas de transcripción cargadas actualmente. Un filtro de visualización oculta contenido sin eliminarlo; usa [Historial](history.md) para distinguir búsqueda, compactación, limpieza técnica y eliminación.

Para limpieza cancelada o parcial, lee su progreso/comprobantes antes de iniciar otra eliminación. Cancelar no deshace un lote ya enviado. No repares el historial editando la base de datos nativa.

- **No se puede leer el historial: CodeNomad debe ejecutarse en el mismo sistema que OpenCode.** OpenCode se ejecuta en WSL o en otro ordenador: ejecuta CodeNomad en ese mismo sistema.
- **No se puede leer el historial: actualiza CodeNomad para esta versión de OpenCode.** Este OpenCode guarda las conversaciones de una forma que tu CodeNomad no lee: actualiza CodeNomad.

En ambos casos, solo se muestran los últimos mensajes.

## Registros y diagnósticos seguros {#diagnostics}

1. Abre **Configuración → OpenCode → Ver registros de OpenCode**. La ventana muestra hasta 128 KiB del final del registro global del host de ejecución seleccionado. Pulsa **Actualizar** para volver a leerlo.
2. Para más detalle abre **Nivel de logs de OpenCode** en **Configuración → OpenCode**. Para los registros del servidor, consulta la [referencia de la CLI](server.md#cli-reference).
3. Abre **Configuración → Info → Diagnósticos** y usa **Informar de un error**, **Copiar al portapapeles** o **Descargar .txt**.

El detalle de los registros puede exponer rutas, salida y datos de la aplicación. Oculta credenciales, enlaces de emparejamiento, direcciones de red, rutas privadas y contenido de conversaciones antes de compartir registros/capturas. El informe diagnóstico completo incluye rutas/direcciones; el formulario de error rellenado las excluye deliberadamente. Consulta [Informar de un error](support.md#report-a-bug).
