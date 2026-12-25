# Servidor independiente

Ejecuta CodeNomad en una máquina sin la aplicación de escritorio, como un servidor doméstico, y úsalo desde un navegador, un teléfono o la aplicación de escritorio. Tus proyectos y agentes se quedan en esa máquina.

## Ejecutar o instalar {#run}

1. [Instala el servidor](download.md#standalone-server) y comprueba [lo que necesita](#prerequisites).
2. Ve a la carpeta que contiene tus proyectos y arráncalo:

```sh
codenomad-rs serve --remote-control
```

3. Abre en tu teléfono o equipo el enlace de emparejamiento que muestra.

Esto usa el [Control remoto](remote-control.md#headless-server): sin contraseña y sin puertos abiertos. Ejecuta `codenomad-rs --help` para ver todas las opciones. Si `codenomad-rs` no está en tu `PATH`, arráncalo con su ruta completa.

### Usar un navegador en la misma máquina {#local-browser}

```sh
codenomad-rs serve --generate-token
```

Después [define una contraseña](security.md#bootstrap) con el token mostrado. En los siguientes arranques, omite `--generate-token`, o define `CODENOMAD_SERVER_PASSWORD` cada vez.

### Usar tu propia red {#local-network}

Sin `--remote-control`, el servidor necesita una contraseña: [guarda una](security.md#bootstrap) o define `CODENOMAD_SERVER_PASSWORD`. Después, con la dirección IP de tu servidor:

```sh
codenomad-rs serve --host 0.0.0.0 --tlsSANs 192.0.2.10
```

A continuación, [empareja un dispositivo](remote-access.md#headless-local-network).

### Mantenerlo en marcha {#keep-running}

Cerrar un navegador deja el servidor en marcha. Cerrar su terminal o pulsar Ctrl+C lo detiene, y con él el control remoto. Para que funcione sin supervisión, usa el gestor de servicios de tu sistema, y no dejes contraseñas en los registros ni en archivos de servicio públicos.

Las conversaciones continúan en OpenCode mientras CodeNomad está detenido, pero sus funciones propias esperan a que vuelva. Consulta [Misiones](missions.md) para el trabajo programado.

## Preparar el equipo anfitrión {#prerequisites}

- OpenCode 2.6.7 o posterior. Consulta [Configurar OpenCode](opencode.md).
- Git en el `PATH` del servidor. En Windows, un Git dentro de WSL no basta.
- La carpeta `public/` junto al programa. El archivo descargado la incluye; si [compilas desde el código fuente](support.md#build-from-source), ponla ahí.

No hace falta Node.js. Sin Git, solo puedes usar conversaciones en la carpeta que abriste, y las acciones de Git y de worktrees fallan. Reinicia el servidor después de cambiar `PATH`.

`--workspace-root` limita qué carpetas puedes abrir, no lo que [pueden hacer los agentes](security.md#host-boundary).

## Direcciones y puertos {#addresses}

Al arrancar, el servidor muestra su Local Connection URL y, si la hay, su Remote Connection URL. Úsalas tal como aparecen: una dirección con `127.0.0.1` o `localhost` solo funciona en el propio servidor.

HTTPS usa el puerto 9898 y HTTP, cuando lo activas, el 9899. Si ese puerto está ocupado, se usa uno libre. Un puerto que definas tú debe estar libre; `0` elige uno libre.

Para abrir el servidor a otros dispositivos, consulta [Acceso remoto directo](remote-access.md).

## Mantenimiento y actualizaciones {#maintenance}

En un servidor instalado desde el archivo:

```sh
codenomad-rs upgrade --check
codenomad-rs upgrade
```

`--check` solo comprueba, y funciona con el servidor en marcha. Detén el servidor antes de actualizar y vuelve a arrancarlo después. La actualización comprueba la firma de la descarga y sustituye el programa y su carpeta `public/`.

Para sustituir los archivos tú mismo, consulta [Actualizaciones](updates.md). OpenCode sigue funcionando con su versión actual.

### Detalles y límites {#upgrade-details}

- Añade `stable`, `preview` o `alpha` para elegir el canal. Sin ellos, se aplica `CODENOMAD_UPDATE_FEED` y, si no, el canal de tu versión instalada. `--upgrade` hace lo mismo que `upgrade`.
- Un servidor compilado desde el código fuente, o una versión preliminar sin firma, no puede actualizarse a sí mismo. Un servidor que pertenece a la aplicación de escritorio se actualiza con ella.
- Una [instalación como servicio firmado](../../../packages/server-rs/install/README.md) mantiene las versiones una junto a otra: sigue su procedimiento, y nunca actualices ni sustituyas sobre la marcha la versión activa o la de reversión.
- Para separar dos servidores, da a cada uno su propia carpeta con `--config`. Los archivos de una misma carpeta comparten estado, contraseña y dispositivos emparejados. Los datos de OpenCode se comparten en todos los casos.

## Referencia de la CLI pública {#cli-reference}

Para la aplicación de escritorio, consulta [Argumentos de inicio del escritorio](desktop.md#desktop-cli).

Una opción prevalece sobre su variable de entorno. Escribe los valores como `--flag <value>` o `--flag=<value>`; los interruptores no llevan valor.

| Opción o comando | Entorno | Valor predeterminado y efecto |
| --- | --- | --- |
| `-h, --help` | | Muestra la ayuda. |
| `-v, --version` | | Muestra la versión. |
| `--host <host>` | `CLI_HOST` | `127.0.0.1`. Una dirección IP o `localhost`. HTTP se queda en `127.0.0.1`. |
| `--https <enabled>` | `CLI_HTTPS` | `true`. HTTPS o HTTP debe estar activado. |
| `--http <enabled>` | `CLI_HTTP` | `false`, o `true` con `--http-port`. |
| `--https-port <number>` | `CLI_HTTPS_PORT` | `9898`; `0` elige un puerto libre. |
| `--http-port <number>` | `CLI_HTTP_PORT` | `9899`; activa HTTP salvo con `--http=false`; `0` elige un puerto libre. |
| `--tls-key <path>` | `CLI_TLS_KEY` | Tu clave privada PEM; requiere `--tls-cert`. |
| `--tls-cert <path>` | `CLI_TLS_CERT` | Tu certificado PEM; requiere `--tls-key`. |
| `--tls-ca <path>` | `CLI_TLS_CA` | Cadena PEM opcional. |
| `--tlsSANs <list>` | `CLI_TLS_SANS` | Nombres o IP adicionales para el certificado generado, separados por comas. |
| `--workspace-root <path>` | `CLI_WORKSPACE_ROOT` | Carpeta actual. Raíz para abrir proyectos. |
| `--unrestricted-root` | `CLI_UNRESTRICTED_ROOT` | `false`. Permite explorar todo el disco. |
| `--config <path>` | `CLI_CONFIG` | `~/.config/codenomad/config.yaml`. Una carpeta o un archivo YAML. |
| `--log-level <level>` | `CLI_LOG_LEVEL` | `trace`, `debug`, `info` (predeterminado), `warn` o `error`. |
| `--log-destination <path>` | `CLI_LOG_DESTINATION` | `logs/server.log` en la carpeta de configuración; `stdout` no escribe ningún archivo. |
| `--username <username>` | `CODENOMAD_SERVER_USERNAME` | `codenomad`. Una contraseña guardada conserva su propio nombre de usuario. |
| `--password <password>` | `CODENOMAD_SERVER_PASSWORD` | Contraseña solo para esta ejecución; prevalece sobre la guardada. |
| `--auth-cookie-name <name>` | `CODENOMAD_AUTH_COOKIE_NAME` | `codenomad_session`. Los caracteres que no son letras, dígitos, `_` o `-` pasan a ser `_`. |
| `--generate-token` | `CODENOMAD_GENERATE_TOKEN` | `false`. Muestra un token de inicio de sesión, válido una vez durante 60 segundos. |
| `--remote-control` | `CLI_REMOTE_CONTROL` | `false`. Inicia el control remoto, sin exigir contraseña. |
| `--dangerously-skip-auth` | `CODENOMAD_SKIP_AUTH` | `false`. Quita la contraseña: lee antes [el riesgo](security.md#transport). |
| `--ui-dir <path>` | `CLI_UI_DIR` | `public/` junto al programa (`Contents/Resources/public` en una `.app` de macOS). |
| `--ui-dev-server <url>` | `CLI_UI_DEV_SERVER` | Para desarrollo: sirve la interfaz como proxy por HTTP local (`--https=false --http=true`). |
| `--ui-no-update`, `--ui-auto-update <enabled>`, `--ui-manifest-url <url>` | `CLI_UI_NO_UPDATE`, `CLI_UI_AUTO_UPDATE`, `CLI_UI_MANIFEST_URL` | Se aceptan, sin efecto. |
| `upgrade [stable\|preview\|alpha] [--check]` | `CODENOMAD_UPDATE_FEED` | Consulta [actualizaciones](#maintenance). |
| `pair [--address <address>] [--config <path>]` | `CLI_CONFIG` | Muestra un enlace de emparejamiento de un solo uso para el servidor en marcha: por el control remoto, o directo con `--address` o cuando el túnel está apagado. |
| `pair --invite --name <label> [--days N]` | `CLI_CONFIG` | Muestra una invitación por el túnel, válida 7 días (de 1 a 30). |
| `pair --invites` | `CLI_CONFIG` | Lista las invitaciones. |
| `pair --revoke-invite <name> [--with-devices]` | `CLI_CONFIG` | Revoca una invitación y, con `--with-devices`, su dispositivo. |

`--launch` (`CLI_LAUNCH`) no se admite y termina con un error.

`CLI_HTTPS` y `CLI_HTTP` se activan con `1`, `true`, `yes`, `y` u `on`. `CLI_UNRESTRICTED_ROOT`, `CLI_UI_NO_UPDATE`, `CLI_LAUNCH`, `CLI_REMOTE_CONTROL`, `CODENOMAD_GENERATE_TOKEN` y `CODENOMAD_SKIP_AUTH` se activan con `1`, `true`, `yes` u `on`, y se desactivan con `0`, `false`, `no`, `off`, vacío o sin definir. No se distinguen mayúsculas ni espacios alrededor. Cualquier otro valor desactiva `CLI_HTTPS` o `CLI_HTTP`; en las otras seis, impide que el servidor arranque.

### Variables de entorno adicionales de despliegue {#deployment-environment}

| Variable | Efecto |
| --- | --- |
| `CODENOMAD_GITHUB_REPO` | Repositorio en el que se buscan versiones. Predeterminado: `NeuralNomadsAI/CodeNomad`. |
| `CODENOMAD_REMOTE_CONTROL_API` | Origen `http` o `https` de un repetidor alojado por ti. |
| `CODENOMAD_REMOTE_CONTROL` | `disabled` [desactiva el control remoto](remote-control.md#administrator-policy). Sin definir o vacío: sin efecto. Otros valores detienen el arranque. |
| `CODENOMAD_LOCKED_HOST` | [Fija la dirección de escucha](remote-access.md#administrator-policy). Si solo contiene espacios, detiene el arranque. Una dirección distinta de `127.0.0.1` impide arrancar solo con HTTP. |
| `CODENOMAD_ALLOWED_ORIGINS` | [Direcciones admitidas adicionales](remote-access.md#upgrading). Las entradas no válidas detienen el arranque. |
| `CODENOMAD_SESSION_IDLE_SECONDS`, `CODENOMAD_SESSION_ABSOLUTE_SECONDS` | Caducidad del inicio de sesión en segundos. Predeterminados: `86400` sin uso, `604800` en total. |
| `NODE_EXTRA_CA_CERTS` | Autoridad de certificación PEM adicional para el HTTPS de los SideCars, que también se pasa a un servicio de OpenCode que arranque CodeNomad. |

## Configuración y ubicación de los datos {#storage}

Protege toda la carpeta de configuración con los permisos de tu sistema. Estas rutas están en la carpeta personal del usuario que ejecuta el servidor; `--config` las cambia de sitio.

| Datos | Dónde |
| --- | --- |
| Preferencias | `~/.config/codenomad/config.yaml` |
| Estado | `~/.config/codenomad/state.yaml` |
| Instancias en ejecución | `~/.config/codenomad/instances/` |
| Contraseña (guardada como hash) | `auth.json`, junto al archivo de configuración |
| Certificados y claves privadas | `tls/` |
| Control remoto y dispositivos emparejados | `remote-control-devices.json` |
| Proyectos temporales | `temporary-workspaces.json` y `temporary-workspaces/` |
| Extensiones de panel y registros de permisos | `panel-extensions.json` y `permission-receipts/` |
| Conversaciones y conexiones con proveedores | El almacenamiento propio de OpenCode, no la carpeta de CodeNomad |
| Datos de restauración de la aplicación de escritorio | `%LOCALAPPDATA%\CodeNomad\rune` en Windows, `~/Library/Application Support/CodeNomad/rune` en macOS, `~/.local/share/CodeNomad/rune` en Linux. Consulta [Escritorio](desktop.md). |

Las variables de entorno de los comandos de los agentes se definen en [Configurar OpenCode](opencode.md#session-environment).

## Eventos y reconexiones {#events}

Si se pierde la conexión, comprueba si un envío, una eliminación o una respuesta se realizaron antes de repetirlos. Los borradores y las solicitudes pendientes se quedan. Consulta [Permisos](permissions.md) y [Solución de problemas](troubleshooting.md).
