# Autenticación y seguridad

El acceso a CodeNomad permite ejecutar trabajo en el equipo del backend mediante OpenCode. Trata las contraseñas de servidor, las sesiones de navegador y los dispositivos emparejados como credenciales potentes. CodeNomad no es un entorno aislado de ejecución multiusuario.

## Elegir cómo autentica el servidor {#authentication}

| Método | Duración y ámbito |
| --- | --- |
| `--password` o `CODENOMAD_SERVER_PASSWORD` | Valor de ejecución para ese proceso del backend. Debe proporcionarse en cada inicio; no se conserva. Prevalece sobre el archivo de contraseña gestionado. |
| Contraseña establecida en Configuración | Conserva un hash scrypt con sal en `auth.json` junto al YAML de configuración activo. Se usa en inicios posteriores sin un valor de ejecución que lo sustituya. |
| `--generate-token` | Activa la inicialización local de un solo uso; el token indicado dura 60 segundos. No es un token API reutilizable ni un enlace de Control remoto. |
| Vinculación de dispositivos | Obligatoria para otros dispositivos, por HTTPS directo o mediante el [Control remoto](remote-control.md). |

El usuario predeterminado es `codenomad`. El archivo de autenticación conserva el nombre guardado. El servidor autónomo requiere contraseña, token inicial, `--remote-control` o desactivar expresamente la autenticación local. Con `serve --remote-control` sin contraseña se entra por el túnel mediante emparejamiento. Añade `--generate-token` para administrar el host por el bucle local.

Prefiere un secreto protegido del entorno/servicio a insertar una contraseña en argumentos de comandos o en el historial del shell. Cualquiera que pueda inspeccionar el entorno de tu proceso o el directorio de configuración aún puede comprometer el despliegue.

## Inicializar una contraseña persistente {#bootstrap}

1. Inicia localmente sin un valor de contraseña de ejecución. Para inicializar en loopback sin configurar antes un certificado, usa `codenomad-rs serve --host 127.0.0.1 --https=false --http=true --generate-token`.
2. En el equipo del backend, abre `<Local Connection URL>/auth/token#<token>` en un navegador. Usa la **Local Connection URL** indicada y sustituye `<token>` por el valor mostrado después de `CODENOMAD_BOOTSTRAP_TOKEN:`. El token es válido durante 60 segundos. No compartas esa salida.
3. Abre **Configuración → Acceso remoto → Acceso directo (red local, avanzado) → Contraseña del servidor (solo en este equipo)**.
4. Elige **Configurar contraseña**, rellena **Nueva contraseña** y **Confirmar contraseña** con al menos ocho caracteres y elige **Guardar contraseña**.
5. La próxima vez, omite `--generate-token` y usa la contraseña por HTTP de bucle local. Para HTTPS remoto, configura [TLS y emparejamiento](remote-access.md).

La inicialización se acepta solo desde el listener loopback del propio anfitrión, no desde un cliente LAN ni la entrada de Control remoto. Mantén la escucha loopback predeterminada para la configuración inicial. Un token caducado o consumido requiere un inicio nuevo de inicialización. Si ya existe una contraseña persistente, la sesión de inicialización permite elegir **Cambiar contraseña** en su lugar.

`auth.json` lo gestiona la aplicación; no edites un hash a mano ni publiques el archivo. Si la contraseña procede de CLI/entorno, Configuración se niega a reemplazarla: reinicia sin ese valor para usar una contraseña gestionada existente o usa la inicialización local para establecer una. Un archivo de autenticación ilegible o no escribible necesita reparar permisos/ruta del sistema operativo, no desactivar la autenticación.

## Sesiones de navegador y revocación {#sessions}

La aplicación de escritorio abre y renueva su sesión en su propio servidor local sin preguntar, aunque haya una contraseña del servidor establecida. Los borradores permanecen abiertos. Comprueba el resultado de una acción antes de reintentarla. Si ese servidor se detiene de forma inesperada, la ventana lo vuelve a iniciar y retoma la conversación.

El inicio de sesión local crea una sesión opaca en memoria en el servidor y una cookie `codenomad_session` (o el nombre configurado) con `HttpOnly`, `SameSite=Lax` y `Path=/`. La cookie aparte del dispositivo emparejado también lleva `Secure`. La cookie local dura siete días incluso si reinicias el navegador; reiniciar el servidor invalida las sesiones en memoria. Si se te solicita, vuelve a iniciar sesión en la misma página en lugar de reenviar operaciones que fallaron.

Cerrar sesión de forma deliberada revoca la sesión local actual. Un cambio de contraseña correcto en el host revoca todas las sesiones locales de ese usuario, incluida la actual: en los navegadores hay que volver a iniciar sesión y la ventana de escritorio reabre su sesión por sí sola. Las sesiones caducan tras 24 horas sin solicitudes autenticadas o siete días desde su creación. Para ajustar estos límites, establece `CODENOMAD_SESSION_IDLE_SECONDS` y `CODENOMAD_SESSION_ABSOLUTE_SECONDS` en segundos enteros positivos antes de iniciar el servidor. Los dispositivos emparejados se revocan por separado.

