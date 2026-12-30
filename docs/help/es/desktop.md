# Ventanas y datos del escritorio

Cómo usar varias ventanas, cerrar o salir, y gestionar lo que guarda la aplicación de escritorio.

## Ventanas, pestañas y el servicio compartido {#windows-tabs}

Elige **Ventana → Nueva ventana**, o pulsa Ctrl+Mayús+N en Windows, Ctrl+Alt+N en Linux o Cmd+Opción+N en macOS. Para volver a la ventana abierta cuando inicias CodeNomad de nuevo, activa **Configuración → Avanzado → Enfocar la ventana existente en el segundo inicio**.

Cada ventana conserva sus propias pestañas y disposición. Las conversaciones se comparten: cualquier ventana, y el OpenCode de tu terminal, pueden verlas.

### Cerrar o salir {#close-quit}

| Lo que cierras | Qué sigue funcionando |
| --- | --- |
| [Una pestaña de proyecto](projects.md#close-stop) | Sus conversaciones. Si otra ventana muestra la misma conexión del proyecto, su pestaña también se cierra. |
| Una ventana, o **Salir de CodeNomad** | El servidor CodeNomad, con las conversaciones, las Misiones y los teléfonos conectados. |
| **Configuración → Info → Solución de problemas → Detener servidor** | Solo OpenCode. Las Misiones y el acceso desde el teléfono esperan hasta que abras CodeNomad de nuevo, o hasta tu próximo inicio de sesión con [**Iniciar al arrancar**](opencode.md#login-start) activado. |

Los agentes que tienen las herramientas de escritorio de CodeNomad pueden leer y usar sus ventanas, incluida **Configuración**.

## Argumentos de inicio del escritorio {#desktop-cli}

| Argumento | Efecto |
| --- | --- |
| `--new-window` | Abre otra ventana, incluso con **Enfocar la ventana existente en el segundo inicio** activado. |
| `--uninstall` (Windows) | Quita una instalación por usuario. Añade `--quiet` para hacerlo en silencio. |

En PowerShell:

```powershell
& "$env:LOCALAPPDATA\Programs\CodeNomad\CodeNomad.exe" --new-window
```

En el **Destino** de un acceso directo de Windows, omite el `&`. En Linux, añade el argumento después del nombre de la AppImage.

Para abrir proyectos de otros equipos, consulta [servidores guardados](remote-access.md#saved-servers).

## Ajustes y restauración al inicio {#preferences-startup}

**Configuración → General → Restaurar el estado anterior** recupera tus pestañas, conversaciones abiertas, mensajes sin enviar, posiciones de desplazamiento, paneles, ubicación de las ventanas y zoom. Las conversaciones se conservan tanto si está activado como si no.

Al desactivarlo se borran al momento, sin preguntar, las ventanas, pestañas y borradores sin enviar que estaban guardados, y volver a activarlo no los recupera. Guarda antes los borradores importantes de todas las ventanas.

**Borrar el estado de inicio guardado** borra, sin preguntar, las ventanas, pestañas y posiciones guardadas y el historial de las [vistas previas web](browser-sidecars.md#session-browser) cerradas. Guarda antes los borradores importantes sin enviar de todas las ventanas. La configuración de CodeNomad se conserva.

La ventana **Configuración** muestra los ajustes de proyecto de la ventana desde la que la abriste. En un navegador y en el móvil, la configuración aparece dentro de la vista principal.

## Perfiles de datos del escritorio {#data-profiles}

Un perfil de datos mantiene un conjunto aparte de ventanas, pestañas, borradores e inicios de sesión de las vistas previas, por ejemplo para probar algo sin tocar tu entorno habitual.

1. Abre **Configuración → General** y despliega **Perfil de datos**.
2. Selecciona un perfil, o elige **Nuevo perfil** y ponle nombre.
3. Elige **Reiniciar en …** para cambiar ahora. Si no, se abre en el próximo inicio.

| Propio de cada perfil | Compartido por todos los perfiles |
| --- | --- |
| Ventanas y pestañas guardadas, borradores sin enviar | Conversaciones de OpenCode e inicios de sesión de los proveedores |
| Almacenamiento de vistas previas web y SideCars (limitado en macOS, ver abajo) | Configuración de CodeNomad, archivos de proyectos y datos de servidores remotos |

No uses los perfiles para separar cuentas ni como medida de seguridad.

### Elegir un perfil desde fuera de la aplicación {#profile-variables}

Define estas variables antes de iniciar CodeNomad:

- `CODENOMAD_PROFILE` elige el perfil; entonces no puedes elegir uno en **Configuración**. Un nombre no válido impide que CodeNomad arranque.
- `CLI_CONFIG` apunta a otro archivo de configuración de CodeNomad. El predeterminado es `~/.config/codenomad/config.yaml`.

```powershell
$env:CODENOMAD_PROFILE = "review"
```

En macOS, el almacenamiento web lo gestiona macOS fuera del perfil. Antes de macOS 14, todos los perfiles comparten el almacenamiento de las vistas previas web y los SideCars no conservan ninguno.

## Eliminar un perfil guardado {#delete-profiles}

1. Despliega **Perfil de datos** y elige el botón de eliminar de un perfil.
2. Confirma.

Esto elimina para siempre sus borradores, pestañas, disposición y, en Windows y Linux, los inicios de sesión de las vistas previas, así que guarda antes lo que necesites. Las conversaciones de OpenCode y los archivos de los proyectos se quedan. En macOS, los inicios de sesión de las vistas previas y otros datos de sitios web también se quedan.

No puedes eliminar el perfil abierto ni uno en uso: cierra sus ventanas y actualiza la lista. Si algo no se pudo quitar, CodeNomad indica qué queda.

## Zoom y geometría de los paneles {#zoom-panels}

- Haz zoom del 50 % al 200 % con **Ver → Acercar**, **Alejar** y **Tamaño real** (Ctrl +, Ctrl -, Ctrl 0; Cmd en macOS).
- Abre y cierra los paneles laterales con **Panel izquierdo** y **Panel derecho** en las esquinas de la cabecera.
- Cuando una ventana se estrecha, los paneles se cierran y los botones pasan a menús. Un panel acoplado vuelve cuando hay sitio. Tu borrador se conserva.
- Para desplazar una tabla ancha, pasa el puntero por encima y arrastra la barra de abajo.
