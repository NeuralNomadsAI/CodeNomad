# Autenticación y seguridad

Cualquiera con acceso a CodeNomad puede ejecutar comandos, a través de OpenCode, en el equipo que lo aloja. Protege las contraseñas, los enlaces de emparejamiento y los dispositivos emparejados como las llaves de ese equipo.

## Qué puede hacer un dispositivo emparejado {#paired-device-access}

Un dispositivo emparejado tiene los mismos derechos que la aplicación en el equipo: puede ejecutar tus agentes, leer archivos, cambiar la configuración y la contraseña del servidor, y emparejar o revocar dispositivos. Empareja solo dispositivos y personas a los que confiarías el equipo entero. Consulta [qué está disponible](remote-control.md#remote-surface).

Para cortar el acceso de un dispositivo, abre **Configuración → Acceso remoto → Control remoto → Dispositivos emparejados** y elige **Revocar**.

## Elegir cómo se autentica el servidor {#authentication}

Los demás dispositivos se [emparejan](remote-control.md). En el propio equipo, la aplicación de escritorio inicia sesión sola; un navegador usa una contraseña.

| Método | Qué hace |
| --- | --- |
| Contraseña definida en la configuración | Se guarda como hash en `auth.json` y se usa en cada arranque. |
| `CODENOMAD_SERVER_PASSWORD` o `--password` | Se aplica a una ejecución y prevalece sobre la contraseña guardada. |
| `--generate-token` | Muestra un token para iniciar sesión una vez, desde el propio equipo, en un plazo de 60 segundos. |

El nombre de usuario predeterminado es `codenomad`. Es preferible la variable de entorno, desde un ajuste protegido del servicio, a una contraseña escrita en un comando, que se queda en el historial de tu shell.

Un servidor independiente necesita uno de estos métodos, o `--remote-control`, para arrancar. Con solo `--remote-control`, añade `--generate-token` si también quieres iniciar sesión desde un navegador en ese equipo.

## Crear una contraseña permanente {#bootstrap}

1. En el servidor, arranca sin variable ni opción de contraseña:

```sh
codenomad-rs serve --host 127.0.0.1 --https=false --http=true --generate-token
```

2. En un navegador del mismo equipo, abre `<Local Connection URL>/auth/token#<token>`, con la dirección mostrada y el valor que sigue a `CODENOMAD_BOOTSTRAP_TOKEN:`. No compartas esa salida.
3. Abre **Configuración → Acceso remoto → Acceso directo (red local, avanzado) → Contraseña del servidor**.
4. Elige **Configurar contraseña**, o **Cambiar contraseña** si ya hay una. Escríbela dos veces, con al menos ocho caracteres, y elige **Guardar contraseña**.

El token sirve una vez, durante 60 segundos, y no desde otro dispositivo. Si ha caducado, reinicia el servidor para obtener otro.

No edites ni publiques `auth.json`. Si no se puede leer o escribir, corrige sus permisos en lugar de desactivar la autenticación. La configuración no puede sustituir una contraseña dada al arrancar: reinicia sin ella primero.

## Inicios de sesión en el navegador y revocación {#sessions}

Un inicio de sesión en el navegador termina tras 24 horas sin uso, a los siete días en total o cuando se reinicia el servidor. También termina al cerrar sesión. Cambiar la contraseña cierra la sesión de todos los navegadores de ese usuario. Los dispositivos emparejados van aparte: revócalos uno a uno.

Después de iniciar sesión de nuevo, comprueba si tu última acción se realizó antes de repetirla.

Si crees que alguien ha entrado:

1. Corta el acceso a la red y define una contraseña nueva.
2. Reinicia el servidor (en el escritorio, **Configuración → Info → Solución de problemas → Reiniciar servidor**) para cerrar la sesión de todos los navegadores.
3. Usa **Revocar** con los dispositivos desconocidos en **Dispositivos emparejados**.
4. Elimina lo que un dispositivo revocado haya podido dejar: chats y bots desconocidos en [tus aplicaciones de chat](direct.md#chat-apps), e [invitaciones](remote-control.md#invite-someone) sin usar. Elige **Detener control remoto** si quieres cerrar también el túnel.
5. Revisa tus archivos, cuentas de proveedores y actividad de OpenCode: el trabajo empezado antes del corte puede haberse ejecutado igualmente.

## Proteger el transporte y la exposición a la red {#transport}

Los demás dispositivos se conectan solo por HTTPS. No esquives las advertencias de certificado desactivando las comprobaciones: [configura TLS de confianza](remote-access.md#tls).

`--dangerously-skip-auth` o `CODENOMAD_SKIP_AUTH` quita la contraseña en el HTTP local: cualquiera que pueda llegar a él, incluso a través de un proxy inverso, entra. Déjalo desactivado.

[Apunta los proxies inversos a la dirección HTTPS](remote-access.md#upgrading). Un proxy que usa la dirección HTTP local obtiene los mismos permisos que el propio equipo y necesita su propio control de acceso.

## Entender el límite del equipo anfitrión {#host-boundary}

CodeNomad no es un entorno aislado ni una forma de separar a varios usuarios. `--workspace-root` y `--unrestricted-root` solo cambian qué carpetas puedes abrir. Los agentes, comandos, plugins y herramientas MCP actúan con los permisos del usuario que ejecuta el servidor y con sus propias credenciales. Los ajustes del servidor y el servicio compartido de OpenCode también afectan a tus demás proyectos. Para un aislamiento real, usa cuentas de sistema separadas, contenedores o máquinas virtuales, y [permisos](permissions.md).

Una página de [SideCar](browser-sidecars.md) se ejecuta como parte de CodeNomad y puede actuar con tu sesión iniciada: añade solo servicios en los que confíes tanto como en CodeNomad. **Abrir SideCars por HTTPS**, en **Configuración → SideCars**, permite además que los usen los navegadores emparejados. La aplicación de escritorio abre algunas herramientas de su propio equipo [sin ese acceso](browser-sidecars.md#register-sidecar).

Revisa las [extensiones](extensions.md) antes de instalarlas.

## Mantener privadas las credenciales y los diagnósticos {#privacy}

OpenCode guarda tus conexiones con proveedores y tus conversaciones. CodeNomad no envía las claves de proveedores al navegador. Consulta [Proveedores](providers.md) y [Voz](voice.md#privacy) para saber quién recibe tus datos.

- Nunca pegues contraseñas, tokens, enlaces de emparejamiento ni cookies en issues, capturas de pantalla o registros compartidos.
- No subas tu carpeta de configuración: `auth.json`, `runtime.json`, las claves privadas y la identidad del túnel son secretos. Cifra sus copias de seguridad.
- Antes de compartir registros, capturas de red o conversaciones, quita claves, rutas, direcciones y nombres.

[Informar de un error](support.md#report-a-bug) no incluye en el formulario direcciones, rutas, credenciales ni conversaciones. Revisa lo que añadas tú.
