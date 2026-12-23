# Servidor independiente

Ejecuta `codenomad-rs` donde estén tus proyectos y herramientas y conéctate desde un espacio de trabajo de navegador WebAssembly, la aplicación de Android o iOS, o un cliente de escritorio.

El acceso desde navegador y móvil no traslada la ejecución fuera del anfitrión.

## Preparar el equipo anfitrión {#prerequisites}

1. Extrae el archivo completo del servidor o [compílalo desde el código fuente](support.md#build-from-source) y coloca `public/` (interfaz WebAssembly) y `plugins/` (complementos incluidos de OpenCode) junto a `codenomad-rs`. No se requiere ningún entorno Node.js en el anfitrión para ejecutar `codenomad-rs`.
2. Pon Git en el **PATH del proceso del backend**. Git solo dentro de WSL no satisface a un backend Windows.
3. Instala o selecciona OpenCode: **2.4.2** es el mínimo requerido (**2.6.7** recomendada). Consulta [configuración de OpenCode](opencode.md).
4. Elige la carpeta desde la que iniciar el servidor o pasa `--workspace-root` explícitamente.

Sin Git, las conversaciones siguen disponibles solo en la carpeta física abierta explícitamente; las operaciones Git y worktree fallan. Instala Git y reinicia el backend tras cambiar PATH. Una raíz de espacio de trabajo limita la apertura/exploración, no la ejecución del agente: consulta [Seguridad](security.md).

## Ejecutar o instalar {#run}

Para usar un servidor sin pantalla con dispositivos emparejados, consulta [Control remoto](remote-control.md#headless-server) o [Servidor sin pantalla en una red local](remote-access.md#headless-local-network).

Desde tu directorio de trabajo, inicia el binario extraído mediante su ruta completa con un token local de inicialización de un solo uso. Sustituye la ruta de ejemplo; en Windows PowerShell, usa `& "C:\path\to\codenomad-rs.exe"`:

```sh
"/path/to/codenomad-rs" serve --generate-token
```

De forma predeterminada, `codenomad-rs` sirve el paquete de interfaz WebAssembly desde `public/` junto al binario (o desde `Contents/Resources/public` dentro de un paquete `.app` de macOS). Pasa `--ui-dir <path>` para señalar otro directorio de paquete de interfaz.

1. Abre `<Local Connection URL>/auth/token#<token>` en un navegador del equipo anfitrión. Usa la **Local Connection URL** indicada y sustituye `<token>` por el valor que aparece después de `CODENOMAD_BOOTSTRAP_TOKEN:`. Después, [guarda una contraseña persistente del servidor](security.md).
2. En inicios posteriores, omite `--generate-token`; como alternativa, proporciona `CODENOMAD_SERVER_PASSWORD` en cada inicio.
3. Usa la misma ruta al binario con `--help` para consultar sus opciones.

`codenomad-rs` se ejecuta en primer plano. Cerrar la terminal o enviar Ctrl+C detiene ese backend y su conexión de Control remoto. Para disponibilidad desatendida, ejecuta el mismo comando bajo el gestor de procesos/servicios del sistema operativo con configuración, directorio de trabajo, entorno y política de reinicio explícitos. No pongas secretos en registros de servicio ni en un archivo público de unidad.

Al cerrar el navegador, el backend independiente sigue en ejecución. Al cerrar una pestaña de proyecto, se desvincula de inmediato y CodeNomad intenta eliminar en segundo plano su registro de espacio de trabajo en el servidor. **Restaurar el estado anterior** vuelve a abrir las pestañas a partir del estado guardado en el cliente. Al salir de la página del navegador, CodeNomad puede guardar ese estado y enviar en segundo plano solicitudes para eliminar registros antiguos. Las sesiones de OpenCode continúan aunque se apague el backend de CodeNomad. Las funciones que dependen del backend no están disponibles hasta que vuelva CodeNomad; consulta [Misiones](missions.md) para conocer el ciclo de vida independiente de la programación nativa.

## Direcciones y puertos {#addresses}

Al iniciar se indican **Local Connection URL** y **Remote Connection URL**. En modo solo HTTP, **Remote Connection URL** es un alias `localhost` para el listener de bucle local. Usa el esquema y el puerto indicados. Las direcciones de bucle local solo son accesibles en el anfitrión; las direcciones LAN requieren enrutamiento y acceso a través del cortafuegos.

HTTPS prefiere el puerto **9898**. El listener HTTP privado usa un puerto asignado por el sistema operativo de forma predeterminada y solo prefiere **9899** si activas HTTP explícitamente. Si el puerto preferido está ocupado y no has indicado otro, el sistema operativo asigna uno. Si indicas un puerto distinto de cero, no se usa otro como alternativa; `0` solicita un puerto asignado por el sistema operativo. Los puertos aceptan enteros de 0 a 65535.

Consulta [Acceso remoto directo](remote-access.md) para configurar la escucha, los certificados y la vinculación de otro dispositivo. Para acceder sin abrir un puerto de entrada, usa el [Control remoto](remote-control.md).

## Referencia de la CLI pública {#cli-reference}

¿Inicias la aplicación de escritorio (`CodeNomad`)? Consulta [Argumentos de inicio de escritorio](desktop.md#desktop-cli) para `--new-window`, perfiles de escritorio y ejemplos de ejecutables. Esta tabla corresponde al binario del servidor independiente `codenomad-rs`.

Las opciones prevalecen sobre sus equivalentes del entorno. Las opciones con valor aceptan `--flag <value>` o `--flag=<value>`; los interruptores no toman valor. Los valores HTTPS/HTTP reconocen `1`, `true`, `yes`, `y` y `on` como activados, sin distinguir mayúsculas; usa `true`/`false` explícitos para mayor claridad.

**Las variables de entorno booleanas estrictas** (`CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` y `CODENOMAD_SKIP_AUTH`) activan sus interruptores con `1`, `true`, `yes` u `on`, sin distinguir mayúsculas y minúsculas e ignorando los espacios alrededor. `0`, `false`, `no`, `off`, los valores vacíos o solo con espacios y las variables sin definir dejan los interruptores desactivados. Cualquier otro valor impide que el servidor arranque, incluso con la opción CLI correspondiente. Una opción CLI activa su interruptor aunque haya un valor válido de desactivación; en caso contrario, se aplican los valores predeterminados `false` de abajo.

| Opción o comando | Entorno | Valor predeterminado y efecto |
| --- | --- | --- |
| `-h, --help` | — | Mostrar la ayuda y salir. |
| `-v, --version` | — | Mostrar la versión del servidor y salir. |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`; `localhost` se normaliza a loopback IPv4. Debe ser una dirección IP; se rechazan los identificadores de zona IPv6. HTTP siempre escucha solo en `127.0.0.1`. |
| `--https <enabled>` | `CLI_HTTPS` | `true`; listener HTTPS. Debe estar activado al menos uno de los dos protocolos, HTTPS o HTTP. |
| `--http <enabled>` | `CLI_HTTP` | `false`, o `true` con `--http-port`; usa `true` para poder elegir el puerto HTTP de bucle local. De lo contrario, el sistema operativo asigna un puerto al listener privado. |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898` preferido; `0` automático. |
| `--http-port <number>` | `CLI_HTTP_PORT` | Fija el puerto HTTP de bucle local y activa HTTP, salvo con `--http=false`; `9899` es el preferido y `0` lo asigna automáticamente. Un valor no válido impide el inicio incluso con `--http=false`. |
| `--tls-key <path>` | `CLI_TLS_KEY` | Sin definir; clave privada PEM, requiere `--tls-cert`. |
| `--tls-cert <path>` | `CLI_TLS_CERT` | Sin definir; certificado PEM, requiere `--tls-key`. |
| `--tls-ca <path>` | `CLI_TLS_CA` | Sin definir; cadena CA PEM opcional para certificados proporcionados. |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | Sin definir; nombres DNS/IP adicionales separados por comas para certificados generados. |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | Directorio de trabajo del proceso; directorio absoluto local usado como raíz para abrir espacios de trabajo. |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`; permite explorar todo el sistema de archivos. No es un ajuste de aislamiento del agente. |
| `--config <path>` | `CLI_CONFIG` | Predeterminado activo resuelto: `~/.config/codenomad/config.yaml`. Acepta un directorio o archivo YAML para una ubicación explícita. |
| `--log-level <level>` | `CLI_LOG_LEVEL` | Nivel mínimo del registro del servidor: `trace`, `debug`, `info` (predeterminado), `warn`, `error`. |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | Archivo de registro del servidor; por defecto, `logs/server.log` dentro del directorio de configuración. `stdout` desactiva el registro en archivo. |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`; usuario de autenticación de ejecución. Un archivo de autenticación almacenado conserva su usuario guardado si ninguna contraseña de ejecución lo sustituye. |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | Sin definir; contraseña solo de ejecución, prevalece sobre el archivo de autenticación gestionado. |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`; los caracteres distintos de letras, dígitos, `_` y `-` se convierten en `_`. |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`; muestra un token de inicialización local de un uso y 60 segundos. |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`; inicia Control remoto sin necesidad de contraseña. Muestra un enlace de emparejamiento de un solo uso y un código QR cuando la salida estándar está conectada a una terminal. |
| `pair [--address <address>] [--config <path>]` | `CLI_CONFIG` | Muestra un nuevo enlace de emparejamiento de un solo uso y un código QR en una terminal del equipo donde se ejecuta el servidor, con el mismo usuario. Usa el túnel de Control remoto activo por defecto, o la dirección HTTPS directa recomendada si no hay túnel; `--address` elige una dirección HTTPS directa y fuerza el emparejamiento directo aunque haya un túnel activo. Usa la misma configuración que `serve`. |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | Muestra un enlace de invitación de túnel de un solo uso y un código QR en una terminal. Por defecto: 7 días; intervalo: 1–30. |
| `pair --invites` | `CLI_CONFIG` | Lista los nombres, las fechas de creación y caducidad, el estado y el último uso de las invitaciones. |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | Revoca una invitación. Añade `--with-devices` para revocar también el acceso del dispositivo que se emparejó con ella. |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`; omite la autenticación por contraseña solo en HTTP de bucle local. HTTPS directo y OpenTunnel siguen requiriendo un dispositivo emparejado. Consulta [Seguridad](security.md). |
| `--ui-dir <path>` | `CLI_UI_DIR` | `public/` junto al binario (o `Contents/Resources/public` en un paquete `.app` de macOS); un valor explícito sirve ese paquete de interfaz WebAssembly. |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | Sin definir; sirve de proxy para la interfaz mediante el listener HTTP local. Para desarrollo, usa `--https=false --http=true`; el listener HTTPS no sirve de proxy para la interfaz de desarrollo. |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | Aceptadas por compatibilidad de CLI; `codenomad-rs` sirve directamente su interfaz integrada o la indicada en `--ui-dir`. |

`codenomad-rs` no admite `--launch` (`CLI_LAUNCH`) y termina con un error si se pasa. Usa `--upgrade [stable|preview|alpha]` (o `codenomad-rs upgrade [stable|preview|alpha] [--check]`) con un servidor extraído de un archivo portátil. La actualización reemplaza el binario, `public/` y `plugins/` en el directorio del binario. Puedes usar `--check` con el servidor en ejecución. Detén el servidor antes de aplicar la actualización y vuelve a iniciarlo después. Ambos modos requieren la clave pública de actualización incorporada al compilar (`TAURI_UPDATER_PUBKEY`); una compilación desde el código fuente o una Preview sin firmar que carezca de la clave termina antes de comprobar si hay actualizaciones. Las versiones estables requieren la firma separada del manifiesto `latest-rune.json.sig`; en las versiones preliminares se verifica si está presente. La firma del archivo se verifica antes de instalar en todos los canales.

### Entorno adicional de despliegue {#deployment-environment}

| Variable | Valor predeterminado y ámbito |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | `NeuralNomadsAI/CodeNomad`; repositorio consultado para ofertas de versiones. |
| `CODENOMAD_REMOTE_CONTROL_API` | Sin definir: API alojada de OpenTunnel. Establece un origen `http`/`https` para un despliegue de relé autoalojado. |
| `CODENOMAD_REMOTE_CONTROL` | Sin definir o vacía: no hay política de administrador. `disabled` desactiva el control remoto ([política](remote-control.md#administrator-policy)); se ignoran las mayúsculas y los espacios al principio y al final. Los demás valores, incluidos los que solo contienen espacios en blanco, impiden el inicio. |
| `CODENOMAD_LOCKED_HOST` | Sin definir o vacía: no fija la dirección; si solo contiene espacios en blanco, impide el inicio. La dirección fijada prevalece sobre `--host`, `CLI_HOST` y el interruptor de escucha ([política](remote-access.md#administrator-policy)). HTTP permanece en `127.0.0.1`; una dirección fijada que no sea de bucle local, como `0.0.0.0`, impide que el servidor independiente se inicie en modo solo HTTP. |
| `CODENOMAD_ALLOWED_ORIGINS` | Orígenes HTTP(S) exactos separados por comas; las entradas no válidas impiden el inicio. Solo las entradas HTTPS aptas añaden direcciones de vinculación. Consulta [Orígenes permitidos](remote-access.md#upgrading). |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | Enteros positivos en segundos para la caducidad de sesiones directas (valores predeterminados: `86400` por inactividad, `604800` absoluto). |
| `NODE_EXTRA_CA_CERTS` | Archivo CA PEM adicional opcional cargado para la verificación HTTPS ascendente de SideCars y pasado al iniciar un daemon OpenCode ausente. No cambia un daemon ya en ejecución. |

## Configuración y propiedad del almacenamiento {#storage}

Las rutas predeterminadas siguientes usan el directorio personal del usuario del backend. Un directorio `--config` explícito cambia la base de configuración; un nombre de archivo YAML selecciona ese archivo con estado/almacenamiento hermanos. Usa una identidad de configuración deliberada para un despliegue y protege todo el directorio con permisos del sistema operativo.

| Propietario/datos | Ubicación predeterminada o regla |
| --- | --- |
| Preferencias estables de CodeNomad | `~/.config/codenomad/config.yaml` |
| Estado mutable de CodeNomad | `~/.config/codenomad/state.yaml` |
| Metadatos de instancias de CodeNomad | `~/.config/codenomad/instances/` |
| Hash de contraseña | `auth.json` junto a la configuración YAML activa; gestionado por la aplicación. |
| Certificados TLS generados y claves privadas | `tls/` bajo la base de configuración. |
| Ruta de Control remoto, elección de activación y hashes de dispositivos | `remote-control-devices.json` bajo la base de configuración. |
| Registro y carpetas de espacios de trabajo temporales | `temporary-workspaces.json` y `temporary-workspaces/` bajo esa base. |
| Extensiones de panel HTML instaladas y comprobantes de permisos | `panel-extensions.json` y `permission-receipts/` bajo esa base. |
| Conversaciones OpenCode, mensajes, registro de servicio y conexiones de proveedores | Almacenamiento global propio de OpenCode en el equipo de ejecución, no el directorio de instancias de CodeNomad. |
| Estado de restauración de escritorio | `<localData>/CodeNomad/rune/` (`%LOCALAPPDATA%\CodeNomad\rune` en Windows, `~/Library/Application Support/CodeNomad/rune` en macOS, `~/.local/share/CodeNomad/rune` en Linux); consulta [Escritorio](desktop.md) para el ámbito de perfil/ventana. |

El entorno de inicio solo afecta a un daemon recién iniciado. Por separado, el entorno completo de sesión configurado se aplica antes de cada mensaje, comando personalizado o solicitud shell de sesión, no al simplemente ver o editar preferencias. Consulta [configuración de OpenCode](opencode.md).

## Eventos y reconexiones {#events}

Reconectar no autoriza a repetir un envío, eliminación, respuesta u otra modificación cuya respuesta se perdió. Comprueba primero el estado resultante. Las solicitudes pendientes conocidas y los borradores se conservan cuando la recuperación es incompleta; consulta [Permisos](permissions.md) y [Solución de problemas](troubleshooting.md).

## Mantenimiento y actualizaciones {#maintenance}

Usa un directorio distinto para `--config` si quieres aislar los datos de CodeNomad. Los archivos YAML con nombres distintos en el mismo directorio comparten `state.yaml`, `instances/`, `auth.json` y `remote-control-devices.json`. El almacenamiento de OpenCode sigue siendo compartido. **Configuración → Info → Actualizaciones → Canal de actualizaciones** controla las actualizaciones ofrecidas en la aplicación. El comando independiente `upgrade` usa primero su argumento de canal, después un valor válido de `CODENOMAD_UPDATE_FEED` y, por último, la etiqueta de la versión instalada.

Para actualizar manualmente un servidor portátil, detén el proceso en ejecución. Reemplaza juntos el binario `codenomad-rs` y sus directorios `public/` y `plugins/` con los de la misma versión, o vuelve a generar los tres a partir de la misma revisión del código fuente. Vuelve a iniciar el servidor con la configuración y las opciones previstas. El servicio compartido de OpenCode sigue funcionando con su versión actual. Para una [instalación firmada como servicio de usuario](../../../packages/server-rs/install/README.md), sigue el procedimiento de actualización del servicio, que instala las versiones en paralelo. Conserva intactas la versión activa y la de reversión: no apliques actualizaciones in situ ni reemplaces archivos manualmente en esos directorios.

Consulta [Actualizaciones](updates.md) para mantenimiento de escritorio y Android, [Compilar desde el código fuente](support.md#build-from-source) para comandos de compilación y [Proveedores](providers.md) para el uso de planes de proveedores.
