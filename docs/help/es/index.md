# CodeNomad

El cliente nativo en Rust de OpenCode para desarrolladores: un espacio de trabajo para escritorio, navegador y móvil, con `codenomad-rs`, pensado para gestionar muchos agentes, proyectos, conversaciones largas y worktrees de Git.

[Descargar CodeNomad](download.md)

{{tour-video}}

## Delega el trabajo largo a las Misiones {#missions}

Describe el resultado. El coordinador planifica tareas, las delega en conversaciones de OpenCode y presenta sus resultados. Elige un inicio único, programado o por evento. Una misión creada en el formulario queda en pausa por defecto; activa **Iniciar automáticamente** para iniciarla tras crearla. Una creada por un agente empieza enseguida, salvo que tenga una programación. Consulta [Misiones](missions.md). Consulta [Guiones](playbooks.md).

## Sigue trabajando desde tu teléfono {#phone-access}

Control remoto empareja un teléfono, una tableta u otro ordenador con tu backend de CodeNomad en ejecución mediante un enlace de un solo uso o un código QR, sin abrir un puerto de red entrante. Desde el teléfono puedes seguir las conversaciones y responder preguntas y permisos; los proyectos, las credenciales y la ejecución de los agentes permanecen en el equipo anfitrión. Consulta [Control remoto](remote-control.md) y [Acceso móvil](mobile.md).

## Oriéntate en historiales largos {#large-histories}

Busca en todo el historial almacenado de una conversación, o clasifica los resultados del proyecto abierto y sus worktrees, incluidos la salida de las herramientas y el razonamiento cuando los necesites. La línea de tiempo de mensajes salta por sesiones largas sin cargar todos los mensajes intermedios. Consulta [Historial, búsqueda y limpieza](history.md).

## Lee esto primero {#read-this-first}

CodeNomad conecta tu espacio de trabajo a un servicio compartido de OpenCode en segundo plano. Las sesiones y los mensajes pertenecen a OpenCode; las pestañas, los borradores del editor de mensajes y la disposición pertenecen al cliente CodeNomad. Cerrar una pestaña de proyecto cierra el proyecto en CodeNomad; las sesiones siguen ejecutándose en OpenCode y vuelven a aparecer al reabrir el proyecto. Cerrar CodeNomad no detiene OpenCode.

