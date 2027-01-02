# Acceso remoto directo

Abre CodeNomad desde otro dispositivo por tu propia red o VPN, sin el repetidor. Para acceder desde cualquier lugar sin abrir puertos, usa el [Control remoto](remote-control.md).

Un dispositivo que se conecta directamente usa HTTPS y tiene que estar emparejado. Lee [Seguridad](security.md) antes de exponer el servidor.

## Activar el acceso directo {#enable-direct-access}

1. En el equipo que ejecuta CodeNomad, abre **Configuración → Acceso remoto** y despliega **Acceso directo (red local, avanzado)**.
2. En **Modo de escucha**, activa **Permitir conexiones desde otras IP** y elige **Confirmar**.
3. Elige **Reiniciar servidor** justo debajo.
4. [Empareja tu dispositivo](remote-control.md#direct-https) con una de las **Direcciones accesibles**.

Un navegador emparejado se reconecta abriendo la misma dirección HTTPS. **Mostrar QR** muestra esa dirección, sin código de emparejamiento.

### Detalles y límites {#direct-access-details}

- Para parar, desactiva el interruptor y elige **Reiniciar servidor**: hasta entonces el servidor sigue escuchando. Si usas un proxy inverso, quita también su ruta.
- Para cambiar el puerto HTTPS, escríbelo en **Puerto** (de 1024 a 65535, vacío para 9898), elige **Guardar** y luego **Reiniciar servidor**. Los dispositivos emparejados por HTTPS directo hay que emparejarlos de nuevo.
- Si el puerto está ocupado al arrancar, CodeNomad usa uno libre y lo muestra en **Direcciones accesibles**.
- CodeNomad no configura tu cortafuegos, la redirección de puertos, el DNS ni la VPN. Permite que solo los dispositivos que quieras lleguen al puerto.

## Elegir una vía de acceso {#access-paths}

| Quieres | Haz esto |
| --- | --- |
| Usar un navegador en el mismo equipo | No hay que cambiar nada: abre la dirección local. |
| Conectarte por tu red o VPN | [Activa el acceso directo](#enable-direct-access). |
| Poner CodeNomad tras tu propio dominio | Configura un [proxy inverso](#upgrading). |
| Conectarte desde cualquier lugar, sin puertos abiertos | Usa el [Control remoto](remote-control.md). |
| Llegar a un servidor al que accedes por SSH | [Guárdalo como servidor SSH](#saved-servers). |

### Servidor sin interfaz en una red local {#headless-local-network}

1. [Inicia el servidor en tu red](server.md#local-network).
2. En un terminal del servidor, ejecuta `codenomad-rs pair` con el mismo usuario y con el mismo `--config` o `CLI_CONFIG` que el servidor. Si arranca en un terminal, el servidor te muestra este comando.
3. Abre el enlace o escanea el código QR en el otro dispositivo.

Si hay varias direcciones, `pair` elige una y muestra las demás. Elige una con `--address`, por ejemplo `codenomad-rs pair --address https://192.0.2.10:9898`. Así también obtienes un enlace directo mientras el [Control remoto](remote-control.md) está en marcha.

### Direcciones de escucha {#binding-matrix}

- `--host` fija dónde escucha HTTPS. El valor predeterminado es `127.0.0.1` (solo este equipo); `localhost` significa lo mismo.
- HTTP sin cifrar solo escucha en `127.0.0.1`, también en la aplicación de escritorio.
- `--host` admite este equipo, una dirección IPv4 privada o una dirección IPv6 local única. No puedes indicar una dirección pública, pero `0.0.0.0` y `::` también escuchan en cualquier dirección pública que tenga el equipo: en ese caso, indica una dirección privada o usa un cortafuegos.
- `0.0.0.0` escucha en todas las interfaces IPv4. `::` escucha en todas las interfaces IPv6, y en IPv4 cuando el sistema lo permite. No se admiten identificadores de zona IPv6.

Para los puertos, consulta [Direcciones y puertos](server.md#addresses).

## Política de administrador {#administrator-policy}

Para fijar la dirección de escucha, define `CODENOMAD_LOCKED_HOST` para todo el equipo y reinicia CodeNomad (en el escritorio, elige **Configuración → Info → Solución de problemas → Detener servidor**, sal y vuelve a abrir). Prevalece sobre `--host`, `CLI_HOST` y **Permitir conexiones desde otras IP**. Usa una dirección de la intranet, o `127.0.0.1` para permitir solo este equipo.

Para prohibir el control remoto y el emparejamiento, consulta la [política del control remoto](remote-control.md#administrator-policy).

## Direcciones HTTPS admitidas {#upgrading}

Para usar tu propio dominio o un proxy inverso, indica en `CODENOMAD_ALLOWED_ORIGINS` las direcciones que abrirán los dispositivos:

```sh
CODENOMAD_ALLOWED_ORIGINS=https://code.example.test codenomad-rs serve --host 127.0.0.1
```

1. [Define una contraseña](security.md#bootstrap) en el servidor primero.
2. Da al proxy un certificado para ese nombre en el que confíen tus dispositivos.
3. Apunta el proxy a la dirección HTTPS del servidor, no a la HTTP, y conserva las cabeceras `Host` y `Origin`. El proxy debe confiar en el certificado del servidor.
4. [Empareja por HTTPS directo](remote-control.md#direct-https) con esa dirección: selecciónala en **Dirección HTTPS**, o ejecuta `codenomad-rs pair --address https://code.example.test`.

Después de actualizar el servidor, recarga las pestañas y ventanas abiertas. Si alojas la interfaz web por separado, actualízala y recárgala antes que el servidor.

### Detalles y límites {#origin-details}

- Separa varias direcciones con comas. Indica el esquema, el host y el puerto si no es el predeterminado, sin rutas, credenciales ni comodines. Una entrada no válida impide que el servidor arranque.
- Para el acceso directo solo sirven las direcciones HTTPS.
- Con un certificado generado, añade a `CLI_TLS_SANS` el nombre o la IP que usa el proxy, si hace falta.
- Un proxy que no envía ningún protocolo ALPN, como nginx, recibe el mismo certificado que las aplicaciones de CodeNomad: el primero, que caduca. Para que verifique el servidor, [usa tu propio certificado](#custom-certificates).

## Configurar TLS de confianza {#tls}

En una dirección IP directa, las aplicaciones de CodeNomad comprueban un certificado generado con el enlace de emparejamiento, así que no hay nada que instalar. Los navegadores, y tus propios dominios, necesitan un certificado en el que confíe el dispositivo: proporciona uno o instala la autoridad de certificación de CodeNomad. No desactives las comprobaciones de certificados.

Si sigue apareciendo una advertencia, comprueba el nombre o la dirección IP, la caducidad del certificado y los certificados de confianza del dispositivo.

### Usar tu propio certificado {#custom-certificates}

1. Usa un certificado que cubra el nombre o la dirección IP exactos que abre el navegador.
2. Inicia el servidor con `--tls-key <path>` y `--tls-cert <path>` (archivos PEM), y `--tls-ca <path>` si hace falta una cadena.
3. Reinicia y empareja con la **Dirección HTTPS** correspondiente.

Tú renuevas estos archivos y reinicias para cargarlos; CodeNomad nunca los reescribe. `--tlsSANs` no puede añadir nombres a tu certificado. Mantén en secreto la clave privada.

### Usar la CA local generada {#generated-certificates}

Si no tienes certificado propio, CodeNomad crea uno en la carpeta `tls/` de su [configuración](server.md#storage).

1. Añade los nombres o direcciones IP que usarán los dispositivos: `CLI_TLS_SANS`, o `--tlsSANs "host.example.test,192.0.2.10"`. Con `0.0.0.0`, incluye la IP de tu red.
2. Reinicia CodeNomad.
3. Copia `tls/ca-cert.pem` a cada dispositivo por un canal de confianza y añádelo a los certificados de confianza.

Nunca compartas `tls/ca-key.pem` ni `tls/server-key.pem`.

El certificado del servidor dura 820 días y se renueva, con la misma clave, en un arranque cuando le quedan tres días o menos. Las aplicaciones de CodeNomad emparejadas por HTTPS directo siguen emparejadas, y los navegadores que confían en la autoridad no necesitan nada. La autoridad dura diez años. Antes de que caduque, CodeNomad emite una nueva con la misma clave: copia el nuevo `tls/ca-cert.pem` en cada navegador antes de que caduque el que tiene.

Si una clave puede haberse filtrado, borra `tls/server-key.pem` y `tls/ca-key.pem` y reinicia. Después [vuelve a emparejar las aplicaciones](remote-control.md#re-pair) y sustituye la autoridad antigua en cada navegador.

## Guardar un servidor remoto {#saved-servers}

Ten a mano otros servidores CodeNomad y abre sus proyectos. En **Configuración → Servidores**, pega una dirección o un enlace de emparejamiento en **Dirección o enlace del servidor**. Los dispositivos emparejados comparten esta lista con el equipo.

Para gestionar el acceso remoto o las apps de chat de un servidor guardado, elígelo en **Servidor** en **Configuración → Acceso remoto** o **Configuración → Chat**.

**Editar servidor** cambia su **URL** o su **Nombre**. **Eliminar** cierra sus pestañas en esta ventana después de que confirmes; en los proyectos temporales, **Descartar** elimina sus archivos y conversaciones, y **Conservar** los mantiene.

Para un servidor al que se accede por SSH:

1. Inicia CodeNomad en él y comprueba que este equipo tiene OpenSSH, autenticación por clave y la clave del servidor en `known_hosts`.
2. Elige **Añadir servidor SSH**. En **URL**, escribe la dirección local del servidor (`http://127.0.0.1:<port>`), y en **Host SSH (opcional)** el host o alias. Elige **Guardar**.
3. Ábrelo desde **Explorar** e inicia sesión con su usuario y contraseña de CodeNomad.

### Detalles y límites {#saved-servers-details}

- **No es un enlace de emparejamiento para este servidor.** significa que el enlace es de otra dirección: copia el enlace completo del servidor que seleccionaste.
- **Omitir la verificación TLS** quita la comprobación de que llegas al servidor correcto: evítalo. El emparejamiento siempre comprueba el certificado.

## Abrir un proyecto remoto en una pestaña {#remote-project-tabs}

1. En una pestaña vacía, abre **Explorar** y elige un servidor guardado, o pega un nuevo enlace de emparejamiento en **Dirección o enlace del servidor**.
2. Inicia sesión si se te pide, en **Pestañas recientes**.
3. Abre ahí un proyecto reciente. Para otra carpeta, elige el botón **Buscar una carpeta** del servidor, ve a la carpeta y elige **Abrir**.

En la barra de pestañas, un icono de servidor marca un proyecto remoto.

### Detalles y límites {#remote-tabs-details}

- En un navegador remoto, **Equipo anfitrión** bajo **Explorar** muestra las pestañas abiertas directamente en el equipo que ejecuta CodeNomad, por separado de cada navegador o dispositivo emparejado.
- En un dispositivo emparejado o navegador remoto, **Explorar** muestra primero el dispositivo en uso (seleccionado de forma predeterminada aunque esté vacío), seguido del equipo anfitrión y los demás dispositivos ordenados por actividad más reciente. **Pestañas recientes** muestra las pestañas recientes y abiertas del dispositivo seleccionado; abrir una aquí la deja abierta en ese dispositivo.
- En los equipos, las carpetas locales usan el selector de carpetas de tu sistema.
- Para recuperar las pestañas tras un reinicio, consulta [Restaurar pestañas remotas](projects.md#restore-remote-tabs).

### Conectar con un servidor guardado {#connect-server}

Si el emparejamiento ha caducado, crea un enlace nuevo para la misma dirección y pégalo en el formulario del servidor, en **Pestañas recientes**.
