# Control remoto

Control remoto permite a un navegador o cliente de escritorio emparejado usar tu backend de CodeNomad en ejecución sin abrir un puerto de red entrante. No requiere contraseña de servidor, un `--host` distinto de loopback ni VPN. Es una vía de acceso independiente de las [conexiones directas](remote-access.md).

## Servidor sin pantalla {#headless-server}

```sh
codenomad-rs serve --remote-control
```

Usa `codenomad-rs` como en el ejemplo si está en el `PATH`. Si extrajiste el archivo, usa desde su carpeta `./codenomad-rs` en macOS o Linux, o `.\codenomad-rs.exe` en PowerShell.

Al arrancar con la salida estándar en un terminal, se muestran un enlace de emparejamiento de un solo uso y un código QR. En otro caso, el servidor muestra el comando que debes ejecutar en un terminal. Para cada dispositivo, ejecuta `codenomad-rs pair` en un terminal del host, con el usuario del servidor. Usa la configuración de `serve`, incluidos `--config <path>` o `CLI_CONFIG` si se usan.

Ejecuta `./codenomad-rs pair --invite --name Ada` en una terminal para crear una invitación con nombre.

### Invitar a alguien {#invite-someone}

Una invitación empareja un dispositivo a través del túnel y dura siete días por defecto (`--days N`: 1–30). Comparte el enlace en privado, como una contraseña. La persona invitada puede escanear el código QR o pegar el enlace en CodeNomad. Si ya hay 32 dispositivos emparejados, revoca uno antes de usar la invitación.

Usa `pair --invites` para ver qué invitaciones se usaron y cuándo. Usa `pair --revoke-invite Ada` para revocar una invitación; añade `--with-devices` para revocar también el acceso del dispositivo que se emparejó con ella.

## Iniciar y emparejar {#start-and-pair}

1. En el equipo anfitrión, abre **Configuración → Acceso remoto**.
2. Elige **Iniciar control remoto**. Espera a **Listo para conexiones remotas**; el primer uso puede tardar en aprovisionar la identidad del túnel y el certificado. Elige **Detener control remoto** mientras se muestra **Conectando…** para cancelar el inicio.
3. En **Conectar otro dispositivo**, escanea el código QR o elige **Copiar enlace** y abre ese enlace de un solo uso en el dispositivo previsto.
4. Conserva los datos del sitio del navegador emparejado. Vuelve a abrir la dirección del túnel para reconectar mientras el backend esté en ejecución.

El enlace es válido durante **cinco minutos** y funciona **una vez**. Trátalo como una credencial: cualquiera que lo consuma puede convertirse en un dispositivo emparejado. El código está en el fragmento de la URL, no en la cadena de consulta. **Crear nuevo enlace de emparejamiento** invalida inmediatamente el enlace anterior sin usar. Apagar el backend cancela el enlace de emparejamiento pendiente; detener y los fallos del túnel cancelan un enlace del túnel.

En otro CodeNomad de escritorio, pega el enlace de emparejamiento en **Configuración → Servidores → Dirección o enlace del servidor**.

Para volver a emparejarlo, pega el nuevo enlace en el formulario de conexión del servidor o del proyecto.

## Emparejar por HTTPS directo {#direct-https}

