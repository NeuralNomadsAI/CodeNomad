# Acceso remoto directo

Los demás dispositivos se vinculan por HTTPS, directamente o mediante el [Control remoto](remote-control.md). El HTTP sin cifrar y el inicio de sesión con contraseña se limitan al bucle local del equipo anfitrión.

## Elegir una vía de acceso {#access-paths}

| Vía | Qué debes administrar |
| --- | --- |
| Navegador en el mismo equipo | Mantén la escucha en loopback; usa la URL local indicada. |
| LAN o VPN | Escucha en una interfaz HTTPS accesible, restringe el acceso en el cortafuegos y vincula el dispositivo. |
| Control remoto | Vincula el dispositivo mediante el túnel sin abrir un puerto de entrada. |

Escuchar en una dirección no crea reglas de cortafuegos, reenvío de puertos, DNS ni VPN. No publiques en Internet un listener HTTP sin autenticar. Una raíz de espacio de trabajo no es un entorno aislado de seguridad; lee [Seguridad](security.md) antes de exponer el servidor.

## Activar el acceso directo {#enable-direct-access}

1. En el anfitrión, abre **Configuración → Acceso remoto** y expande **Acceso directo (red local, avanzado)**.
2. Activa **Permitir conexiones desde otras IP** en **Modo de escucha**, elige **Confirmar**, cierra todas las ventanas de ese perfil y vuelve a abrir CodeNomad.
3. En **Control remoto** → **Emparejamiento HTTPS directo**, selecciona una **Dirección HTTPS** accesible y elige **Crear enlace de emparejamiento HTTPS**. Escanea el QR de vinculación o abre el enlace de un solo uso en el otro dispositivo. El túnel puede seguir detenido.
4. Para volver a conectar desde el mismo navegador vinculado, abre su dirección HTTPS. En **Direcciones accesibles**, **Mostrar QR** muestra la dirección sin código de vinculación.

La sección se abre automáticamente cuando el servidor escucha fuera de `localhost`. Para limitar el acceso directo al equipo anfitrión, desactiva la opción y reinicia, o inicia el servidor con escucha en bucle local.

### Matriz de direcciones de escucha {#binding-matrix}

`--host` usa por defecto `127.0.0.1`; `localhost` se normaliza a esa dirección. Se aplican las siguientes reglas a los listeners activados:

| Inicio/modo | HTTP escucha en | HTTPS escucha en |
| --- | --- | --- |
| Independiente, solo HTTPS (predeterminado) | Solo el listener privado de loopback | `--host` |
| Independiente, solo HTTP | Solo `127.0.0.1` | No activado |
| Independiente, ambos listeners | `127.0.0.1` independientemente de `--host` | `--host` |
| Backend nativo de escritorio | Su listener HTTP permanece en `127.0.0.1`, incluido su listener interno del anfitrión | `--host` cuando HTTPS está activado |

Una dirección LAN concreta no tiene por qué aceptar conexiones loopback. `0.0.0.0` significa todas las interfaces IPv4; `::` es el listener comodín de doble pila. Usa en el navegador una dirección accesible real, no un comodín. Los identificadores de zona IPv6 no se admiten en `--host`.

