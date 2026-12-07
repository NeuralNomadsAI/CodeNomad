# Acceso remoto directo

El acceso directo por LAN o VPN usa el listener HTTPS de CodeNomad y un enlace de emparejamiento para esa dirección. El [Control remoto](remote-control.md) usa un túnel sin puerto de entrada.

## Elegir una vía de acceso {#access-paths}

| Vía | Qué debes administrar |
| --- | --- |
| Navegador en el host | Usa la URL HTTP de bucle local indicada y la autenticación local. |
| LAN o VPN | Vincula HTTPS a una interfaz accesible, limita el cortafuegos, establece la confianza del certificado y empareja cada dispositivo. |
| Reenvío SSH | Reenvía por SSH el puerto HTTP de bucle local indicado y usa la autenticación local. |
| Control remoto | Empareja el dispositivo desde el anfitrión; consulta [Control remoto](remote-control.md) para sus superficies más limitadas y su duración. |

Escuchar en una dirección no crea reglas de cortafuegos, reenvío de puertos, DNS ni VPN. No publiques en Internet un listener HTTP sin autenticar. Una raíz de espacio de trabajo no es un entorno aislado de seguridad; lee [Seguridad](security.md) antes de exponer el servidor.

## Activar el acceso directo {#enable-direct-access}