HTTPS directo requiere un [navegador emparejado](remote-control.md#direct-https), y las escrituras deben usar el `Origin` HTTPS correspondiente. Usa el bucle local del host para cambiar contraseñas, gestionar Control remoto y usar los proxies de ventanas de escritorio. Las páginas de SideCar y los WebSockets también usan el bucle local por defecto. En el host, **Abrir SideCars por HTTPS** en **Configuración → SideCars** concede acceso a ambos a los navegadores emparejados por HTTPS directo; actívalo solo si esos usuarios pueden usar tus servicios SideCar. El túnel bloquea las páginas de SideCar y los WebSockets. [Conecta los proxies inversos al listener HTTPS](remote-access.md#upgrading) para conservar las comprobaciones de emparejamiento y origen. Un proxy que llegue al listener HTTP del bucle local tiene privilegios del host y necesita controles de acceso propios. Para gestionar servidores y escribir credenciales de forma segura, consulta [Guardar un servidor remoto](remote-access.md#saved-servers).

Si sospechas una intrusión:

1. Restringe la exposición de red y establece una contraseña nueva en el anfitrión, o cambia el secreto de ejecución y reinicia.
2. Reinicia el backend para invalidar sus sesiones locales existentes. En el escritorio, reinicia con **Archivo → Salir por completo**: al cerrar las ventanas, el servidor sigue activo.
3. En **Control remoto → Dispositivos emparejados**, usa **Revocar** por separado para los dispositivos desconocidos. Detén Control remoto si necesitas cortar inmediatamente toda su vía de acceso.
4. Revisa los archivos afectados, las cuentas de proveedores y la actividad de OpenCode. Comprueba los cambios del trabajo admitido antes de cortar el acceso.

Consulta [Control remoto](remote-control.md) para el plazo de 30 días de inactividad y los enlaces de emparejamiento de cinco minutos. La lista de dispositivos emparejados se conserva al cambiar la contraseña o detener el túnel.

## Proteger el transporte y la exposición de listeners {#transport}

Usa HTTPS de confianza para el acceso remoto directo. El HTTP sin cifrar se limita al bucle local; los clientes en la LAN o VPN se vinculan por HTTPS.

`--dangerously-skip-auth` / `CODENOMAD_SKIP_AUTH` omite la autenticación por contraseña solo en HTTP de bucle local. Cualquiera que pueda llegar a ese listener, incluso mediante un proxy inverso, puede usarlo sin contraseña. Mantén la autenticación por contraseña activada salvo que todas las vías de acceso estén protegidas. HTTPS directo y OpenTunnel siguen requiriendo un dispositivo emparejado.

Consulta cómo [configurar TLS de confianza](remote-access.md#tls). Nunca resuelvas errores de certificado desactivando la verificación.

**`CODENOMAD_SKIP_AUTH=false` mantiene la autenticación activada salvo que se pase `--dangerously-skip-auth`.** `1`, `true`, `yes` u `on` activan la omisión de autenticación, sin distinguir mayúsculas y minúsculas e ignorando los espacios alrededor; `0`, `false`, `no`, `off`, un valor vacío o solo con espacios o una variable sin definir la dejan desactivada. Cualquier otro valor impide que el servidor arranque, incluso con la opción CLI. La opción prevalece sobre un valor válido de desactivación; consulta la [referencia CLI](server.md#cli-reference).

## Comprender el límite del anfitrión {#host-boundary}

`--workspace-root` restringe qué espacios de trabajo se pueden abrir y `--unrestricted-root` flexibiliza la exploración. Ninguno es una jaula del sistema operativo, un contenedor, un entorno aislado de sistema de archivos ni una restricción sobre lo que puede hacer una herramienta nativa autorizada. Los agentes, comandos de shell, plugins y herramientas MCP actúan con los permisos del equipo de ejecución y sus propias credenciales configuradas.

Los [SideCars](browser-sidecars.md) son añadidos de confianza. CodeNomad no entrega al servicio SideCar sus cookies de inicio de sesión ni de dispositivo emparejado, pero la página del SideCar se carga en el mismo origen que CodeNomad y sus scripts pueden actuar con tu sesión iniciada. Registra solo servicios en los que confíes tanto como en el propio CodeNomad.

Usa cuentas del sistema operativo, contenedores/máquinas virtuales y configuración de permisos de origen cuando necesites aislamiento real. No concedas acceso a un dispositivo solo porque esperas que vea una única pestaña. La configuración del servidor y el servicio compartido de OpenCode pueden afectar a otras conversaciones/proyectos; consulta [configuración de OpenCode](opencode.md), [Permisos](permissions.md) y [Extensiones](extensions.md) para sus límites independientes.

## Mantener privados credenciales y diagnósticos {#privacy}

OpenCode es propietario de las conexiones de proveedores y de su almacenamiento global de conversaciones. CodeNomad lee en el servidor metadatos de conexión y credenciales seleccionadas para integraciones compatibles de uso; las API del navegador no devuelven secretos de proveedores. Consulta [Proveedores](providers.md).

| Material | Tratamiento |
| --- | --- |
| Contraseñas, tokens de inicialización, enlaces de emparejamiento, cookies | Nunca los pegues en incidencias, capturas, transcripciones de shell ni registros compartidos. |
| `auth.json`, `runtime.json`, claves privadas TLS, identidad de túnel, secretos de configuración | Protégelos con permisos del sistema operativo y copias de seguridad cifradas; no subas directorios completos para obtener soporte. |
| Texto de conversaciones, adjuntos, rutas de espacios de trabajo y direcciones remotas | Revisa/oculta datos antes de compartir; pueden identificar personas, proyectos o infraestructura. |
| Claves de proveedores y credenciales de voz | Introdúcelas solo en la configuración/propietario de credenciales previsto; comprueba qué proveedor recibe los datos. Consulta [Voz](voice.md). |
| Registros debug/trace y capturas de red | Recoge solo lo necesario, inspecciona localmente y oculta datos antes de informar. No supongas que la salida de todas las herramientas posteriores está libre de secretos. |

**Configuración → Info → Informar de un error** prepara diagnósticos acotados sin rellenar listeners, direcciones, rutas, credenciales ni contenido de conversaciones. Revisa todo lo que añadas antes de enviarlo. Consulta [Informes de errores y compilaciones desde el código fuente](support.md#report-a-bug).