1. Comprueba los [requisitos del equipo anfitrión](install.md#requirements) y la [configuración de OpenCode](opencode.md).
2. [Abre un proyecto](projects.md) y elige los controles Agente, Modelo y Razonamiento de la conversación.
3. Comprueba el ámbito afectado antes de cambiar credenciales, reiniciar un servicio o eliminar el historial. Otros clientes pueden usar el mismo servicio nativo.

El sitio público de ayuda funciona sin CodeNomad, sin su backend y sin iniciar sesión. **Ayuda → Ayuda de CodeNomad** en escritorio y **Abrir ayuda** en la paleta de comandos lo abren por separado en el idioma actual de la interfaz. Los cambios de idioma no traducen las conversaciones almacenadas.

La aplicación de escritorio abre una ventana nativa de **Configuración**, incluso desde un proyecto remoto guardado. En el navegador y las aplicaciones móviles, los ajustes aparecen en la vista principal. Rutas como **Configuración → Proveedores** señalan la misma sección en ambas vistas.

Para un espacio de trabajo de navegador independiente en un equipo preparado, la [guía del servidor](server.md) explica cómo ejecutar `codenomad-rs` y sus requisitos de autenticación y TLS:

```sh
codenomad-rs serve --generate-token
```

## Elige tu cliente {#choose-your-client}

| Función | Escritorio local | Navegador directo (WASM) | Aplicación Android y Control remoto |
| --- | --- | --- | --- |
| Proyectos, conversaciones, archivos e historial | Carpetas del backend y sesiones nativas | Carpetas y sesiones del servidor conectado | Superficies autorizadas del espacio de trabajo anfitrión (Android usa el selector de archivos del sistema para adjuntos y archivos guardados) |
| Ajustes y ventanas | Ajustes nativos y varias ventanas de escritorio | Ajustes integrados | Ajustes integrados en móvil y web; ventana nativa en escritorio |
| Vista previa de navegador de la sesión | WebView nativo (WebView2, WKWebView, WebKitGTK) en Windows, macOS y Linux | Iframe donde esté disponible | WebView de Android en la aplicación Android; iframe en un navegador mientras el anfitrión permita las vistas previas web |
| Automatización nativa de escritorio/navegador | Ventanas y vistas previas abiertas, también en otros ordenadores conectados al servidor | No sustituye la automatización nativa de escritorio | Ventanas de la aplicación de escritorio en un ordenador vinculado; los teléfonos y navegadores no se pueden automatizar |
| Autenticación | Inicialización local o sesión con contraseña | Contraseña en el bucle local del anfitrión; [vinculación por HTTPS directo](remote-control.md#direct-https) desde otro dispositivo | [Vinculación por enlace o QR](mobile.md#connect) mediante Control remoto o HTTPS directo |
| Instalación y actualizaciones | App nativa con actualizaciones firmadas | Aplicación web servida por `codenomad-rs` | APK Android `arm64` con actualización integrada, app iPhone/iPad instalada manualmente o navegador móvil |

Consulta las limitaciones en [Vistas previas y SideCars](browser-sidecars.md), [Control remoto](remote-control.md) y [Acceso móvil](mobile.md). Las rutas de los proyectos se resuelven en el anfitrión conectado.

## Comprende quién conserva cada estado {#state-and-scope}

| Término | Significado en CodeNomad |
| --- | --- |
| Pestaña de proyecto / espacio de trabajo / instancia | Una conexión de CodeNomad a una carpeta abierta explícitamente; varias pestañas pueden usar el servicio compartido. |
| Conversación / sesión | Historial y ejecución nativos de OpenCode asociados a su directorio. |
| Familia | Una conversación y sus subsesiones recursivas; relevante para movimientos, actividad y controles de Misiones. |
| Worktree | Una copia de trabajo propia del repositorio seleccionada para explorar o ubicar sesiones. Explorarla no mueve una conversación. |
| Location | Contexto de ejecución nativo de OpenCode con ámbito de directorio; cerrar una pestaña de proyecto solo cierra el proyecto en CodeNomad, sin descargar la Location nativa. |
| Backend de CodeNomad | El servidor que proporciona el espacio de trabajo, Git, la autenticación y la conectividad de los clientes. Su cuenta y su entorno determinan el acceso del backend al sistema de archivos. |
| Configuración | Ajustes de CodeNomad en el directorio de configuración del servidor; los ajustes Global/Proyecto de OpenCode tienen su propio ámbito nativo. |
| Ventana | Sus propias pestañas, navegación, borradores y vista restaurada. El historial nativo se comparte, no se copia para cada ventana. |
| Perfil de datos de escritorio | Almacenamiento nativo/del cliente elegido en Configuración; no aísla automáticamente las sesiones de OpenCode ni toda la configuración compartida. |

La raíz del espacio de trabajo limita qué carpetas abre CodeNomad; no es un entorno aislado para el agente. Revisa la [seguridad](security.md) antes de exponer un equipo o permitir acceso amplio a las herramientas.

## Explora por tarea {#explore-by-task}

| Tarea | Guía |
| --- | --- |
| Instalar o servir el espacio de trabajo | [Instalación](install.md), [Referencia del servidor](server.md), [Red y TLS](remote-access.md) |
| Trabajar con varias copias de trabajo y conversaciones | [Proyectos](projects.md), [Conversaciones](conversations.md), [Archivos](files.md) |
| Buscar en el historial o limpiarlo de forma segura | [Historial](history.md) |
| Configurar los permisos de una conversación o responder a solicitudes | [Modos de permisos](permissions.md#conversation-mode), [Preguntas y permisos](permissions.md) |
| Coordinar trabajo acotado o programado | [Misiones](missions.md) |
| Configurar la ejecución y las integraciones | [OpenCode](opencode.md), [Proveedores](providers.md), [Integraciones](integrations.md) |
| Conectar otro dispositivo | [Control remoto](remote-control.md), [Seguridad](security.md), [Móvil](mobile.md) |
| Adaptar el espacio de trabajo | [Configuración](settings.md), [Atajos](shortcuts.md), [Voz](voice.md), [Extensiones](extensions.md) |
| Gestionar la aplicación nativa | [Escritorio](desktop.md), [Vistas previas de navegador y SideCars](browser-sidecars.md), [Actualizaciones](updates.md) |
| Diagnosticar o contribuir | [Solución de problemas](troubleshooting.md), [Informes de errores y compilaciones desde el código fuente](support.md), [Apoyar a CodeNomad](sponsor.md) |

## Supervisa el trabajo sin modificarlo {#monitor-work}

El panel Estado muestra el uso del proveedor de la sesión activa y los Shells nativos en segundo plano. El estado de las conversaciones y la actividad de sus descendientes identifican sesiones que están trabajando, compactándose o esperando entrada. Supervisar un Shell en segundo plano es distinto de enviar una solicitud Shell desde el editor de mensajes o usar un SideCar de terminal alojado por separado.

1. Abre **Estado → Shells en segundo plano** para la Location de la conversación seleccionada (o el espacio de trabajo abierto si no hay una conversación seleccionada).
2. Los comandos en ejecución enviados explícitamente al segundo plano ocupan una sola línea cada uno, con un indicador de estado discreto; los comandos largos se truncan. Haz clic en el comando, o dale el foco y pulsa Entrar o Espacio, para abrir su ventana de salida.
3. Pasa el cursor sobre el comando, dale el foco con el teclado o mantenlo pulsado en una pantalla táctil para ver el comando completo y su estado, además de la carpeta, el shell, el PID, el código de salida y las fechas de inicio y fin disponibles. Pulsa Escape o toca fuera para cerrar estos detalles.
4. La papelera está a la derecha, fuera del campo del comando. Para un shell en ejecución, elige **Detener y eliminar** y confirma; si aún se muestra una entrada finalizada, elige **Eliminar** y confirma. La papelera actúa sobre el shell sin abrir su salida.

Eliminar un Shell en ejecución detiene ese proceso; cerrar su ventana de salida no lo detiene.

Si un resultado es incierto, actualiza el estado autoritativo antes de reintentar una modificación; no vuelvas a enviarla solo porque se haya perdido una notificación o un evento.
