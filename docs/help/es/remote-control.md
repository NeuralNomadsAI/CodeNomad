# Control remoto

Usa CodeNomad desde tu teléfono u otro equipo, desde cualquier lugar. No hace falta abrir puertos, ni contraseña, ni VPN: emparejas cada dispositivo con un enlace. Tu equipo debe seguir encendido con CodeNomad en ejecución; su ventana puede estar cerrada.

Para conectarte por tu propia red sin el repetidor, usa el [HTTPS directo](#direct-https).

## Iniciar y emparejar {#start-and-pair}

1. En tu equipo, abre **Configuración → Acceso remoto** y elige **Iniciar control remoto**. Espera a que aparezca **Listo para conexiones remotas**. La primera vez puede tardar un poco.
2. En **Conectar otro dispositivo**, escanea el código QR, o elige **Copiar enlace** y ábrelo en el otro dispositivo.

El enlace sirve una sola vez, durante cinco minutos. Trátalo como una contraseña: quien lo use obtiene acceso. **Crear nuevo enlace de emparejamiento** anula el anterior.

En otro equipo que ejecute CodeNomad, pega el enlace en **Configuración → Servidores → Dirección o enlace del servidor**. Conserva los datos del sitio en el navegador para seguir emparejado.

## Añadir un dispositivo desde uno emparejado {#add-device-from-paired-one}

Aprueba un dispositivo nuevo sin copiarle un enlace. Ya debe haber al menos un dispositivo emparejado del mismo modo (túnel o dirección directa).

1. En el dispositivo nuevo, abre la dirección de CodeNomad en un navegador, o escríbela en **Explorar → Dirección o enlace del servidor**, y elige **Solicitar acceso**.
2. En tu equipo o en un dispositivo emparejado que use esa misma dirección, abre **Configuración → Acceso remoto → Dispositivos emparejados**. En **Solicitud de acceso de dispositivo**, escribe el **Código de aprobación** que muestra el dispositivo nuevo y elige **Aprobar**, o elige **Rechazar**.

Una solicitud caduca a los tres minutos. Solo puede haber una en espera.

## Emparejar por HTTPS directo {#direct-https}

Úsalo en tu propia red o VPN, como Tailscale, sin repetidor. Primero [activa el acceso directo](remote-access.md#enable-direct-access). Después:

1. Abre **Configuración → Acceso remoto → Control remoto**.
2. En **Emparejamiento HTTPS directo**, elige una **Dirección HTTPS** y pulsa **Crear enlace de emparejamiento HTTPS**.
3. Escanea el código QR o abre el enlace en el otro dispositivo.

En un servidor sin pantalla, ejecuta `codenomad-rs pair`: consulta [Servidor sin interfaz en una red local](remote-access.md#headless-local-network).

### Detalles y límites {#direct-https-details}

- El enlace sigue la misma regla de un solo uso y cinco minutos, y sustituye a cualquier enlace sin usar.
- Las aplicaciones de CodeNomad comprueban un certificado generado usando el enlace. Si el certificado cambia, vuelve a emparejar. Los navegadores necesitan un [certificado de confianza](remote-access.md#tls) o muestran una advertencia.
- Estos dispositivos usan solo su dirección HTTPS. **Detener control remoto** no los desconecta.
- Un navegador conserva un emparejamiento por nombre de host: emparejar otro puerto con el mismo nombre lo sustituye.

## Gestionar los dispositivos emparejados {#paired-devices}

**Configuración → Acceso remoto → Control remoto** muestra los **Dispositivos emparejados** con su **Última actividad**. Elige **Renombrar**, o **Revocar** para cortar al momento el acceso de un teléfono perdido o de cualquier otro dispositivo.

- Un dispositivo caduca tras 30 días sin usarse.
- Se pueden emparejar como máximo 32 dispositivos. A partir de ahí, un nuevo enlace de emparejamiento sustituye al dispositivo que lleva más tiempo sin usarse. Las invitaciones y las solicitudes de acceso requieren que revoques uno antes.
- Si un dispositivo muestra **Revocación pendiente**, elige **Revocar** otra vez antes de reiniciar.
- Cambiar la contraseña del servidor o detener el control remoto no quita ningún dispositivo: elige **Revocar**.

### Volver a emparejar sin perder tu sitio {#re-pair}

1. Si un navegador muestra **Vincular de nuevo este dispositivo**, deja la página abierta: conserva tus borradores.
2. En tu equipo, crea un enlace nuevo (en HTTPS directo, con la misma dirección).
3. Abre el enlace en el mismo navegador y vuelve a la página. **Comprobar conexión** lo comprueba al momento.

En una aplicación de CodeNomad, abre el formulario de conexión del servidor y pega el enlace en **Nuevo enlace de emparejamiento**, o escanéalo. Una acción fallida no se repite sola: comprueba si se realizó antes de repetirla.

## Disponibilidad y duración {#lifetime}

- El control remoto sigue activo, y vuelve a arrancar con CodeNomad, hasta que elijas **Detener control remoto**.
- Cerrar un navegador remoto no cambia nada. Cerrar la ventana de escritorio mantiene el acceso.
- [Salir por completo](desktop.md#windows-tabs) o detener el servidor deja el control remoto sin conexión hasta el próximo inicio.
- Para usarlo sin la aplicación de escritorio, usa un [servidor independiente](server.md).

## Qué está disponible y qué no {#remote-surface}

Un dispositivo emparejado tiene un acceso amplio, no de solo lectura: puede enviar prompts, leer archivos y aprobar permisos.

| Desde un dispositivo emparejado | |
| --- | --- |
| Proyectos, conversaciones, archivos, permisos, preguntas | Sí |
| [Vistas previas web](browser-sidecars.md#session-browser) | Mientras **Vistas previas web** esté activado |
| [Voz en vivo](voice.md#conversation) | Sí |
| [Servidores guardados](remote-access.md#saved-servers) | Sí, cuando el anfitrión lo permite |
| **Reiniciar servidor** y **Detener servidor** en **Configuración → Info** | Sí. Desconectan todos los dispositivos. Tras detenerlo, vuelve a iniciar CodeNomad en su equipo. |
| Páginas de [SideCar](browser-sidecars.md#register-sidecar) | No a través del control remoto. Un navegador emparejado por HTTPS directo sí puede, con **Abrir SideCars por HTTPS**. |
| Inicio de sesión con contraseña, iniciar o detener el control remoto, enlaces de emparejamiento, revocar | Solo en el equipo, salvo lo que se indica abajo |

Desde la aplicación de escritorio también puedes gestionar un servidor con el que está emparejada: registros de OpenCode, dispositivos emparejados y sus enlaces, archivos de configuración y, en un servidor independiente, las actualizaciones.

## Servidor sin interfaz {#headless-server}

```sh
codenomad-rs serve --remote-control
```

En un terminal, esto muestra un enlace de emparejamiento y un código QR. Para un enlace nuevo, ejecuta `codenomad-rs pair` en el servidor, con el mismo usuario y con el mismo `--config` o `CLI_CONFIG` que `serve`. Si `codenomad-rs` no está en tu `PATH`, ejecútalo desde su carpeta como `./codenomad-rs` (`.\codenomad-rs.exe` en PowerShell).

Mientras el túnel está en marcha, `pair` da un enlace por el túnel; `pair --address <address>` da un enlace por HTTPS directo.

### Invitar a alguien {#invite-someone}

Una invitación es un enlace para un solo dispositivo que sigue siendo válido durante días: `codenomad-rs pair --invite --name Ada`. Dura siete días, o de 1 a 30 con `--days`. Compártelo en privado.

- `pair --invites` muestra las invitaciones y su uso.
- `pair --revoke-invite Ada` revoca una; añade `--with-devices` para revocar también el dispositivo emparejado.

Estos comandos necesitan un túnel en marcha.

## Repetidor y privacidad {#relay-privacy}

El control remoto usa [OpenTunnel](https://github.com/anomalyco/opentunnel) con una dirección aleatoria. El tráfico va cifrado hasta tu equipo, así que el repetidor no puede leerlo. Puede ver nombres de host, horarios y tamaños. Una dirección imposible de adivinar no sustituye al emparejamiento.

`CODENOMAD_REMOTE_CONTROL_API` selecciona un OpenTunnel alojado por ti. Protege la configuración de CodeNomad como una contraseña: consulta [Seguridad](security.md).

## Política de administrador {#administrator-policy}

Para prohibir el control remoto en un equipo, define `CODENOMAD_REMOTE_CONTROL=disabled` para todo el equipo, [sal por completo](desktop.md#windows-tabs) y reinicia. Esto también bloquea el emparejamiento y los dispositivos emparejados por HTTPS directo. La configuración muestra **Desactivado por el administrador**, y aún puedes revocar dispositivos.

Un valor sin definir o vacío no hace nada. Cualquier valor distinto de `disabled` (no se distinguen mayúsculas ni espacios alrededor) impide que el servidor arranque.

## Puente con Telegram {#telegram-bridge}

Consulta [Responder desde Telegram](direct.md#telegram).

## Puente con Discord {#discord-bridge}

Consulta [Responder desde Discord](direct.md#discord).

## Puente con Slack {#slack-bridge}

Consulta [Responder desde Slack](direct.md#slack).
