# Control remoto

Control remoto permite a un navegador o cliente de escritorio emparejado usar tu backend de CodeNomad en ejecución sin abrir un puerto de red entrante. No requiere contraseña de servidor, un `--host` distinto de loopback ni VPN. Es una vía de acceso independiente de las [conexiones directas](remote-access.md).

## Servidor sin pantalla {#headless-server}

```sh
codenomad-rs serve --remote-control
```

Usa `codenomad-rs` como en el ejemplo si está en el `PATH`. Si extrajiste el archivo, usa desde su carpeta `./codenomad-rs` en macOS o Linux, o `.\codenomad-rs.exe` en PowerShell.

Al arrancar con la salida estándar en un terminal, se muestran un enlace de emparejamiento de un solo uso y un código QR. En otro caso, el servidor muestra el comando que debes ejecutar en un terminal. Para cada dispositivo, ejecuta `codenomad-rs pair` en un terminal del host, con el usuario del servidor. Usa la configuración de `serve`, incluidos `--config <path>` o `CLI_CONFIG` si se usan.

Para un servidor sin pantalla en una red local sin túnel, consulta [Servidor sin pantalla en una red local](remote-access.md#headless-local-network). Mientras haya un túnel activo, `pair` usa el túnel por defecto y `pair --address <address>` emite un enlace HTTPS directo. Las invitaciones (`--invite`, `--invites`, `--revoke-invite`) requieren un túnel activo.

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

## Añadir un dispositivo desde otro emparejado {#add-device-from-paired-one}

1. En el dispositivo nuevo, abre la dirección de Control remoto o una [dirección HTTPS directa verificada](#direct-https) en un navegador o introdúcela en CodeNomad en **Explorar → Dirección o enlace del servidor**. Después, selecciona **Solicitar acceso**. Si CodeNomad muestra la pantalla de conexión inicial, usa **Dirección o enlace del servidor**.
2. Para aprobar o rechazar una solicitud, usa CodeNomad en el host (la aplicación de escritorio o la interfaz web local en loopback) o en un dispositivo emparejado y conectado a la misma dirección. Abre **Configuración → Acceso remoto → Dispositivos emparejados**. En **Solicitud de acceso de dispositivo**, escribe el **Código de aprobación** del dispositivo nuevo y elige **Aprobar**. Para denegar el acceso, elige **Rechazar**. Si el servidor está guardado, selecciónalo en **Explorar** antes de abrir la configuración.

Solo pueden aprobar el host o un dispositivo emparejado en la misma conexión: los aprobadores remotos deben usar el mismo túnel o la misma dirección HTTPS directa que el dispositivo solicitante. Las solicitudes caducan a los tres minutos. Elige **Cancelar** en la página de emparejamiento o en CodeNomad para retirar una solicitud pendiente. Mantén CodeNomad abierto en el host o en un dispositivo emparejado para ver el aviso en la aplicación.

## Emparejar por HTTPS directo {#direct-https}

Los dispositivos pueden emparejarse directamente por la red local o Tailscale con el túnel detenido. Pega el enlace en CodeNomad o escanea el código QR desde CodeNomad en Android o iOS. CodeNomad verifica el certificado generado con el enlace. Si el certificado cambia, vuelve a emparejar con un enlace nuevo. Para un servidor guardado, selecciónalo en **Explorar** y pega el enlace en **Nuevo enlace de emparejamiento**. Los navegadores muestran una advertencia si no confían en el certificado. [Los alias DNS y proxies inversos configurados](remote-access.md#upgrading) usan [TLS de confianza](remote-access.md#tls).

Para mantener varios emparejamientos en el mismo perfil del navegador, usa nombres de host distintos. Las cookies se comparten entre los puertos de un mismo nombre de host, así que emparejar en otro puerto sustituye la cookie de emparejamiento anterior de ese navegador.

1. En el equipo anfitrión, abre **Configuración → Acceso remoto → Control remoto**.
2. En **Emparejamiento HTTPS directo**, selecciona la dirección en **Dirección HTTPS**. La recomendada aparece primero si está disponible. Elige **Crear enlace de emparejamiento HTTPS**.
3. En **Conectar otro dispositivo**, escanea el QR de vinculación o abre el enlace en el dispositivo previsto.

En un servidor sin pantalla, ejecuta en su lugar `codenomad-rs pair` (o `codenomad-rs pair --address <address>`) en una terminal del anfitrión; consulta [Servidor sin pantalla en una red local](remote-access.md#headless-local-network).

El enlace sigue las mismas reglas de cinco minutos y un solo uso, y reemplaza cualquier enlace sin usar; los códigos erróneos repetidos se limitan.

Ese dispositivo se conecta solo por su dirección HTTPS, nunca por el túnel, y **Dispositivos emparejados** muestra esa dirección bajo su nombre. Detener el control remoto no cancela el enlace ni desconecta estos dispositivos; **Revocar**, 30 días sin uso, el límite de 32 dispositivos o quitar la dirección de la configuración terminan su acceso. HTTPS directo requiere un dispositivo emparejado. Si su credencial caduca, se revoca o se borra al eliminar los datos del sitio, vuelve a emparejarlo con un enlace nuevo.

Consulta las [funciones disponibles](#remote-surface), incluida la excepción de HTTPS directo para el contenido de SideCar. El emparejamiento no concede privilegios de bucle local, ni siquiera a través de un proxy en el anfitrión.

## Gestionar dispositivos emparejados {#paired-devices}

1. En el equipo anfitrión, vuelve a **Configuración → Acceso remoto → Control remoto**.
2. Revisa **Dispositivos emparejados** y su hora de **Última actividad**. Las aplicaciones nativas envían el nombre del dispositivo o del equipo, los navegadores usan la plataforma y el navegador como `iPhone · Safari`, y **Renombrar** permite cambiar cualquier nombre.
3. Elige **Revocar** para un dispositivo que ya no deba conectarse. Si aparece **Revocación pendiente**, vuelve a seleccionar **Revocar** antes de reiniciar el anfitrión.

La revocación finaliza las conexiones HTTP/SSE actuales del dispositivo y su acceso futuro. Vuelve a emparejarlo con un enlace nuevo para restaurar el acceso. Un dispositivo caduca tras **30 días sin uso**. Al alcanzar el **límite de 32 dispositivos**, un enlace de emparejamiento normal sustituye al dispositivo con actividad más antigua y cierra sus conexiones. Revoca el acceso de un dispositivo antes de usar una invitación o aprobar un dispositivo nuevo.

Borrar los datos del sitio, cambiar de perfil de navegador o usar navegación privada puede exigir emparejarse de nuevo.

Cambiar la contraseña local del servidor conserva los dispositivos vinculados. **Detener control remoto** desconecta el túnel y conserva la lista. Usa **Revocar** para quitar el acceso.

### Volver a emparejar sin perder tu lugar {#re-pair}

1. Si el navegador muestra **Vincular de nuevo este dispositivo**, deja la página abierta. En la aplicación, abre el formulario de conexión desde la fila del servidor guardado o del proyecto.
2. En el host, elige **Crear nuevo enlace de emparejamiento** para el túnel. Para HTTPS directo, selecciona la **Dirección HTTPS** original en **Emparejamiento HTTPS directo** y elige **Crear enlace de emparejamiento HTTPS**.
3. Abre el enlace en el mismo perfil del navegador y vuelve a la página en espera. La conexión se comprueba automáticamente cuando la página recupera el foco o vuelve a estar visible; **Comprobar conexión** también permite comprobarla manualmente. En el formulario de conexión del servidor guardado, pega el enlace en **Nuevo enlace de emparejamiento** y elige **Conectar**. Si la aplicación de Android o iOS muestra **Dirección o enlace del servidor**, también puedes escanear el nuevo código QR con el botón junto al campo.

La recuperación conserva la página abierta y los borradores; no repite una acción fallida. Comprueba si un envío, respuesta o eliminación surtió efecto antes de reintentarlo.

## Disponibilidad y duración {#lifetime}

| Acción/estado | Efecto |
| --- | --- |
| Iniciar control remoto | Conecta este backend y recuerda la elección para inicios futuros. |
| Cerrar el navegador remoto | No detiene el backend anfitrión ni revoca el dispositivo. |
| Detener control remoto | Desconecta el acceso por el túnel y borra la reanudación automática al iniciar; conserva los registros de dispositivos. |
| Apagado del backend, o **Archivo → Salir por completo** en el escritorio | Control remoto queda sin conexión. El servicio compartido de OpenCode puede seguir ejecutándose, pero no puede servir esta interfaz mediante un backend detenido. |
| Inicio con el control remoto activado | Vuelve a conectar en segundo plano. En un servidor sin interfaz, usa los [comandos de emparejamiento en el terminal](#headless-server). |

Usa un solo backend por directorio de configuración para la reanudación automática. Al cerrar las ventanas de escritorio, el control remoto sigue disponible. Para usarlo sin la aplicación de escritorio, ejecuta un [servidor autónomo](server.md) gestionado por separado.

## Superficies disponibles y no disponibles {#remote-surface}

Los dispositivos emparejados pueden usar las API normales de proyectos/conversaciones, enviar mensajes, inspeccionar archivos y responder permisos/formularios sujetos a las mismas comprobaciones de propiedad. El emparejamiento concede acceso potente, no un enlace compartido de solo lectura. Nunca concede privilegios de loopback, aunque el túnel reenvíe tráfico internamente en el anfitrión.

| Superficie | Mediante Control remoto |
| --- | --- |
| Interfaz autenticada normal, espacios de trabajo, conversaciones y SSE | Disponible para un dispositivo emparejado. |
| Inicio de sesión con contraseña, cambios de contraseña, inicialización local por token | Solo en el bucle local del anfitrión. Los dispositivos se autentican mediante emparejamiento. |
| Estado de Control remoto | Los dispositivos emparejados pueden consultar el estado, la lista de dispositivos y las solicitudes de acceso pendientes de su túnel o dirección HTTPS directa. Iniciar o detener el Control remoto, crear enlaces de emparejamiento y revocar dispositivos requiere acceso al anfitrión. |
| Servidores guardados y relé del backend | Los clientes emparejados pueden usar y gestionar los servidores guardados en el anfitrión si la función y las capacidades del anfitrión lo permiten. Consulta [servidores guardados](remote-access.md#saved-servers). |
| Administración de servidores emparejados | Desde CodeNomad Desktop, selecciona un servidor emparejado en **Configuración → Info**, **Configuración → OpenCode**, **Configuración → Acceso remoto** o **Configuración → Archivos de configuración** para consultar los registros de OpenCode, gestionar dispositivos emparejados (enlaces de emparejamiento, renombrar, revocar y vistas previas, sin detener el túnel), editar los archivos de configuración de OpenCode o ejecutar **Actualizar servidor** en un servidor independiente. Un navegador emparejado puede abrir **Configuración → OpenCode** para su propio servidor; los demás controles siguen bloqueados. |
| Reiniciar el servidor | Desde un teléfono, un navegador u otro PC con sesión iniciada en el servidor, **Configuración → Info → Reiniciar servidor** lo reinicia y desconecta brevemente todos los dispositivos. |
| Detener el servidor | Desde un teléfono, un navegador u otro PC con sesión iniciada en el servidor, **Configuración → Info → Detener servidor** lo detiene tras confirmarlo y desconecta todos los dispositivos. Vuelve a iniciar CodeNomad en el equipo del servidor. |
| Ventanas remotas de escritorio y su proxy | Solo en el anfitrión (`/api/remote-proxy/`). |
| Páginas de SideCar y WebSockets (`/sidecars/`) | El túnel bloquea ambos. Un navegador emparejado por HTTPS directo puede usarlos si el host activa [**Abrir SideCars por HTTPS**](browser-sidecars.md#register-sidecar) en **Configuración → SideCars**. |
| Registro de SideCar (`/api/sidecars`) | Disponible para los dispositivos vinculados y los clientes locales. |
| Contenido de vistas previas web | [Abrir el navegador de una sesión](browser-sidecars.md#session-browser) |
| Puente de automatización | Usa el listener de bucle local del host para `/api/opencode-plugin/`. |
| Actualizaciones de conexión a WebSocket | Disponibles para vistas previas web y, en dispositivos emparejados, para [conversaciones de voz en directo](voice.md#conversation). |

## Relé y privacidad {#relay-privacy}

CodeNomad usa [OpenTunnel](https://github.com/anomalyco/opentunnel) y reserva una ruta aleatoria en la identidad de túnel predeterminada compartida del equipo.

TLS termina en el backend de CodeNomad. El relé reenvía texto cifrado y no puede leer el contenido de la aplicación, pero puede observar nombres de host, tiempos de conexión y tamaños de tráfico. El certificado/clave privada del túnel permanece en el anfitrión. Protege el almacenamiento del túnel del anfitrión y la configuración de CodeNomad como credenciales; una dirección imposible de adivinar no es autorización.

`CODENOMAD_REMOTE_CONTROL_API` selecciona una API de OpenTunnel autoalojada; sin definir se usa el servicio alojado. Esto cambia el despliegue del túnel, no los requisitos de emparejamiento ni las superficies bloqueadas. Consulta [Seguridad](security.md) para el tratamiento de credenciales y diagnósticos.

## Política del administrador {#administrator-policy}

Establece `CODENOMAD_REMOTE_CONTROL=disabled` en todo el equipo y reinicia CodeNomad para desactivar el túnel, el emparejamiento y el acceso de dispositivos emparejados por túnel y por HTTPS directo. Los ajustes muestran **Desactivado por el administrador**. Los dispositivos ya emparejados siguen en la lista para revocarlos. Sin valor o con una cadena vacía no se aplica ninguna política. Si el valor no está vacío, el servidor quita los espacios en blanco de los extremos y lo compara con `disabled` sin distinguir mayúsculas de minúsculas. Cualquier valor que no coincida, incluso si solo contiene espacios en blanco, impide que arranque el servidor. En el escritorio, reinicia con **Archivo → Salir por completo**: al cerrar las ventanas, el servidor sigue activo.

## Puente de Telegram {#telegram-bridge}

El puente nativo de Telegram refleja hilos de Direct en ambos sentidos entre CodeNomad y los chats de Telegram vinculados.

Use **un bot de Telegram dedicado por host de CodeNomad**, separado de cualquier otro bot o retransmisor de Telegram: Telegram solo permite un consumidor `getUpdates` activo por token de bot y mantener este bot independiente evita conflictos de enrutamiento.

1. En el host o en un dispositivo vinculado, abra **Ajustes → Acceso remoto → Telegram**.
2. Elija **Abrir BotFather** para crear un bot dedicado con `/newbot` (o reutilice un bot dedicado existente), pegue el token en **Token del bot** y elija **Verificar y guardar**. CodeNomad verifica el token con Telegram antes de guardarlo (protegido mediante Windows DPAPI en Windows, el Llavero de inicio de sesión en macOS o permisos `0600` solo para el propietario en Linux) y limpia el campo de inmediato.
3. Elija **Crear código de vinculación** y luego escanee el código QR, elija **Abrir en Telegram** o envíe el comando `/pair <CODE>` generado a su bot desde una cuenta personal de Telegram. Cada código caduca tras **diez minutos**, permite **diez intentos** y solo funciona **una vez**.
4. En **Hilos Direct vinculados**, elija un **Hilo Direct**, mantenga activado **Crear tema dedicado de Telegram** para aislar cada agente en su propio tema privado con nombre y elija **Vincular hilo**. Use **Enviar prueba** para comprobar la recepción y **Abrir tema** para abrir directamente ese tema en Telegram; el puente muestra **Listo** una vez vinculado y activo.
5. Opcional: abra **Avanzado** para pausar o activar el puente, activar **Reflejar automáticamente nuevos hilos directos**, elegir un **Chat predeterminado**, administrar chats vinculados, **Reemplazar token** o eliminar el bot.

Cada chat vinculado solo acepta respuestas del usuario de Telegram que canjeó su código. Las respuestas dentro de un tema dedicado, las respuestas directas y los botones de opción regresan a la sesión propietaria; las respuestas cruzadas entre temas y los mensajes simples ambiguos fallan de forma segura hasta que responda a un mensaje concreto.

Responda a la pregunta de un agente desde Telegram con sus botones o escribiendo un mensaje; si incluye un enlace o campos condicionales, se le pedirá que abra CodeNomad. Los permisos y puertas humanas de Wayfinder permanecen en CodeNomad y no pueden aprobarse desde Telegram. Abra **Avanzado** y elija **Desvincular** en un chat o **Eliminar bot** para revocar el acceso de inmediato.

## Puente de Discord {#discord-bridge}

El puente nativo de Discord refleja de forma bidireccional los hilos Direct entre CodeNomad y mensajes directos o canales privados de Discord vinculados mediante Discord Gateway v10 sin ningún webhook público.

1. En el host o en un dispositivo vinculado, abra **Ajustes → Acceso remoto → Discord**.
2. Elija **Abrir Discord Developer Portal** para crear un bot dedicado de Discord, pegue su token en **Token del bot** y elija **Verificar y guardar**. CodeNomad verifica el token con Discord antes de guardarlo (Windows DPAPI, llavero de sesión de macOS o permisos `0600` en Linux) y limpia el campo de inmediato.
3. Elija **Crear código de vinculación**, copie el comando `!pair <CODE>` con **Copiar comando** y envíelo en un mensaje directo o canal privado con el bot. Cada código caduca tras **diez minutos**, permite **diez intentos** y solo funciona **una vez**.
4. En **Hilos Direct vinculados**, seleccione un **Hilo Direct** y elija **Vincular hilo**. Use **Enviar prueba** para comprobar la entrega; el puente muestra **Listo** una vez vinculado y activo.
5. Opcional: abra **Avanzado** para pausar o activar el puente, activar **Reflejar automáticamente nuevos hilos directos**, elegir un **Canal predeterminado**, gestionar canales vinculados, **Reemplazar token** o elegir **Eliminar bot**.

Responda a la pregunta de un agente desde Discord con sus botones o escribiendo un mensaje; si incluye un enlace o campos condicionales, se le pedirá que abra CodeNomad. Los permisos y puertas Wayfinder permanecen en CodeNomad y no se pueden aprobar desde Discord. Abra **Avanzado** y elija **Desvincular** o **Eliminar bot** para revocar el acceso de inmediato.

## Puente de Slack {#slack-bridge}

El puente nativo de Slack refleja de forma bidireccional los hilos Direct entre CodeNomad y mensajes directos de Slack vinculados mediante Socket Mode sin ningún webhook público ni puerto expuesto.

1. En el host o en un dispositivo vinculado, abra **Ajustes → Acceso remoto → Slack**.
2. Elija **Abrir Slack Apps** para crear una app de Slack con Socket Mode activado, pegue su **Token del bot (xoxb-)** y su **Token de aplicación (xapp-)** y elija **Verificar y guardar**. CodeNomad verifica ambos tokens con Slack antes de guardarlos (Windows DPAPI, llavero de sesión de macOS o permisos `0600` en Linux) y limpia ambos campos de inmediato.
3. Elija **Crear código de vinculación**, copie el comando `pair <CODE>` con **Copiar comando** y envíelo en un mensaje directo a la app de Slack. Cada código caduca tras **diez minutos**, permite **diez intentos** y solo funciona **una vez**.
4. En **Hilos Direct vinculados**, seleccione un **Hilo Direct**, mantenga activado **Crear hilo dedicado de Slack** para aislar cada agente en su propio hilo de Slack y elija **Vincular hilo**. Use **Enviar prueba** para comprobar la entrega; el puente muestra **Listo** una vez vinculado y activo.
5. Opcional: abra **Avanzado** para pausar o activar el puente, activar **Reflejar automáticamente nuevos hilos directos**, elegir un **MD predeterminado**, gestionar mensajes directos de Slack vinculados, **Reemplazar tokens** o elegir **Eliminar app**.

Responda a la pregunta de un agente desde Slack con sus botones o escribiendo un mensaje; si incluye un enlace o campos condicionales, se le pedirá que abra CodeNomad. Los permisos y puertas Wayfinder permanecen en CodeNomad y no se pueden aprobar desde Slack. Abra **Avanzado** y elija **Desvincular** o **Eliminar app** para revocar el acceso de inmediato.
