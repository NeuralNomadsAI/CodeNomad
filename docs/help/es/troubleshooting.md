# Solución de problemas

## Problemas al iniciar el escritorio {#desktop-launch}

### Cuarentena de macOS {#macos-quarantine}

macOS puede bloquear el primer inicio de una compilación en cuarentena, por ejemplo si Apple no la ha notarizado. Verifica el archivo con la versión oficial antes de permitir que se ejecute.

1. Comprueba el origen de la descarga y la ruta de la aplicación instalada.
2. Si la aplicación está instalada en `/Applications/CodeNomad Rune.app`, retira su atributo de cuarentena:

```sh
xattr -dr com.apple.quarantine "/Applications/CodeNomad Rune.app"
```

3. Vuelve a iniciar. Con el mensaje **Not Opened** también puedes, tras el inicio bloqueado, elegir **Open Anyway** para CodeNomad en **System Settings → Privacy & Security** y confirmar con tu contraseña de administrador.

Esto cambia el atributo de cuarentena de macOS en esa aplicación. No repara una descarga corrupta ni convierte un binario desconocido en fiable.

### Gráficos de Linux y FUSE {#linux-graphics}

Si la AppImage no puede montarse porque FUSE no está disponible, usa el modo de extracción y ejecución (sustituye `x64` por `arm64` en equipos ARM64); consulta [Instalación en Linux](install.md#linux-install):

```sh
./CodeNomad-Rune-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Si la ventana de Linux no se abre o queda en blanco, comprueba los controladores gráficos. En Debian o Ubuntu, instala el cargador Vulkan y los controladores Mesa adecuados (`libvulkan1`, `mesa-vulkan-drivers`). Para diagnosticar el arranque de la GPU, inicia Rune con prioridad a la CPU:

```sh
RUNE_CPU_FIRST=only ./CodeNomad-Rune-linux-x64-<version>.AppImage
```

Las ventanas opacas aptas siguen usando la CPU hasta que un fotograma requiera una función de GPU. Las ventanas transparentes aún pueden usar la GPU. Si `codenomad-rs` no arranca, ejecuta el AppImage en un terminal para leer los errores y comprobar la arquitectura y la versión de glibc.

## Disponibilidad de Git y del espacio de trabajo {#git-and-workspaces}

1. Comprueba Git en el `PATH` de la cuenta del backend, no solo dentro del shell del agente.
2. Instala Git en ese equipo/cuenta si falta y reinicia después el backend de CodeNomad para que herede el entorno actualizado.
3. Reabre/actualiza el espacio de trabajo y comprueba el estado del repositorio.

Las conversaciones limitadas al directorio siguen disponibles sin Git; los controles de worktree y Git no. En Windows, Git instalado solo dentro de WSL no basta para el backend Windows. Una carpeta conocida sin repositorio puede mostrar **Inicializar Git**; que falte el ejecutable de Git es una condición distinta que debe resolverse primero. Consulta [requisitos](install.md#requirements) y [Archivos](files.md).

Si no puede verificarse un worktree propio o la ubicación de una conversación, abre explícitamente su carpeta física en lugar de probar rutas arbitrarias o editar almacenamiento nativo. Forzar la eliminación de un worktree puede destruir archivos sin confirmar; no lo uses para reparar una conexión.

## Entorno de ejecución OpenCode y WSL {#opencode-runtime}

En el diálogo de error de inicio, elige **Abrir Configuración de OpenCode** para comprobar el ejecutable y la versión; para los valores de entorno personalizados, ve a **Avanzado → Variables de entorno**.

1. Abre **Preferencias → OpenCode** y comprueba la tarjeta **Versión de OpenCode** (versión instalada y estado del servicio en ejecución) y después el ejecutable seleccionado en **Binario de OpenCode**.
2. Usa la acción compatible de instalación/actualización si falta el entorno requerido. Mínimo actual: **2.4.2**; versión recomendada/verificada: **2.4.5**.
3. Si la CLI instalada difiere del servicio en ejecución, decide explícitamente si reiniciar el servicio compartido.

**Reiniciar servicio OpenCode** está disponible en **Solución de problemas** y requiere confirmación. Interrumpe el trabajo activo de todos los clientes conectados, pero conserva el historial de sesiones. Recargar la configuración es una acción separada: mantiene el proceso, pero reconstruye las Locations cargadas y cancela preguntas/permisos pendientes. Ninguna es una actualización inofensiva.

Para un ejecutable WSL, confirma la distribución prevista y el reenvío de localhost de Windows. El ciclo de vida del servicio se ejecuta dentro de Linux; CodeNomad aún debe alcanzar su endpoint loopback desde Windows. Nunca edites el registro/base de datos del servicio ni envíes señales desde Windows a identificadores de proceso Linux adivinados.

## Inicio de sesión, TLS y conectividad directa {#login-and-tls}

| Síntoma | Comprobación y recuperación seguras |
| --- | --- |
| **Volver a iniciar sesión en CodeNomad** | En HTTP de bucle local, introduce tus credenciales y elige **Iniciar sesión**. En una conexión emparejada, [empareja de nuevo](remote-control.md#re-pair). Deja abierta la página para conservar borradores. |
| Servidor inaccesible | Verifica que el backend esté en ejecución y usa su dirección indicada/puerto real. |
| Error de nombre/confianza del certificado | Comprueba que los SAN del certificado cubran la dirección anunciada. En el navegador, confía en la CA prevista. Las aplicaciones nativas ignoran las CA del dispositivo: usa un certificado de confianza pública para esa dirección o el túnel. Consulta la [CA local generada](remote-access.md#generated-certificates). |
| Conexión directa rechazada | Comprueba las direcciones efectivas de escucha HTTP/HTTPS, el cortafuegos y el enrutamiento. |

Las contraseñas de ejecución deben proporcionarse en cada inicio del backend; una contraseña guardada en configuración persiste. Consulta [seguridad](security.md), [reglas TLS/de escucha](remote-access.md) y [referencia del servidor](server.md).

## Emparejamiento de Control remoto {#pairing}

1. En el anfitrión, abre **Configuración → Acceso remoto** y comprueba que Control remoto esté en ejecución.
2. Crea un enlace de emparejamiento nuevo y ábrelo en el dispositivo previsto antes de que caduque.
3. Si el cliente muestra **Vincular de nuevo este dispositivo**, empareja desde el anfitrión y selecciona después **Comprobar conexión** en el cliente.

Los enlaces de emparejamiento son de un solo uso y corta duración; la contraseña de acceso directo no los sustituye. Las credenciales de dispositivo revocadas o caducadas por inactividad requieren emparejar de nuevo. Cerrar la última ventana de escritorio detiene su backend y, por tanto, Control remoto; un servicio activado se reanuda en el siguiente inicio de la aplicación. Consulta [Control remoto](remote-control.md) para las superficies exclusivas del anfitrión no disponibles y la revocación.

## Estado de proveedores, plugins y extensiones {#providers-and-addons}

- Un plugin añadido falló o muestra **Sin confirmar** — Comprueba el nombre del paquete, su versión y el acceso al registro desde el equipo de OpenCode. Busca en el registro de OpenCode la referencia de error de la información emergente del plugin. **Sin confirmar** también aparece para un plugin desactivado.
- Falta una extensión instalada — Actívala en la personalización del panel. La instalación/reemplazo la deja desactivada hasta que la actives explícitamente y apruebes el consentimiento requerido.
- **Cronología completa no disponible** — Consulta el error de carga de `codenomad-session-pruning` en el registro de OpenCode.

Consulta [Proveedores](providers.md), [Integraciones](integrations.md) y [Extensiones](extensions.md).

## Historial, solicitudes pendientes y limpieza {#history-and-requests}

La búsqueda en todo el historial no se limita a las filas de transcripción cargadas actualmente. Un filtro de visualización oculta contenido sin eliminarlo; usa [Historial](history.md) para distinguir búsqueda, compactación, limpieza técnica y eliminación.

Para limpieza cancelada o parcial, lee su progreso/comprobantes antes de iniciar otra eliminación. Cancelar no deshace un lote ya enviado. No repares el historial editando la base de datos nativa.

## Registros y diagnósticos seguros {#diagnostics}

1. En el host, abre **Configuración → OpenCode → Ver registros de OpenCode**. La ventana muestra hasta 128 KiB del final del registro global del host de ejecución seleccionado. Pulsa **Actualizar** para volver a leerlo.
2. Para más detalle abre **Nivel de logs de OpenCode** en **Preferencias → OpenCode**. Para los registros del servidor, consulta la [referencia de la CLI](server.md#cli-reference).
3. Abre **Configuración → Info → Diagnósticos** y usa **Informar de un error**, **Copiar al portapapeles** o **Descargar .txt**.

El detalle de los registros puede exponer rutas, salida y datos de la aplicación. Oculta credenciales, enlaces de emparejamiento, direcciones de red, rutas privadas y contenido de conversaciones antes de compartir registros/capturas. El informe diagnóstico completo incluye rutas/direcciones; el formulario de error rellenado las excluye deliberadamente. Consulta [Informar de un error](support.md#report-a-bug).
