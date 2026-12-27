# Solución de problemas

Busca el mensaje o el síntoma y sigue los pasos.

## Una carpeta no se abre {#opencode-runtime}

### Error al abrir · Revisa carpeta o sesión {#opening-failed}

1. Comprueba que la carpeta sigue existiendo en el equipo que ejecuta CodeNomad.
2. Comprueba que OpenCode está instalado: en **Configuración → OpenCode**, elige **Instalar e iniciar OpenCode** si se ofrece.

Si OpenCode no está instalado, al abrir un proyecto se indica y se ofrece **Abrir Configuración de OpenCode**. Elige allí **Instalar e iniciar OpenCode** y luego el proyecto se abre solo.

### Actualización de OpenCode necesaria · instalada {version}, mínima {minimum} {#opencode-update-required}

Elige **Abrir Configuración de OpenCode**, actualiza OpenCode y pulsa **Reintentar**. Consulta [Configurar OpenCode](opencode.md).

### OpenCode sigue sin responder {#opencode-service}

1. En **Configuración → OpenCode**, elige **Comprobar estado y actualizaciones**.
2. Elige **Conectar y continuar** o **Reiniciar servicio compartido**, el que se ofrezca.

Un [reinicio interrumpe el trabajo en todas las aplicaciones conectadas](opencode.md#maintenance).

En Windows, CodeNomad no puede ejecutar un OpenCode instalado en WSL: [ejecuta CodeNomad dentro de WSL](opencode.md#execution-host) o instala OpenCode en Windows.

## Falta Git {#git-and-workspaces}

**Git no está disponible para CodeNomad.** [Instala Git](install.md#requirements) en el equipo que tiene tus carpetas, elige **Archivo → Salir por completo** y vuelve a abrir CodeNomad. En Windows, un Git instalado solo en WSL no cuenta.

**Esta carpeta no es un repositorio Git.** Elige [**Inicializar Git**](files.md#initialize-git) si quieres worktrees, cambios y commits. Las conversaciones funcionan sin él.

Si un worktree no se puede abrir, abre directamente su carpeta. No fuerces su eliminación para arreglarlo: perderías sus archivos sin commit.

## Inicio de sesión y conexión {#login-and-tls}

| Qué ves | Qué hacer |
| --- | --- |
| **Error de conexión · Revisa dirección y contraseña** | Comprueba la dirección y la contraseña del servidor, y que el servidor está en marcha. |
| **No se puede conectar con el servidor de este equipo · Elige Archivo → Salir por completo y vuelve a abrir CodeNomad** | Haz lo que indica. El siguiente arranque puede tardar hasta un minuto. Si el mensaje vuelve, reinicia el equipo. |
| **Volver a iniciar sesión en CodeNomad** | Escribe el usuario y la contraseña y pulsa **Iniciar sesión**. Deja la página abierta para conservar tus borradores. |
| **Vincular de nuevo este dispositivo** | Consulta [emparejamiento](#pairing). |
| **Instancia desconectada** | Elige **Cerrar pestaña**, comprueba el servidor y vuelve a abrir la carpeta. |
| Error de nombre o de confianza del certificado | Compara la dirección con el certificado y confía en su emisor. Si se ha sustituido la clave del certificado generado por CodeNomad, vuelve a emparejar. Consulta [certificados](remote-access.md#generated-certificates). |
| Conexión rechazada | Comprueba la dirección, el puerto, el ajuste HTTP o HTTPS y el cortafuegos. |

## Emparejamiento del Control remoto {#pairing}

1. En el equipo que ejecuta CodeNomad, [crea un enlace nuevo](remote-control.md#start-and-pair).
2. Ábrelo, o escanea su código QR, en el otro dispositivo antes de que caduque. Cada enlace sirve una vez.
3. Elige **Comprobar conexión**.

Un dispositivo revocado o sin usar demasiado tiempo debe [emparejarse de nuevo](remote-control.md#re-pair).

## La aplicación no arranca {#desktop-launch}

### Cuarentena de macOS {#macos-quarantine}

macOS puede bloquear la primera vez una compilación descargada. Comprueba que viene de la versión oficial antes de permitirla.

Tras el mensaje **No se ha abierto**, abre **Ajustes del Sistema → Privacidad y seguridad**, elige **Abrir igualmente** para CodeNomad y confirma. O quita la marca de cuarentena:

```sh
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

Esto no repara una descarga dañada ni vuelve seguro un archivo desconocido.

### Gráficos y FUSE en Linux {#linux-graphics}

Sin FUSE, ejecuta la AppImage así (usa `arm64` en equipos ARM):

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Si la ventana no se abre o se queda en blanco, revisa tus controladores gráficos (en Debian o Ubuntu, `libvulkan1` y `mesa-vulkan-drivers`), o prueba a dibujar sin la tarjeta gráfica:

```sh
RUNE_CPU_FIRST=only ./CodeNomad-linux-x64-<version>.AppImage
```

Inicia la AppImage desde un terminal para leer los errores. Comprueba que el archivo corresponde a tu procesador. Consulta [Instalar en Linux](install.md#linux-install).

## CodeNomad dejó de funcionar en el navegador {#web-crash}

**CodeNomad dejó de funcionar** significa que la interfaz web ha fallado. Elige **Recargar**: el trabajo en curso continúa en el servidor. Si vuelve a ocurrir, comunícalo con el error que aparece debajo del mensaje. Consulta [Registros y diagnóstico](#diagnostics).

## Falta un plugin, una extensión o la línea de tiempo {#providers-and-addons}

| Qué ves | Qué hacer |
| --- | --- |
| Un plugin que añadiste falló o muestra **Sin confirmar** | Comprueba su nombre, versión y acceso al registro desde el equipo que ejecuta OpenCode, y busca en el registro la referencia de su etiqueta emergente. **Sin confirmar** aparece también en un plugin desactivado. |
| Falta una extensión instalada | Actívala en la [personalización de paneles](extensions.md). |
| **Línea de tiempo completa no disponible** | Elige **Reintentar**. |

Consulta también [Proveedores](providers.md) e [Integraciones](integrations.md).

## No se puede leer el historial {#history-and-requests}

- **No se puede leer el historial: CodeNomad debe ejecutarse en el mismo sistema que OpenCode.** Ejecuta CodeNomad en el mismo sistema, por ejemplo dentro de WSL.
- **No se puede leer el historial: actualiza CodeNomad para esta versión de OpenCode.** [Actualiza CodeNomad](updates.md).

Mientras tanto, solo se muestran los últimos mensajes.

Si una limpieza se canceló o se hizo solo en parte, lee su progreso antes de empezar otra: cancelar no deshace lo que ya se ha enviado. Nunca edites la base de datos de OpenCode. Consulta [Historial](history.md).

## Registros y diagnósticos seguros {#diagnostics}

- **Configuración → OpenCode → Ver registros de OpenCode** muestra el final del registro. **Nivel de logs de OpenCode** registra más detalle.
- **Configuración → Info → Diagnósticos** ofrece **Informar de un error**, **Copiar al portapapeles** y **Descargar .txt**.

Antes de compartir registros o un informe, quita contraseñas, enlaces de emparejamiento, direcciones de red, rutas privadas y texto de las conversaciones. Consulta [Informar de un error](support.md#report-a-bug).