Empareja el navegador con una IP HTTPS anunciada fuera del bucle local. Configura primero la [confianza del certificado](remote-access.md#tls) en el navegador. El túnel puede permanecer detenido.

1. En el equipo anfitrión, abre **Configuración → Acceso remoto → Control remoto**.
2. En **Emparejamiento HTTPS directo**, elige **Crear enlace de emparejamiento HTTPS** en la fila de la dirección que quieras usar.
3. Abre el enlace en el dispositivo, como un enlace del túnel. Puedes pulsarlo desde otra página.

El enlace dura cinco minutos, se usa una vez y sustituye al enlace sin usar. Se limitan los intentos fallidos repetidos.

El dispositivo usa la dirección HTTPS que figura bajo su nombre en **Dispositivos emparejados**, de forma independiente del túnel. Vuelve a emparejarlo si se revoca o caduca el acceso, o si cambia la dirección. Consulta [Superficies disponibles y no disponibles](#remote-surface).

## Gestionar dispositivos emparejados {#paired-devices}

1. En el equipo anfitrión, vuelve a **Configuración → Acceso remoto → Control remoto**.
2. Revisa **Dispositivos emparejados** y su hora de **Última actividad**. Cada dispositivo recibe el nombre de la plataforma y el navegador que lo emparejaron, como `iPhone · Safari`.
3. Elige **Revocar** para un dispositivo que ya no deba conectarse. Si aparece **Revocación pendiente**, vuelve a seleccionar **Revocar** antes de reiniciar el anfitrión.

La revocación finaliza las conexiones HTTP/SSE actuales del dispositivo y su acceso futuro. Vuelve a emparejarlo con un enlace nuevo para restaurar el acceso. Un dispositivo caduca tras **30 días sin uso**. Al alcanzar el **límite de 32 dispositivos**, un enlace de emparejamiento normal sustituye al dispositivo con actividad más antigua y cierra sus conexiones. El servidor rechaza las invitaciones hasta que revoques el acceso de un dispositivo.

Borrar los datos del sitio, cambiar de perfil de navegador o usar navegación privada puede exigir emparejarse de nuevo.

Cambiar la contraseña de acceso directo **no** revoca dispositivos. **Detener control remoto** desconecta el túnel, pero conserva la lista de dispositivos emparejados; usa **Revocar** cuando quieras retirar la autorización.

### Volver a emparejar sin perder tu lugar {#re-pair}

1. Si el navegador muestra **Vincular de nuevo este dispositivo**, deja la página abierta. En la aplicación, abre el formulario de conexión desde la fila del servidor guardado o del proyecto.
2. En el host, elige **Crear nuevo enlace de emparejamiento** para el túnel. Para HTTPS directo, abre **Emparejamiento HTTPS directo** y elige **Crear enlace de emparejamiento HTTPS** en la fila de la dirección original.
3. Abre el enlace en el mismo perfil del navegador, vuelve a la página en espera y elige **Comprobar conexión**. En el formulario de conexión del servidor guardado, pega el enlace en **Nuevo enlace de emparejamiento** y elige **Conectar**. Si la aplicación de Android muestra **Dirección o enlace del servidor**, también puedes escanear el nuevo código QR con el botón junto al campo.

La recuperación conserva la página abierta y los borradores; no repite una acción fallida. Comprueba si un envío, respuesta o eliminación surtió efecto antes de reintentarlo. Una contraseña de acceso directo no puede recuperar el emparejamiento de Control remoto.

## Disponibilidad y duración {#lifetime}

| Acción/estado | Efecto |
| --- | --- |
| Iniciar control remoto | Conecta este backend y recuerda la elección para inicios futuros. |
| Cerrar el navegador remoto | No detiene el backend anfitrión ni revoca el dispositivo. |
| Detener control remoto | Desconecta el acceso por el túnel y borra la reanudación automática al iniciar; conserva los registros de dispositivos. |
| Apagado del backend / se cierra la última ventana de escritorio y la aplicación termina | Control remoto queda sin conexión. El servicio compartido de OpenCode puede seguir ejecutándose, pero no puede servir esta interfaz mediante un backend detenido. |
| Inicio con el control remoto activado | Vuelve a conectar en segundo plano. En un servidor sin interfaz, usa los [comandos de emparejamiento en el terminal](#headless-server). |

Usa un solo backend por directorio de configuración para la reanudación automática. Para mantener el control remoto disponible tras cerrar la aplicación de escritorio, ejecuta un [servidor autónomo](server.md) y déjalo activo.

## Superficies disponibles y no disponibles {#remote-surface}

Los dispositivos emparejados pueden usar las API normales de proyectos/conversaciones, enviar mensajes, inspeccionar archivos y responder permisos/formularios sujetos a las mismas comprobaciones de propiedad. El emparejamiento concede acceso potente, no un enlace compartido de solo lectura. Nunca concede privilegios de loopback, aunque el túnel reenvíe tráfico internamente en el anfitrión.

| Superficie | Mediante Control remoto |
| --- | --- |
| Interfaz autenticada normal, espacios de trabajo, conversaciones y SSE | Disponible para un dispositivo emparejado. |
| Acceso del dispositivo | Empareja para conectarte. Usa **Revocar** en el host para retirar el acceso. Borra los datos del sitio en este navegador para quitar su credencial local. Las contraseñas y el token inicial usan HTTP de bucle local. |
| Estado de Control remoto | Legible para un dispositivo emparejado; la gestión no está disponible. Iniciar/Detener, crear emparejamientos, la lista de dispositivos y la revocación permanecen en la vía de acceso del anfitrión. |
| Servidores guardados y retransmisión | Los navegadores emparejados pueden usar y gestionar [servidores guardados](remote-access.md#saved-servers) si el host lo permite. |
| Contenido y WebSockets de SideCars | Usa HTTP de bucle local. Si se admite, un SideCar guardado se abre como [vista previa web](browser-sidecars.md#register-sidecar). |
| Registro de SideCars (`/api/sidecars`) | Disponible para dispositivos emparejados. |
| Contenido de vistas previas web | [Abrir el navegador de una sesión](browser-sidecars.md#session-browser) |
| Puente de automatización | Usa el listener de bucle local del host para `/api/opencode-plugin/`. |
| Actualizaciones de conexión a WebSocket | Disponibles para vistas previas web y, en dispositivos emparejados, para [conversaciones de voz en directo](voice.md#conversation). |

HTTPS directo aplica los mismos límites del host para contraseñas, contenido SideCar y gestión del control remoto.

## Relé y privacidad {#relay-privacy}

CodeNomad usa [OpenTunnel](https://github.com/anomalyco/opentunnel) y reserva una ruta aleatoria en la identidad de túnel predeterminada compartida del equipo.

TLS termina en el backend de CodeNomad. El relé reenvía texto cifrado y no puede leer el contenido de la aplicación, pero puede observar nombres de host, tiempos de conexión y tamaños de tráfico. El certificado/clave privada del túnel permanece en el anfitrión. Protege el almacenamiento del túnel del anfitrión y la configuración de CodeNomad como credenciales; una dirección imposible de adivinar no es autorización.

`CODENOMAD_REMOTE_CONTROL_API` selecciona una API de OpenTunnel autoalojada; sin definir se usa el servicio alojado. Esto cambia el despliegue del túnel, no los requisitos de emparejamiento ni las superficies bloqueadas. Consulta [Seguridad](security.md) para el tratamiento de credenciales y diagnósticos.

## Política del administrador {#administrator-policy}

Establece `CODENOMAD_REMOTE_CONTROL=disabled` en todo el equipo y reinicia CodeNomad para desactivar el túnel, el emparejamiento y el acceso de dispositivos emparejados por túnel y por HTTPS directo. Los ajustes muestran **Desactivado por el administrador**. Los dispositivos ya emparejados siguen en la lista para revocarlos. Sin valor o con una cadena vacía no se aplica ninguna política. Si el valor no está vacío, el servidor quita los espacios en blanco de los extremos y lo compara con `disabled` sin distinguir mayúsculas de minúsculas. Cualquier valor que no coincida, incluso si solo contiene espacios en blanco, impide que arranque el servidor.
