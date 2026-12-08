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
2. En **Modo de escucha**, activa **Permitir conexiones desde otras IP**, elige **Confirmar** y cierra todas las ventanas del perfil.
3. Antes de volver a abrir CodeNomad, establece `CLI_TLS_SANS` con las IP reales que usarán los navegadores, separadas por comas. Por ejemplo, usa `$env:CLI_TLS_SANS = "192.168.1.10"` en PowerShell o `export CLI_TLS_SANS="192.168.1.10"` en una shell POSIX. Ejecuta la aplicación de escritorio en ese terminal, revisa **Direcciones accesibles** y configura la [confianza del certificado](#tls) en el navegador.
4. En el host, pulsa **Crear enlace de emparejamiento HTTPS** en **Control remoto → Emparejamiento HTTPS directo** y abre el enlace en ese dispositivo. Consulta [Emparejar por HTTPS directo](remote-control.md#direct-https).

El ajuste se aplica al servidor de escritorio. En uno autónomo, indica `--host` al arrancar. Para volver al bucle local, desactiva el ajuste y reinicia, o usa `--host 127.0.0.1`. Gestiona el túnel y los dispositivos emparejados en [Control remoto](remote-control.md).

### Matriz de direcciones de escucha {#binding-matrix}

`--host` usa por defecto `127.0.0.1`; `localhost` se normaliza a esa dirección. Se aplican las siguientes reglas a los listeners activados:

| Inicio/modo | HTTP escucha en | HTTPS escucha en |
| --- | --- | --- |
| Independiente, solo HTTPS (predeterminado) | Solo el listener privado de loopback | `--host` |
| Autónomo, solo HTTP | `127.0.0.1` (valor predeterminado y única dirección admitida) | — |
| Independiente, ambos listeners | `127.0.0.1` independientemente de `--host` | `--host` |
| Backend nativo de escritorio | Su listener HTTP permanece en `127.0.0.1`, incluido su listener interno del anfitrión | `--host` cuando HTTPS está activado |

El listener HTTPS acepta el bucle local, IPv4 privadas, IPv6 locales únicas y enlaces comodín. Para `--host`, indica una IP o `localhost`. `0.0.0.0` escucha en todas las interfaces IPv4; `::` escucha en IPv6 y también en IPv4 si el sistema admite doble pila. Usa la dirección accesible indicada.

Para un servidor HTTPS autónomo, configura primero la administración local con el [procedimiento de inicialización](security.md#bootstrap). En el ejemplo, cambia `192.168.1.10` por la IP real del servidor en la red local:

```sh
codenomad-rs serve --host 0.0.0.0 --https=true --http=false --tlsSANs "192.168.1.10"
```

Para HTTP de bucle local, usa una contraseña configurada. En una instalación nueva, añade `--generate-token` y sigue el [procedimiento de inicialización](security.md#bootstrap).

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true
```

No supongas que el puerto es 9898 o 9899: los puertos omitidos pueden cambiar si están ocupados. Un `--https-port` explícito distinto de cero, o un `--http-port` con HTTP activado, fija el puerto y falla si no puede escuchar; `0` pide al sistema operativo que asigne uno. Las **Local Connection URL** y **Remote Connection URL** indicadas, y las **Direcciones accesibles** actualizadas, son autoritativas para esa ejecución. Consulta la [referencia completa de la CLI del servidor](server.md).

## Política del administrador {#administrator-policy}

Un administrador puede fijar la dirección de escucha con `CODENOMAD_LOCKED_HOST` en el equipo y reiniciar CodeNomad. Tiene prioridad sobre `--host`, `CLI_HOST` y **Permitir conexiones desde otras IP**. Usa una IP de intranet para HTTPS directo o `127.0.0.1` para acceso local. `CODENOMAD_REMOTE_CONTROL=disabled` desactiva el túnel y bloquea tanto nuevos emparejamientos como credenciales existentes, incluido HTTPS directo. Consulta la [política de administración](remote-control.md#administrator-policy).

## Direcciones HTTPS aceptadas {#upgrading}

El emparejamiento directo usa la IP HTTPS y el puerto anunciados tal como aparecen en el enlace. El servidor obtiene los orígenes aceptados de la IP de escucha o de las IP de interfaces con enlace comodín. Los SAN identifican hosts para la validación TLS; las escrituras del navegador deben proceder del origen correspondiente.

Usa HTTP de bucle local para contraseñas, el token inicial, la gestión remota y el contenido directo de [SideCars](browser-sidecars.md#register-sidecar). Consulta [Superficies disponibles y no disponibles](remote-control.md#remote-surface).

## Configurar TLS de confianza {#tls}

### Proporcionar tu propio certificado {#custom-certificates}

1. Usa un certificado cuyos SAN incluyan la IP anunciada. Para una IP privada, usa la [CA local generada](#generated-certificates) u otra CA de confianza para el navegador; las CA públicas no pueden emitir certificados para IP privadas.
2. Proporciona tanto `--tls-key <path>` como `--tls-cert <path>` como archivos PEM. Añade `--tls-ca <path>` si tu despliegue necesita una cadena/conjunto de CA.
3. Reinicia CodeNomad y abre el enlace de emparejamiento directo con esa IP en un navegador que confíe en el certificado.

Los archivos de certificados personalizados se leen al iniciar y CodeNomad nunca los reescribe. Tú te encargas de renovarlos y del reinicio necesario para cargar los archivos renovados. `--tlsSANs` configura certificados generados; no puede añadir nombres a un certificado proporcionado. Protege las claves privadas y confía solo en certificados cuya identidad de anfitrión hayas verificado.

### Usar la CA local generada {#generated-certificates}

Con HTTPS activado y sin un par clave/certificado proporcionado, CodeNomad crea una CA local y un certificado de servidor bajo la base de configuración:

| Archivo | Finalidad |
| --- | --- |
| `tls/ca-cert.pem` | Certificado público de la CA para distribuir de forma segura a los clientes que administras. |
| `tls/ca-key.pem` | Clave privada de la CA; nunca la distribuyas. |
| `tls/server-cert.pem` | Certificado del servidor. |
| `tls/server-key.pem` | Clave privada del servidor; nunca la distribuyas. |

1. Un listener comodín anuncia las IP de las interfaces. Proporciónalas explícitamente para el certificado generado: antes de arrancar usa `CLI_TLS_SANS` para la aplicación de escritorio o pasa `--tlsSANs "192.168.1.10,192.168.1.11"` a `codenomad-rs serve`, con las IP reales que usarán los navegadores.
2. Reinicia el backend para generar/volver a comprobar el certificado.
3. Verifica el host y la CA por un canal de confianza e importa **solo el certificado de la CA** en el almacén que usa cada navegador previsto.

En una red privada, confía en la CA generada en el navegador y usa la IP indicada para emparejar. Las aplicaciones nativas usan raíces WebPKI integradas e ignoran las CA del dispositivo. Empareja las aplicaciones nativas por el [túnel de control remoto](remote-control.md#start-and-pair).

El certificado generado dura 30 días. Se renueva al arrancar en los tres días anteriores al vencimiento, si faltan SAN, si falla la comprobación o si no está la clave. La CA dura 365 días. Se sustituye al arrancar si caduca, no pasa las comprobaciones o falta su clave; se emite otro certificado de servidor. Los navegadores deben confiar en la nueva CA. Programa un reinicio antes de que caduque.

Si hay una advertencia de certificado, comprueba el nombre del host, los SAN, el almacén de confianza y la caducidad. Usa HTTPS de confianza para el acceso remoto y el [micrófono](mobile.md#secure-context).

## Guardar un servidor remoto {#saved-servers}

Usa **Servidores** en los ajustes locales o en un navegador emparejado si el host lo permite.

En **Configuración → Servidores**, pega una dirección o enlace de emparejamiento en **Dirección o enlace del servidor**, o escríbelo y pulsa Intro. Esto guarda el servidor sin abrir un proyecto. **Editar servidor** cambia la **URL** o el **Nombre** opcional; renombrar con la misma URL y política TLS funciona sin conexión. Tras confirmar, **Eliminar** cierra las pestañas de ese servidor en esta ventana y quita sus accesos recientes. Para los proyectos temporales, elige **Conservar** o **Descartar**; **Descartar** borra sus archivos y conversaciones. Los demás proyectos y conversaciones siguen en el servidor.

El anfitrión de CodeNomad necesita OpenSSH y CodeNomad ya debe estar en ejecución en el destino. En **Configuración → Servidores**, elige **Añadir servidor SSH**. Introduce la **URL** de CodeNomad vista desde el host SSH, el **Host SSH (opcional)** o alias y pulsa **Guardar**. El perfil se guarda sin conexión. OpenSSH requiere autenticación por clave y una clave de host verificada en `known_hosts`. Inicia sesión en CodeNomad en ese servidor; se comprueban los certificados HTTPS.

El editor del servidor tiene la casilla **Omitir la verificación TLS**. El campo **Dirección o enlace del servidor** solo ofrece esta opción tras un fallo de certificado para esa dirección; cambiar la dirección borra la elección. El emparejamiento siempre verifica TLS.

## Abrir un proyecto remoto en una pestaña {#remote-project-tabs}

En una pestaña vacía, elige **Explorar** y luego un servidor. Pega una dirección o un enlace de emparejamiento en **Dirección o enlace del servidor** para guardar un servidor. Inicia sesión si se solicita. Haz clic en una carpeta para entrar; pulsa Enter en el campo de ruta o elige **Abrir** (la flecha) para abrirla. **Volver a Explorar** vuelve a la lista de servidores.

Los proyectos locales y remotos comparten ventana. **Pestañas recientes** muestra los accesos directos del servidor seleccionado mientras exploras. Los proyectos abiertos aquí conservan el icono y el nombre del servidor en la lista mixta. [Restaurar pestañas remotas](projects.md#restore-remote-tabs).

En **Configuración → Servidores**, **Abrir** selecciona el servidor en **Explorar** y reutiliza una pestaña vacía si hay alguna abierta.

### Volver a conectar un servidor guardado {#connect-server}

Si el emparejamiento caducó, pega un enlace nuevo para la misma dirección en el formulario de conexión del servidor o proyecto.
