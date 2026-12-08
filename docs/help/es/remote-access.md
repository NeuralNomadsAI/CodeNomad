# Acceso remoto directo

CodeNomad autentica con la contraseña del servidor las conexiones HTTP por loopback. Para el acceso remoto por HTTPS directo, empareja el dispositivo en esa dirección. [Control remoto](remote-control.md) empareja dispositivos mediante un túnel sin puerto entrante.

## Elegir una vía de acceso {#access-paths}

| Vía | Qué debes administrar |
| --- | --- |
| Navegador en el mismo equipo | Mantén la escucha en loopback; usa la URL local indicada. |
| LAN o VPN | Escucha en una interfaz accesible, restringe el cortafuegos a los clientes previstos y usa HTTPS de confianza. Una VPN no configura el listener de CodeNomad por ti. |
| Reenvío SSH | Mantén el backend escuchando en loopback; reenvía su puerto real indicado. El túnel protege el transporte, pero no sustituye la autenticación de CodeNomad. |
| Proxy inverso | Termina TLS de confianza en el proxy y reenvía al backend por HTTPS conservando el `Host` original. Consulta [Orígenes permitidos](#upgrading). |
| Control remoto | Empareja el dispositivo desde el anfitrión; consulta [Control remoto](remote-control.md) para sus superficies más limitadas y su duración. |

Escuchar en una dirección no crea reglas de cortafuegos, reenvío de puertos, DNS ni VPN. No publiques en Internet un listener HTTP sin autenticar. Una raíz de espacio de trabajo no es un entorno aislado de seguridad; lee [Seguridad](security.md) antes de exponer el servidor.

## Activar el acceso directo {#enable-direct-access}

1. En el anfitrión, abre **Configuración → Acceso remoto** y expande **Acceso directo (red local, avanzado)**.
2. En **Contraseña del servidor**, elige **Configurar contraseña** o **Cambiar contraseña**, introduce **Nueva contraseña** y **Confirmar contraseña** y después **Guardar contraseña**. Las contraseñas proporcionadas en ejecución no pueden cambiarse aquí; consulta [Seguridad](security.md).
3. Activa **Permitir conexiones desde otras IP** en **Modo de escucha**, elige **Confirmar**, cierra todas las ventanas de ese perfil y vuelve a abrir CodeNomad.
4. Tras volver a abrirlo, usa **Actualizar** y comprueba **Direcciones accesibles**. En **Control remoto**, selecciona la dirección HTTPS y pulsa **Crear enlace de emparejamiento HTTPS**. Abre el enlace en el otro dispositivo. El túnel puede permanecer detenido (`CODENOMAD_REMOTE_CONTROL=disabled` desactiva el emparejamiento).

Esto cambia el modo de escucha directa del anfitrión, no un proyecto ni Control remoto. La sección se abre automáticamente mientras el servidor escucha más allá de localhost. Si el reinicio automático no está disponible, reinicia CodeNomad manualmente; los despliegues independientes deben definir coherentemente `--host` al iniciar. Para retirar la exposición, desactiva el interruptor y reinicia, o vuelve a iniciar la CLI escuchando en loopback. Esto no revoca los dispositivos emparejados de Control remoto.

### Matriz de direcciones de escucha {#binding-matrix}

`--host` usa por defecto `127.0.0.1`; `localhost` se normaliza a esa dirección. Se aplican las siguientes reglas a los listeners activados:

| Inicio/modo | HTTP escucha en | HTTPS escucha en |
| --- | --- | --- |
| Independiente, solo HTTPS (predeterminado) | Solo el listener privado de loopback | `--host` |
| Independiente, solo HTTP | `127.0.0.1` (`--host 127.0.0.1`) | No activado |
| Independiente, ambos listeners | `127.0.0.1` independientemente de `--host` | `--host` |
| Backend nativo de escritorio | Su listener HTTP permanece en `127.0.0.1`, incluido su listener interno del anfitrión | `--host` cuando HTTPS está activado |

Una dirección LAN concreta no tiene por qué aceptar conexiones loopback. `0.0.0.0` significa todas las interfaces IPv4; `::` es el listener comodín de doble pila. Usa en el navegador una dirección accesible real, no un comodín. Los identificadores de zona IPv6 no se admiten en `--host`.

Establece la contraseña del servidor mediante la [inicialización en el listener HTTP local](security.md#bootstrap) y, a continuación, inicia el listener HTTPS independiente:

```sh
codenomad-rs serve --host 0.0.0.0 --https=true --http=false
```

Para HTTP local sin listener HTTPS:

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true
```

No supongas que el puerto es 9898 o 9899: los puertos omitidos pueden cambiar si están ocupados. Un `--https-port` explícito distinto de cero, o un `--http-port` con HTTP activado, fija el puerto y falla si no puede escuchar; `0` pide al sistema operativo que asigne uno. Las **Local Connection URL** y **Remote Connection URL** indicadas, y las **Direcciones accesibles** actualizadas, son autoritativas para esa ejecución. Consulta la [referencia completa de la CLI del servidor](server.md).

## Política del administrador {#administrator-policy}

Un administrador puede fijar la dirección de escucha: define `CODENOMAD_LOCKED_HOST` para todo el sistema con la dirección que debe usar el servidor y reinicia CodeNomad. Tiene prioridad sobre `--host`, `CLI_HOST` y **Permitir conexiones desde otras IP**, que muestra el resultado pero no puede cambiarlo. Usa una dirección de la intranet para que los compañeros accedan por la red de la empresa, o `127.0.0.1` para mantenerlo en este equipo. Para que todo acceso quede dentro de la red de la empresa, define también `CODENOMAD_REMOTE_CONTROL=disabled` ([control remoto](remote-control.md#administrator-policy)).

## Orígenes permitidos {#upgrading}

Para un alias DNS o un proxy inverso, configura `CODENOMAD_ALLOWED_ORIGINS` con una lista de orígenes HTTPS exactos separados por comas (esquema, nombre de host y puerto si no es el predeterminado), por ejemplo `https://code.example.test,https://vpn.example.test:8443`. Omite rutas, credenciales y comodines. El listener HTTPS acepta estos hosts además de sus propias direcciones. HTTPS requiere emparejar el dispositivo en la dirección que vaya a usar, sea una dirección propia del listener o un alias configurado; consulta [Emparejar por HTTPS directo](remote-control.md#direct-https).

Por ejemplo, inicia el backend para `https://internal.vpn.example.com`:

```sh
CODENOMAD_ALLOWED_ORIGINS=https://internal.vpn.example.com codenomad-rs serve --host 0.0.0.0
```

Configura Traefik o nginx para reenviar a `https://<host>:9898` (usa el puerto HTTPS que se muestra al iniciar) y conserva la cabecera `Host` original. Configura el proxy para que confíe en la CA del backend y asegúrate de que el certificado cubra el nombre o la IP del backend. Mantén la conexión al backend en una red privada o en loopback.

Usa el listener HTTP local para cambiar contraseñas, la configuración inicial por token, gestionar Control remoto, abrir contenido y WebSockets de SideCars y usar las herramientas privadas de plugins y de proxy de escritorio.

Los dispositivos emparejados pueden usar las API de registro `/api/sidecars`. El contenido de las vistas previas web (`/previews/`) requiere un token de capacidad válido y el ajuste **Vistas previas web** del anfitrión. Consulta [Guardar un servidor remoto](#saved-servers) para gestionar conexiones.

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
3. Verifica el anfitrión/la CA por un canal de confianza y luego importa **solo el certificado de la CA** al almacén de confianza de cada cliente/navegador previsto. También puedes usar un certificado de confianza pública o un proxy inverso TLS.

El certificado de servidor generado dura 30 días. El inicio lo renueva si faltan tres días o menos para caducar, si faltan SAN requeridos, si el certificado falla sus comprobaciones o si falta su archivo de clave privada. La CA generada dura 365 días y se reemplaza al caducar, si su certificado falla las comprobaciones o si falta su archivo de clave privada; reemplazarla también reemite el certificado del servidor. Los clientes deben confiar en la CA de reemplazo. No hay renovación continua dentro del proceso: organiza un reinicio deliberado antes de la caducidad en despliegues de larga duración.

Si un cliente muestra una advertencia de certificado, detente y comprueba el nombre de host, los SAN, el almacén de confianza y la caducidad. No desactives la verificación ni conviertas saltarse advertencias en tu procedimiento de despliegue. HTTPS de confianza también es necesario para funciones de navegador remoto como la [instalación PWA y el acceso al micrófono](mobile.md).

## Guardar un servidor remoto {#saved-servers}

Los clientes remotos autenticados pueden usar y administrar los mismos servidores guardados que los clientes locales. Introducir una nueva contraseña de servidor o un enlace de emparejamiento requiere HTTPS o Control remoto.

En **Configuración → Servidores**, pega una dirección o enlace de emparejamiento en **Dirección o enlace del servidor**, o escríbelo y pulsa Intro. Esto guarda el servidor sin abrir un proyecto. **Editar servidor** cambia la **URL** o el **Nombre** opcional; renombrar con la misma URL y política TLS funciona sin conexión. Tras confirmar, **Eliminar** cierra las pestañas de ese servidor en esta ventana y quita sus accesos recientes. Para los proyectos temporales, elige **Conservar** o **Descartar**; **Descartar** borra sus archivos y conversaciones. Los demás proyectos y conversaciones siguen en el servidor.

El anfitrión de CodeNomad necesita OpenSSH y CodeNomad ya debe estar en ejecución en el destino. En **Configuración → Servidores**, elige **Añadir servidor SSH**. Introduce la **URL** de CodeNomad vista desde el host SSH, el **Host SSH (opcional)** o alias y pulsa **Guardar**. El perfil se guarda sin conexión. OpenSSH requiere autenticación por clave y una clave de host verificada en `known_hosts`. Inicia sesión en CodeNomad en ese servidor; se comprueban los certificados HTTPS.

El editor del servidor tiene la casilla **Omitir la verificación TLS**. El campo **Dirección o enlace del servidor** solo ofrece esta opción tras un fallo de certificado para esa dirección; cambiar la dirección borra la elección. El emparejamiento siempre verifica TLS.

Solo si `multiBackend` está en `false`, usa el flujo de ventanas de escritorio separadas que se indica a continuación:

1. **Configuración → Acceso remoto → Servidores** → **Conectar servidor CodeNomad**.
2. En **Conectar a un servidor**, introduce **Nombre del servidor** y **URL del servidor** usando un origen HTTPS de confianza. Deja sin marcar **Omitir la verificación TLS para certificados autofirmados.**; establece confianza en su lugar.
3. Elige **Guardar** para crear un marcador o **Conectar** para guardarlo y abrirlo. Inicia sesión en ese servidor.

Cerrar la última ventana local mientras siguen abiertas ventanas remotas conserva sus pestañas: **Ventana → Nueva ventana** en una ventana remota, o iniciar CodeNomad de nuevo, la vuelve a abrir.

Para Control remoto, pega en su lugar un enlace de emparejamiento nuevo en **URL del servidor**. El marcador conserva solo el origen del túnel, nunca el código de un solo uso; consulta [Control remoto](remote-control.md) para volver a emparejar tras perder la cookie del dispositivo.

## Abrir un proyecto remoto en una pestaña {#remote-project-tabs}

En una pestaña vacía, elige **Explorar** y selecciona un servidor. Pega la dirección o el enlace de emparejamiento en **Dirección o enlace del servidor** para guardarlo. Inicia sesión si se te pide. Selecciona una carpeta para explorarla; pulsa Intro en el campo de ruta o elige **Abrir** para abrirla. **Volver a Explorar** vuelve a la lista de servidores.

Los proyectos locales y remotos comparten ventana. **Pestañas recientes** muestra los accesos directos del servidor seleccionado mientras exploras. Los proyectos abiertos aquí conservan el icono y el nombre del servidor en la lista mixta. [Restaurar pestañas remotas](projects.md#restore-remote-tabs).

En **Configuración → Servidores**, **Abrir** selecciona el servidor en **Explorar** y reutiliza una pestaña vacía si hay alguna abierta.

### `--connect-server` {#connect-server}

`--connect-server <name-or-url>` abre una ventana remota independiente, sea cual sea el valor de `multiBackend`. Usa un nombre o ID guardado, o una URL HTTP(S). Las URL nuevas se guardan con su nombre de host. La URL de inicio no puede incluir usuario, contraseña ni código de emparejamiento. Consulta la [tabla de argumentos de escritorio](desktop.md#desktop-cli) para ver la sintaxis y cómo abrir solo la ventana remota.