1. En los ajustes del host, abre **Acceso remoto** y despliega **Acceso directo (red local, avanzado)**.
2. En **Modo de escucha**, activa **Permitir conexiones desde otras IP**, pulsa **Confirmar**, cierra todas las ventanas del perfil y vuelve a abrir CodeNomad.
3. Revisa **Direcciones accesibles** y establece la [confianza del certificado](#tls) en el otro dispositivo.
4. En el host, pulsa **Crear enlace de emparejamiento HTTPS** en **Control remoto → Emparejamiento HTTPS directo** y abre el enlace en ese dispositivo.

El ajuste se aplica al servidor de escritorio. En uno autónomo, indica `--host` al arrancar. Para volver al bucle local, desactiva el ajuste y reinicia, o usa `--host 127.0.0.1`.

### Matriz de direcciones de escucha {#binding-matrix}

`--host` usa por defecto `127.0.0.1`; `localhost` se normaliza a esa dirección. Se aplican las siguientes reglas a los listeners activados:

| Inicio/modo | HTTP escucha en | HTTPS escucha en |
| --- | --- | --- |
| Independiente, solo HTTPS (predeterminado) | Solo el listener privado de loopback | `--host` |
| Autónomo, solo HTTP | `127.0.0.1` | — |
| Independiente, ambos listeners | `127.0.0.1` independientemente de `--host` | `--host` |
| Backend nativo de escritorio | Su listener HTTP permanece en `127.0.0.1`, incluido su listener interno del anfitrión | `--host` cuando HTTPS está activado |

`0.0.0.0` escucha en todas las interfaces IPv4; `::` escucha en IPv6 y también en IPv4 si el sistema admite doble pila. Usa la dirección accesible indicada.

Para un despliegue HTTPS independiente, establece una contraseña mediante el [procedimiento de inicialización](security.md) y ejecuta:

```sh
codenomad-rs serve --host 0.0.0.0 --https=true --http=false
```

Para usar HTTP solo en el bucle local:

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true
```

No supongas que el puerto es 9898 o 9899: los puertos omitidos pueden cambiar si están ocupados. Un `--https-port` explícito distinto de cero, o un `--http-port` con HTTP activado, fija el puerto y falla si no puede escuchar; `0` pide al sistema operativo que asigne uno. Las **Local Connection URL** y **Remote Connection URL** indicadas, y las **Direcciones accesibles** actualizadas, son autoritativas para esa ejecución. Consulta la [referencia completa de la CLI del servidor](server.md).

## Política del administrador {#administrator-policy}

Un administrador puede fijar la dirección de escucha: define `CODENOMAD_LOCKED_HOST` para todo el sistema con la dirección que debe usar el servidor y reinicia CodeNomad. Tiene prioridad sobre `--host`, `CLI_HOST` y **Permitir conexiones desde otras IP**, que muestra el resultado pero no puede cambiarlo. Usa una dirección de la intranet para que los compañeros accedan por la red de la empresa, o `127.0.0.1` para mantenerlo en este equipo. Para que todo acceso quede dentro de la red de la empresa, define también `CODENOMAD_REMOTE_CONTROL=disabled` ([control remoto](remote-control.md#administrator-policy)).

## Direcciones HTTPS aceptadas {#upgrading}

Usa la dirección HTTPS indicada, incluido el puerto. El servidor obtiene las direcciones aceptadas de su enlace de escucha. Añadir un nombre al certificado no lo habilita para emparejar. Las escrituras del navegador deben proceder del origen correspondiente.

Usa HTTP de bucle local para contraseñas, el token inicial, la gestión remota y el contenido directo de [SideCars](browser-sidecars.md#register-sidecar).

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

1. Incluye las IP anunciadas en el certificado, por ejemplo con `--tlsSANs "192.168.1.10,192.168.1.11"`.
2. Reinicia el backend para generar/volver a comprobar el certificado.
3. Verifica el host y la CA por un canal de confianza e importa solo el certificado de la CA en el almacén de confianza del cliente.

El certificado de servidor generado dura 30 días. El inicio lo renueva si faltan tres días o menos para caducar, si faltan SAN requeridos, si el certificado falla sus comprobaciones o si falta su archivo de clave privada. La CA generada dura 365 días y se reemplaza al caducar, si su certificado falla las comprobaciones o si falta su archivo de clave privada; reemplazarla también reemite el certificado del servidor. Los clientes deben confiar en la CA de reemplazo. No hay renovación continua dentro del proceso: organiza un reinicio deliberado antes de la caducidad en despliegues de larga duración.

Si un cliente muestra una advertencia de certificado, detente y comprueba el nombre de host, los SAN, el almacén de confianza y la caducidad. No desactives la verificación ni conviertas saltarse advertencias en tu procedimiento de despliegue. HTTPS de confianza también es necesario para funciones de navegador remoto como la [instalación PWA y el acceso al micrófono](mobile.md).

## Guardar un servidor remoto {#saved-servers}

Usa **Servidores** en los ajustes locales o en un navegador emparejado si el host lo permite.

En **Configuración → Servidores**, pega una dirección o enlace de emparejamiento en **Dirección o enlace del servidor**, o escríbelo y pulsa Intro. Esto guarda el servidor sin abrir un proyecto. **Editar servidor** cambia la **URL** o el **Nombre** opcional; renombrar con la misma URL y política TLS funciona sin conexión. Tras confirmar, **Eliminar** cierra las pestañas de ese servidor en esta ventana y quita sus accesos recientes. Para los proyectos temporales, elige **Conservar** o **Descartar**; **Descartar** borra sus archivos y conversaciones. Los demás proyectos y conversaciones siguen en el servidor.

El anfitrión de CodeNomad necesita OpenSSH y CodeNomad ya debe estar en ejecución en el destino. En **Configuración → Servidores**, elige **Añadir servidor SSH**. Introduce la **URL** de CodeNomad vista desde el host SSH, el **Host SSH (opcional)** o alias y pulsa **Guardar**. El perfil se guarda sin conexión. OpenSSH requiere autenticación por clave y una clave de host verificada en `known_hosts`. Inicia sesión en CodeNomad en ese servidor; se comprueban los certificados HTTPS.

El editor del servidor tiene la casilla **Omitir la verificación TLS**. El campo **Dirección o enlace del servidor** solo ofrece esta opción tras un fallo de certificado para esa dirección; cambiar la dirección borra la elección. El emparejamiento siempre verifica TLS.

## Abrir un proyecto remoto en una pestaña {#remote-project-tabs}

En una pestaña vacía, elige **Explorar** y selecciona un servidor. Pega la dirección o el enlace de emparejamiento en **Dirección o enlace del servidor** para guardarlo. Inicia sesión si se te pide. Selecciona una carpeta para explorarla; pulsa Intro en el campo de ruta o elige **Abrir** para abrirla. **Volver a Explorar** vuelve a la lista de servidores.

Los proyectos locales y remotos comparten ventana. **Pestañas recientes** muestra los accesos directos del servidor seleccionado mientras exploras. Los proyectos abiertos aquí conservan el icono y el nombre del servidor en la lista mixta. [Restaurar pestañas remotas](projects.md#restore-remote-tabs).

En **Configuración → Servidores**, **Abrir** selecciona el servidor en **Explorar** y reutiliza una pestaña vacía si hay alguna abierta.

### Volver a conectar un servidor guardado {#connect-server}

Si el emparejamiento caducó, pega un enlace nuevo para la misma dirección en el formulario de conexión del servidor o proyecto.
