# Acceso remoto directo

Los demás dispositivos se vinculan por HTTPS, directamente o mediante el [Control remoto](remote-control.md). El HTTP sin cifrar y el inicio de sesión con contraseña se limitan al bucle local del equipo anfitrión.

## Elegir una vía de acceso {#access-paths}

| Vía | Qué debes administrar |
| --- | --- |
| Navegador en el mismo equipo | Mantén la escucha en loopback; usa la URL local indicada. |
| LAN o VPN | Escucha en una interfaz HTTPS accesible, restringe el acceso en el cortafuegos y vincula el dispositivo. |
| Proxy inverso | Usa TLS de confianza para la dirección pública y conecta el servidor por [HTTPS](#upgrading). Vincula el dispositivo en la dirección pública. |
| Control remoto | Vincula el dispositivo mediante el túnel sin abrir un puerto de entrada. |
| Servidor SSH guardado | Reenvía la conexión al bucle local del servidor de destino e inicia sesión allí. Consulta [Guardar un servidor remoto](#saved-servers). |

Escuchar en una dirección no crea reglas de cortafuegos, reenvío de puertos, DNS ni VPN. No publiques en Internet un listener HTTP sin autenticar. Una raíz de espacio de trabajo no es un entorno aislado de seguridad; lee [Seguridad](security.md) antes de exponer el servidor.

## Activar el acceso directo {#enable-direct-access}

1. En el anfitrión, abre **Configuración → Acceso remoto** y expande **Acceso directo (red local, avanzado)**.
2. Activa **Permitir conexiones desde otras IP** en **Modo de escucha**, elige **Confirmar**, elige **Archivo → Salir por completo** y vuelve a abrir CodeNomad.
3. Usa una dirección LAN o Tailscale de **Direcciones accesibles**, o [configura un alias DNS](#upgrading). Para una dirección directa con un certificado generado, CodeNomad lo verifica mediante el enlace o el código QR de emparejamiento. Los navegadores y los alias configurados usan [TLS de confianza](#tls).
4. En **Control remoto** → **Emparejamiento HTTPS directo**, selecciona esa dirección en **Dirección HTTPS** y elige **Crear enlace de emparejamiento HTTPS**. En **Conectar otro dispositivo**, escanea el QR de vinculación o abre el enlace de un solo uso en el otro dispositivo. El túnel puede permanecer detenido.
5. Para volver a conectar desde el mismo navegador vinculado, abre su dirección HTTPS. En **Direcciones accesibles**, **Mostrar QR** muestra la dirección sin código de vinculación.

La sección se abre automáticamente cuando el servidor escucha fuera de `localhost`. Para dejar de escuchar en interfaces de red, desactiva la opción, elige **Archivo → Salir por completo** y vuelve a abrir CodeNomad, o inicia el servidor con escucha en bucle local. Hasta entonces, el servidor sigue escuchando. Si también usas un proxy inverso, elimina su ruta para cerrar el acceso por el proxy.

Para usar otro puerto HTTPS, escríbelo en **Puerto** dentro de **Modo de escucha** (de 1024 a 65535; vacío para 9898), elige **Guardar**, después **Archivo → Salir por completo**, y vuelve a abrir CodeNomad. Si el puerto está ocupado al iniciar, CodeNomad usa uno libre y lo muestra en **Direcciones accesibles**. Los dispositivos emparejados por HTTPS directo deben emparejarse de nuevo tras cambiar el puerto.

### Servidor sin pantalla en una red local {#headless-local-network}

1. Inicia el servidor en una interfaz accesible. Ejecutar `serve` sin `--remote-control` sigue requiriendo una contraseña (`CODENOMAD_SERVER_PASSWORD`, `--password` o un `auth.json` guardado), `--generate-token` o `--dangerously-skip-auth` (consulta [Autenticación](security.md#authentication)). Con el certificado generado, pasa `--tlsSANs` con la dirección IP o el nombre de host que usarán los clientes:

```sh
codenomad-rs serve --host 0.0.0.0 --tlsSANs 192.0.2.10
```

2. Al iniciarse en un terminal con una dirección HTTPS directa elegible, el arranque muestra el comando `codenomad-rs pair` que debes ejecutar (no imprime ninguna credencial de emparejamiento al iniciar). Ejecuta `codenomad-rs pair` en un terminal del equipo anfitrión, con el usuario del servidor y la misma configuración (`--config <path>` o `CLI_CONFIG` si se usan).
3. Si el servidor tiene varias direcciones HTTPS directas, `pair` usa la recomendada y lista las demás. Pasa `--address <address>` (por ejemplo, `codenomad-rs pair --address 192.0.2.10` o `codenomad-rs pair --address https://192.0.2.10:9898`) para elegir una dirección concreta o para emitir un enlace directo aunque haya un túnel de [Control remoto](remote-control.md) activo.
4. Abre el enlace de un solo uso o escanea el código QR en el dispositivo de destino. Las aplicaciones de CodeNomad verifican el certificado generado con el enlace. Los navegadores muestran una advertencia hasta que confían en el certificado; consulta [Configurar TLS de confianza](#tls).

### Matriz de direcciones de escucha {#binding-matrix}

`--host` usa por defecto `127.0.0.1`; `localhost` se normaliza a esa dirección. Se aplican las siguientes reglas a los listeners activados:

| Inicio/modo | HTTP escucha en | HTTPS escucha en |
| --- | --- | --- |
| Independiente, solo HTTPS (predeterminado) | Solo el listener privado de loopback | `--host` |
| Independiente, solo HTTP | Solo `127.0.0.1` | No activado |
| Independiente, ambos listeners | `127.0.0.1` independientemente de `--host` | `--host` |
| Backend nativo de escritorio | Su listener HTTP permanece en `127.0.0.1`, incluido su listener interno del anfitrión | `--host` cuando HTTPS está activado |

Una dirección de enlace HTTPS explícita debe ser de bucle local, IPv4 privada o IPv6 local única. El servidor rechaza las direcciones públicas explícitas. `0.0.0.0` escucha en todas las interfaces IPv4; `::` escucha en todas las interfaces IPv6 y acepta IPv4 solo si se puede configurar la doble pila. Usa una dirección accesible en el navegador. `--host` no admite identificadores de zona IPv6.

Un inicio HTTPS independiente sin `--remote-control` requiere una contraseña configurada o un token de inicialización (consulta [Autenticación](security.md#authentication)); después puedes emparejar dispositivos desde un terminal con `codenomad-rs pair` o desde la interfaz local. Si usas un certificado generado, sustituye `192.0.2.10` por la dirección anunciada que usará el cliente:

```sh
codenomad-rs serve --host 0.0.0.0 --https=true --http=false --tlsSANs 192.0.2.10
```

Para HTTP solo en bucle local:

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true
```

No supongas que el puerto es 9898 o 9899: los puertos omitidos pueden cambiar si están ocupados. Un `--https-port` explícito distinto de cero, o un `--http-port` con HTTP activado, fija el puerto y falla si no puede escuchar; `0` pide al sistema operativo que asigne uno. Las **Local Connection URL** y **Remote Connection URL** indicadas, y las **Direcciones accesibles** actualizadas, son autoritativas para esa ejecución. Consulta la [referencia completa de la CLI del servidor](server.md).

## Política del administrador {#administrator-policy}

Un administrador puede fijar la dirección de escucha con `CODENOMAD_LOCKED_HOST` en el equipo y reiniciar CodeNomad. Tiene prioridad sobre `--host`, `CLI_HOST` y **Permitir conexiones desde otras IP**. Usa una IP de intranet para HTTPS directo o `127.0.0.1` para acceso local. `CODENOMAD_REMOTE_CONTROL=disabled` desactiva el túnel y bloquea tanto nuevos emparejamientos como credenciales existentes, incluido HTTPS directo. Consulta la [política de administración](remote-control.md#administrator-policy). En el escritorio, reinicia con **Archivo → Salir por completo**: al cerrar las ventanas, el servidor sigue activo.

## Direcciones HTTPS aceptadas {#upgrading}

Para un alias DNS o un proxy inverso, indica en `CODENOMAD_ALLOWED_ORIGINS` orígenes exactos separados por comas, por ejemplo `https://code.example.test,https://vpn.example.test:8443`. Incluye el esquema, el host y el puerto si no es el predeterminado; omite rutas, credenciales y comodines. El servidor quita los espacios en blanco de los extremos, omite entradas vacías y rechaza el inicio si hay una entrada no válida. Solo las entradas HTTPS amplían los orígenes aceptados por el listener directo; también pueden servir para emparejar si no son direcciones de bucle local ni no especificadas. Tras reiniciar, selecciona el origen que usará el dispositivo en **Dirección HTTPS** o ejecuta `codenomad-rs pair --address <origin>` para [emparejar por HTTPS directo](remote-control.md#direct-https).

Para usar este ejemplo con un proxy en el mismo anfitrión, el servidor debe tener ya una contraseña. Si el perfil es nuevo, completa primero la [configuración inicial en el anfitrión](security.md#bootstrap).

```sh
CODENOMAD_ALLOWED_ORIGINS=https://code.example.test codenomad-rs serve --host 127.0.0.1
```

Configura en el proxy un certificado para `code.example.test` en el que confíen los clientes. Haz que el proxy se conecte a la dirección HTTPS que muestra el servidor, conservando el encabezado `Host` original y el encabezado `Origin` si está presente. El proxy debe confiar en el certificado del servidor y verificar su nombre o IP. Si usas un certificado generado, añade el nombre o la IP del servidor mediante `CLI_TLS_SANS` cuando sea necesario.

Si la interfaz se aloja por separado, despliégala y recarga las pestañas y ventanas abiertas antes de actualizar el servidor. Si el servidor proporciona la interfaz, recárgalas después de actualizarlo.

Usa el bucle local del host para gestionar Control remoto (`/api/remote-control/`), el puente de plugins (`/api/opencode-plugin/`), los proxies de ventanas remotas (`/api/remote-proxy/`), los cambios de contraseña y la inicialización por token. Las páginas de SideCar (`/sidecars/`) y sus WebSockets usan por defecto el bucle local. Activa **Abrir SideCars por HTTPS** en **Configuración → SideCars** en el host para permitirlos en [navegadores emparejados por HTTPS directo](remote-control.md#direct-https), incluidos los alias configurados. El túnel bloquea ambos.

Las API de registro `/api/sidecars` están disponibles para los clientes locales y los dispositivos emparejados. El contenido de las vistas previas web (`/previews/`) requiere un token de capacidad válido y el ajuste **Vistas previas web** del anfitrión. Para gestionar servidores, consulta [Guardar un servidor remoto](#saved-servers).

## Configurar TLS de confianza {#tls}

### Proporcionar tu propio certificado {#custom-certificates}

1. Usa un certificado cuyos nombres alternativos del sujeto (SAN) cubran la dirección que abre el navegador: la IP anunciada o el nombre de host de un [alias HTTPS configurado](#upgrading). Para una IP de una LAN privada, usa la [CA local generada](#generated-certificates) u otra en la que confíe el navegador.
2. Proporciona `--tls-key <path>` y `--tls-cert <path>` como archivos PEM. Añade `--tls-ca <path>` si necesitas una cadena de certificados. Si un proxy inverso termina el TLS del navegador, coloca en el proxy el certificado que verá el navegador y configura por separado el certificado del servidor para la conexión HTTPS del proxy.
3. Reinicia CodeNomad, selecciona la **Dirección HTTPS** correspondiente para emparejar y abre el enlace en un navegador que confíe en el certificado de esa dirección. En el escritorio, reinicia con **Archivo → Salir por completo**: al cerrar las ventanas, el servidor sigue activo.

Los archivos de certificados personalizados se leen al iniciar y CodeNomad nunca los reescribe. Tú te encargas de renovarlos y del reinicio necesario para cargar los archivos renovados. `--tlsSANs` configura certificados generados; no puede añadir nombres a un certificado proporcionado. Protege las claves privadas y confía solo en certificados cuya identidad de anfitrión hayas verificado.

### Usar la CA local generada {#generated-certificates}

Con HTTPS activado y sin un par clave/certificado proporcionado, CodeNomad crea una CA local y un certificado de servidor bajo la base de configuración:

| Archivo | Finalidad |
| --- | --- |
| `tls/ca-cert.pem` | Certificado público de la CA para distribuir de forma segura a los clientes que administras. |
| `tls/ca-key.pem` | Clave privada de la CA; nunca la distribuyas. |
| `tls/server-cert.pem` | Certificado del servidor. |
| `tls/server-key.pem` | Clave privada del servidor; nunca la distribuyas. |

1. Antes de iniciar CodeNomad, añade a `CLI_TLS_SANS` los nombres DNS o IP usados para llegar al servidor por TLS, separados por comas. Para un servidor autónomo, también puedes pasar `--tlsSANs "host.example.test,192.0.2.10"`. Con un listener comodín, incluye explícitamente la IP de LAN anunciada si la usarán los clientes.
2. Reinicia el backend para generar/volver a comprobar el certificado.
3. Verifica el anfitrión/la CA por un canal de confianza y luego importa **solo el certificado de la CA** al almacén de confianza de cada cliente/navegador previsto. También puedes usar un certificado de confianza pública.

Para emparejar un navegador, usa la IP anunciada o el alias HTTPS configurado y asegúrate de que confíe en el certificado que recibe. Para un certificado generado en una dirección directa de LAN o Tailscale, [empareja CodeNomad con el enlace o el código QR](remote-control.md#direct-https); CodeNomad verifica el certificado con la huella incluida en el enlace. Los alias configurados y los certificados proporcionados usan la verificación TLS estándar.

El certificado generado dura 30 días. Se renueva al arrancar en los tres días anteriores al vencimiento, si faltan SAN, si falla la comprobación o si no está la clave. La CA dura 365 días. Se sustituye al arrancar si caduca, no pasa las comprobaciones o falta su clave; se emite otro certificado de servidor. Los navegadores deben confiar en la nueva CA. Programa un reinicio antes de que caduque.

Si hay una advertencia de certificado, comprueba el nombre del host, los SAN, el almacén de confianza y la caducidad. Usa HTTPS de confianza para el acceso remoto y el [micrófono](mobile.md#secure-context).

## Guardar un servidor remoto {#saved-servers}

Los clientes vinculados pueden usar y gestionar los mismos servidores guardados que los locales. Para una conexión directa por red, usa el enlace de vinculación HTTPS del servidor de destino. Para acceder a su escucha HTTP en bucle local, usa un servidor SSH guardado.

Si CodeNomad muestra **No es un enlace de emparejamiento para este servidor.**, copia el enlace completo del servidor que seleccionaste.

En **Configuración → Servidores**, pega una dirección o enlace de emparejamiento en **Dirección o enlace del servidor**, o escríbelo y pulsa Intro. Esto guarda el servidor sin abrir un proyecto. **Editar servidor** cambia la **URL** o el **Nombre** opcional; renombrar con la misma URL y política TLS funciona sin conexión. Tras confirmar, **Eliminar** cierra las pestañas de ese servidor en esta ventana y quita sus accesos recientes. Para los proyectos temporales, elige **Conservar** o **Descartar**; **Descartar** borra sus archivos y conversaciones. Los demás proyectos y conversaciones siguen en el servidor.

El anfitrión de CodeNomad necesita OpenSSH y CodeNomad debe estar en ejecución en el destino. En **Configuración** → **Servidores**, elige **Añadir servidor SSH**. En **URL**, introduce la **Local Connection URL** indicada en el destino (`http://127.0.0.1:<port>`). Introduce el host SSH o alias en **Host SSH (opcional)** y elige **Guardar**. OpenSSH necesita autenticación por clave y una clave de host verificada en `known_hosts`.

Abre el servidor guardado en **Explorar** e introduce su nombre de usuario y contraseña de CodeNomad si se te solicitan. El reenvío SSH llega a la escucha HTTP en bucle local del destino, donde se admite el inicio de sesión con contraseña.

El editor del servidor tiene la casilla **Omitir la verificación TLS**. El campo **Dirección o enlace del servidor** solo ofrece esta opción tras un fallo de certificado para esa dirección; cambiar la dirección borra la elección. El emparejamiento siempre verifica TLS.

## Abrir un proyecto remoto en una pestaña {#remote-project-tabs}

En la barra de pestañas, un servidor identifica un proyecto remoto y una ventana de aplicación identifica un SideCar.

En un teléfono o navegador vinculado, **Pestañas recientes** muestra primero las pestañas abiertas desde él. Para ver las del equipo anfitrión o de otro dispositivo, selecciónalo en **Explorar**. Para reunir varios dispositivos en la lista, marca sus casillas. Cada dispositivo recuerda su propia selección.

En **Explorar**, el nombre y el icono del dispositivo seleccionado usan el color de acento del tema. Los campos de dirección del servidor y de búsqueda permanecen encima de sus listas al desplazarte. **SideCars** se mantiene al pie de la columna, debajo del separador.

En una pestaña vacía, **Explorar** mantiene visibles **Este equipo** y tus servidores guardados. Para vincular uno nuevo, pega su enlace en **Dirección o enlace del servidor**. Selecciona un servidor guardado para cambiar **Pestañas recientes** a ese servidor; si hace falta iniciar sesión o aprobar el dispositivo, los controles aparecen integrados en **Pestañas recientes**. Una vez conectado, vuelve a hacer clic en el servidor activo, elige su botón **Buscar una carpeta** o pulsa `Ctrl+O` para abrir **Ir a una carpeta**, navega y elige **Abrir**.

Los teléfonos vinculados siguen visibles al explorar un servidor. Selecciona el icono del servidor en la cabecera de **Pestañas recientes** para ver su nombre y dirección. Los teléfonos vinculados solo al servidor aparecen en sus **Pestañas recientes**.

El selector de carpetas remotas se abre junto a la fila del servidor. Haz clic fuera o pulsa `Esc` para cerrarlo. En Windows, macOS y Linux, la aplicación de escritorio usa el selector del sistema para las carpetas locales. Si este no puede abrirse, se abre en su lugar el selector de carpetas de la propia aplicación.

**Pestañas recientes** agrupa las carpetas y los SideCars por el dispositivo que los abrió. Una carpeta remota abierta aquí queda en el historial de este equipo. Selecciona un teléfono vinculado para ver sus pestañas recientes y las abiertas en la última sincronización. Abrirlas aquí no las cierra en el teléfono. [Restaurar pestañas remotas](projects.md#restore-remote-tabs).

En Android e iOS, cada vinculación tiene su propio historial, tanto en la aplicación nativa como en el navegador o la aplicación web instalada.

En **Configuración → Servidores**, **Abrir** selecciona el servidor en **Explorar** y reutiliza una pestaña vacía si hay alguna abierta.

### Volver a conectar un servidor guardado {#connect-server}

Si el emparejamiento caducó, pega un enlace nuevo para la misma dirección en el formulario de conexión integrado en **Pestañas recientes** o en la fila del proyecto.