Para un servidor HTTPS independiente, configura el [inicio de sesión local](security.md#bootstrap) para crear enlaces de vinculación en el equipo anfitrión y ejecuta:

```sh
codenomad-rs serve --host 0.0.0.0 --https=true --http=false
```

Para HTTP solo en bucle local:

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true
```

No supongas que el puerto es 9898 o 9899: los puertos omitidos pueden cambiar si están ocupados. Un `--https-port` explícito distinto de cero, o un `--http-port` con HTTP activado, fija el puerto y falla si no puede escuchar; `0` pide al sistema operativo que asigne uno. Las **Local Connection URL** y **Remote Connection URL** indicadas, y las **Direcciones accesibles** actualizadas, son autoritativas para esa ejecución. Consulta la [referencia completa de la CLI del servidor](server.md).

## Política del administrador {#administrator-policy}

El administrador puede fijar la dirección de escucha con `CODENOMAD_LOCKED_HOST` en todo el equipo y reiniciar CodeNomad. Tiene prioridad sobre `--host`, `CLI_HOST` y **Permitir conexiones desde otras IP**. Usa una dirección de intranet para vincular dispositivos directamente o `127.0.0.1` para limitar la escucha directa al equipo. `CODENOMAD_REMOTE_CONTROL=disabled` bloquea el túnel y la vinculación.

## Orígenes permitidos {#upgrading}

Usa una dirección HTTPS anunciada por el servidor y [empareja por HTTPS directo](remote-control.md#direct-https). Un proxy inverso debe conectarse al puerto HTTPS y reenviar `Host` y `Origin` que correspondan a una de las direcciones anunciadas.

Si la interfaz se aloja por separado, despliégala y recarga las pestañas y ventanas abiertas antes de actualizar el servidor. Si el servidor proporciona la interfaz, recárgalas después de actualizarlo.

Usa una conexión loopback para las operaciones reservadas al anfitrión: contenido de SideCar (`/sidecars/`) y WebSockets, gestión de Control remoto (`/api/remote-control/`), puente de plugins (`/api/opencode-plugin/`), proxies remotos (`/api/remote-proxy/`), cambios de contraseña e inicialización por token. El ajuste **Abrir SideCars por HTTPS** del anfitrión abre su contenido y sus WebSockets a los [navegadores emparejados por HTTPS directo](remote-control.md#direct-https). El contenido de las vistas previas activas (`/previews/`) está disponible mediante acceso directo por LAN con un token de capacidad válido.

Las API de registro `/api/sidecars` siguen disponibles para los clientes directos de LAN autenticados y los dispositivos emparejados. Las vistas previas web de Control remoto siguen disponibles con su token de capacidad mientras estén activadas en el anfitrión. Para gestionar servidores e introducir credenciales de forma segura, consulta [Guardar un servidor remoto](remote-access.md#saved-servers).

## Configurar TLS de confianza {#tls}

### Proporcionar tu propio certificado {#custom-certificates}

1. Obtén un certificado cuyos nombres alternativos del sujeto (SAN) cubran el nombre de host o la IP que realmente usan los clientes.
2. Proporciona tanto `--tls-key <path>` como `--tls-cert <path>` como archivos PEM. Añade `--tls-ca <path>` si tu despliegue necesita una cadena/conjunto de CA.
3. Reinicia CodeNomad y verifica el certificado y la dirección HTTPS indicada desde el dispositivo cliente.

Los archivos de certificados personalizados se leen al iniciar y CodeNomad nunca los reescribe. Tú te encargas de renovarlos y del reinicio necesario para cargar los archivos renovados. `--tlsSANs` configura certificados generados; no puede añadir nombres a un certificado proporcionado. Protege las claves privadas y confía solo en certificados cuya identidad de anfitrión hayas verificado.

### Usar la CA local generada {#generated-certificates}

Con HTTPS activado y sin un par clave/certificado proporcionado, CodeNomad crea una CA local y un certificado de servidor bajo la base de configuración:

| Archivo | Finalidad |
| --- | --- |
| `tls/ca-cert.pem` | Certificado público de la CA para distribuir de forma segura a los clientes que administras. |
| `tls/ca-key.pem` | Clave privada de la CA; nunca la distribuyas. |
| `tls/server-cert.pem` | Certificado del servidor. |
| `tls/server-key.pem` | Clave privada del servidor; nunca la distribuyas. |

1. Añade cada nombre DNS/IP usado por los clientes mediante `--tlsSANs "host.example.test,192.0.2.10"`. Escuchar con comodín no descubre todas tus direcciones LAN para los SAN.
2. Reinicia el backend para generar/volver a comprobar el certificado.
3. Verifica el anfitrión/la CA por un canal de confianza y luego importa **solo el certificado de la CA** al almacén de confianza de cada cliente/navegador previsto. También puedes usar un certificado de confianza pública.

El certificado de servidor generado dura 30 días. El inicio lo renueva si faltan tres días o menos para caducar, si faltan SAN requeridos, si el certificado falla sus comprobaciones o si falta su archivo de clave privada. La CA generada dura 365 días y se reemplaza al caducar, si su certificado falla las comprobaciones o si falta su archivo de clave privada; reemplazarla también reemite el certificado del servidor. Los clientes deben confiar en la CA de reemplazo. No hay renovación continua dentro del proceso: organiza un reinicio deliberado antes de la caducidad en despliegues de larga duración.

Si un cliente muestra una advertencia de certificado, detente y comprueba el nombre de host, los SAN, el almacén de confianza y la caducidad. No desactives la verificación ni conviertas saltarse advertencias en tu procedimiento de despliegue. HTTPS de confianza también es necesario para funciones de navegador remoto como la [instalación PWA y el acceso al micrófono](mobile.md).

## Guardar un servidor remoto {#saved-servers}

Los clientes vinculados pueden usar y gestionar los servidores guardados. Para conectarte a otro servidor CodeNomad por la red, usa su enlace de vinculación HTTPS.

En **Configuración → Servidores**, pega una dirección o enlace de emparejamiento en **Dirección o enlace del servidor**, o escríbelo y pulsa Intro. Esto guarda el servidor sin abrir un proyecto. **Editar servidor** cambia la **URL** o el **Nombre** opcional; renombrar con la misma URL y política TLS funciona sin conexión. Tras confirmar, **Eliminar** cierra las pestañas de ese servidor en esta ventana y quita sus accesos recientes. Para los proyectos temporales, elige **Conservar** o **Descartar**; **Descartar** borra sus archivos y conversaciones. Los demás proyectos y conversaciones siguen en el servidor.

El anfitrión de CodeNomad necesita OpenSSH y CodeNomad ya debe estar en ejecución en el destino. En **Configuración → Servidores**, elige **Añadir servidor SSH**. Introduce la **URL** de CodeNomad vista desde el host SSH, el **Host SSH (opcional)** o alias y pulsa **Guardar**. El perfil se guarda sin conexión. OpenSSH requiere autenticación por clave y una clave de host verificada en `known_hosts`. La verificación del certificado HTTPS también se aplica por SSH.

El editor del servidor tiene la casilla **Omitir la verificación TLS**. El campo **Dirección o enlace del servidor** solo ofrece esta opción tras un fallo de certificado para esa dirección; cambiar la dirección borra la elección. El emparejamiento siempre verifica TLS.

## Abrir un proyecto remoto en una pestaña {#remote-project-tabs}

En una pestaña vacía, elige **Explorar** y selecciona un servidor. Para vincular uno nuevo, pega su enlace en **Dirección o enlace del servidor**. Selecciona una carpeta para explorarla; pulsa Intro en el campo de ruta o elige **Abrir** para abrirla. **Volver a Explorar** vuelve a la lista de servidores.

Los proyectos locales y remotos comparten ventana. **Pestañas recientes** muestra los accesos directos del servidor seleccionado mientras exploras. Los proyectos abiertos aquí conservan el icono y el nombre del servidor en la lista mixta. [Restaurar pestañas remotas](projects.md#restore-remote-tabs).

En **Configuración → Servidores**, **Abrir** selecciona el servidor en **Explorar** y reutiliza una pestaña vacía si hay alguna abierta.

### `--connect-server` {#connect-server}

`--connect-server <name-or-url>` abre una ventana remota independiente, sea cual sea el valor de `multiBackend`. Usa un nombre o ID guardado, o una URL HTTP(S). Las URL nuevas se guardan con su nombre de host. La URL de inicio no puede incluir usuario, contraseña ni código de emparejamiento. Consulta la [tabla de argumentos de escritorio](desktop.md#desktop-cli) para ver la sintaxis y cómo abrir solo la ventana remota.
