# Vistas previas de navegador y SideCars

Las vistas previas iframe y los SideCars rechazan conexiones a las direcciones y puertos de escucha del propio CodeNomad, incluidos los alias DNS. Use el puerto independiente del servidor de su aplicación.

## Abrir el navegador de una sesión {#session-browser}

1. En la barra de herramientas de una conversación, elige **Abrir vista previa web**.
2. Introduce una **URL de vista previa** `http://` o `https://` sin credenciales y elige **Abrir vista previa**. Usa la barra de herramientas para navegar, actualizar e ir Atrás/Adelante.
3. Usa el botón de cierre de la vista previa para volver al chat. Ábrela de nuevo en la misma pestaña y conversación para continuar.

Los service workers permanecen desactivados en las vistas previas remotas.

Pulsar un enlace `localhost` o `127.0.0.1` en una conversación lo abre en la vista previa web de esa sesión, en cualquier cliente donde las vistas previas estén disponibles. A través de Remote Control cuando el host mantiene las vistas previas web desactivadas, o en un cliente donde las vistas previas no están disponibles de otro modo, esos enlaces conservan su comportamiento normal del navegador. Ctrl+clic (⌘-clic en macOS) o clic central abre el enlace en tu navegador en su lugar.

La vista previa nativa conserva la página al volver al chat o al moverla dentro de la misma ventana.

En escritorio, elige **Ventana flotante** en la barra de herramientas de la vista previa para separar la vista previa de la sesión en una ventana flotante mientras el chat permanece visible en la ventana principal. Vuelve a elegir **Ventana flotante** o el botón de vista previa de la cabecera de la conversación para acoplarla de nuevo; cerrar la ventana flotante cierra la vista previa. Los agentes pueden usar la vista previa aunque la ventana flotante esté minimizada. **Modo de comentarios** y el selector **Tamaño del viewport** siguen disponibles cuando la vista previa está acoplada.

Cada pestaña guarda su elección de chat/vista previa; la sesión guarda la URL, la plantilla de viewport y el historial compartidos. Las páginas guardadas se cargan solo al reabrir explícitamente el navegador de sesión. Se conservan URL y un cursor; formularios activos, DOM, cuerpos POST y memoria JavaScript terminan con el documento. El historial se limita a 32 URL por sesión y a un presupuesto compartido por ventana; las entradas antiguas pueden recortarse. Restaurar una URL puede cargar de nuevo la página.

Las vistas previas remotas usan el servidor del proyecto y muestran la URL de la aplicación. Cerrar la vista previa o su pestaña, desconectar el servidor o salir termina la página activa. Al reabrir se cargan la dirección y el historial, no los cambios sin guardar. Mantén privadas las direcciones internas.

En el escritorio, las vistas previas remotas se comportan como las locales: funcionan los menús contextuales, el portapapeles, arrastrar enlaces y las descargas, y también la impresión y los diálogos de página en Windows y Linux. Una dirección interna copiada de un enlace o impresa con una página solo se abre en este equipo mientras la vista previa está abierta. La cámara, el micrófono, la ubicación y las notificaciones siguen denegados. Guarda el trabajo de la página antes de cerrar.

Los controles aparecen cuando el anfitrión y el servidor del proyecto remoto confirman que las vistas previas están disponibles.

En Control remoto, **Vistas previas web** está activado por defecto en **Configuración → Acceso remoto → Control remoto** en el equipo anfitrión. Al desactivarlo se cierran las vistas previas y sus WebSockets; al recargar se oculta **Abrir vista previa web**. Cerrar sesión o revocar un dispositivo emparejado cierra sus vistas previas y sus WebSockets.

## Inicios de sesión compartidos y límites de automatización {#signins-automation}

El reinicio automatizado de escritorio (`codenomad.act`, `restart`) vuelve a iniciar el perfil, la configuración y la compilación inspeccionados. Si se restaura la ventana original, la vuelve a inspeccionar; si no, informa de su ausencia sin inspeccionar otra ventana. Una inspección que se complete correctamente durante la reconexión tiene prioridad.

Si se cancela el reinicio, usa `codenomad.inspect` con `targets: true` para listar las ventanas abiertas y luego inspecciona la que quieras mediante su `target`.

Las vistas previas nativas comparten cookies, inicios de sesión y almacenamiento de sitios entre proyectos/sesiones dentro del mismo motor de escritorio y ámbito de perfil/configuración, separados del renderer de confianza de CodeNomad. Cerrar sesión en un sitio desde una vista previa afecta a las demás que usen ese almacén. Documentos, formularios, almacenamiento de sesión, historiales de navegación y vínculos de automatización pertenecen a cada sesión.

Cada ventana de escritorio puede tener como máximo una vista previa nativa por sesión. Si una pestaña duplicada muestra **Vista previa abierta en otra pestaña**, elige **Ir a la pestaña** para encontrarla o **Abrir aquí** para moverla dentro de la misma ventana. La pestaña anterior muestra entonces el mismo mensaje. Al cerrar la pestaña que contiene la vista previa, puedes abrirla en otra.

Si varias ventanas tienen una vista previa de la misma sesión, la automatización da prioridad a una página disponible, después a una vista previa activa y, por último, a la ventana que usó más recientemente.

Mientras el proyecto esté conectado en la aplicación de escritorio, los agentes pueden abrir la vista previa de su sesión, navegar y tomar instantáneas con las herramientas de navegador de OpenCode (2.4 o posterior). La vista previa conserva la misma página al cambiar de proyecto o conversación. En Windows, la entrada y las capturas PNG también funcionan en segundo plano. Si WebView2 rechaza una operación con la vista previa oculta, muéstrala e inspecciona la página antes de volver a intentarlo. En una vista previa local, `localhost` es este equipo aunque OpenCode se ejecute en WSL.

El agente toma una instantánea antes de interactuar con la vista previa o capturarla. Si la vista previa cambia, el comando se detiene en lugar de usar otra.

En Windows, un agente puede adjuntar archivos a un formulario en la vista previa de Rune con `browser.files.upload`, sin abrir el selector de archivos. La herramienta admite hasta ocho archivos del equipo donde se ejecuta OpenCode (5 MiB en total) y requiere permiso para leerlos.

| Cliente | Implementación de vista previa | Automatización de navegador del agente | Preajustes móviles |
| --- | --- | --- | --- |
| Escritorio Windows | Vista previa integrada WebView2; descargas, diálogos e impresión | Apertura, navegación, instantáneas, entrada nativa, capturas PNG y subida mediante campos de archivo. JavaScript (`browser.evaluate`) está disponible en las vistas previas directas. | Emulación de identidad Android/Chromium, entrada táctil y densidad de píxeles |
| Escritorio macOS y Linux | Vista previa integrada WKWebView (macOS) o WebKitGTK (Linux); descargas; diálogos e impresión en Linux | Apertura, navegación, instantáneas y selección por script. No admite entrada nativa de ratón o teclado, capturas PNG, subida de archivos ni evaluación de JavaScript. | Identidad móvil WebKit y viewport CSS; límites nativos de densidad/entrada |
| Aplicación de Android | Vista previa integrada Android WebView | Sin objetivo local de escritorio | Se ajusta al área de vista previa disponible |
| Navegador web / vista remota | Alternativa iframe | Sin objetivo local de escritorio | Solo dimensiones |

Activa **Modo de comentarios** en la barra de herramientas de la vista previa (disponible en vistas previas de escritorio y web), selecciona un elemento de la página, escribe tu nota y elige **Agregar comentario** para añadirlo al borrador de la conversación. Para sitios que bloqueen la inserción en iframe en una vista de navegador, ábrelos en un navegador externo.

Los enlaces y scripts que abren una ventana nueva la abren en el navegador del sistema. Las direcciones introducidas/restauradas permiten HTTP(S) sin credenciales; los sitios también pueden abrir documentos vacíos y blob del mismo origen. Se bloquean los esquemas de archivos y de la aplicación. Las descargas se guardan en tu carpeta de descargas, sin sobrescribir archivos ni abrirse automáticamente. Se deniegan cámara, micrófono, ubicación y notificaciones; los permisos clasificados requieren consentimiento y las solicitudes desconocidas muestran un error. En Windows y Linux, las vistas previas admiten los diálogos de página `alert`, `confirm` y `prompt` y la impresión.

Guarda el trabajo de la página antes de cerrar o recargar la ventana de CodeNomad que la contiene.

## Elegir una de seis plantillas de área visible {#templates}

1. Abre el botón compacto **Tamaño del viewport** en la barra de herramientas de la vista previa (mostrado como el icono del dispositivo actual y un chevrón).
2. Selecciona un preajuste de la lista con el puntero o las teclas de flecha e Intro (`Escape` cierra la lista y devuelve el foco al botón). Usa directamente los preajustes verticales y horizontales; no hay un control de giro separado.
3. En vistas previas de escritorio, espera una recarga al activar, cambiar o salir de la emulación móvil.

| Plantilla | Área visible CSS |
| --- | --- |
| Área visible adaptable | Espacio disponible de vista previa |
| Área visible de escritorio | 1440 × 900 |
| Área visible de tableta | 768 × 1024 |
| Tableta horizontal | 1024 × 768 |
| Área visible móvil | 390 × 844 |
| Móvil horizontal | 844 × 390 |

En escritorio Windows, los preajustes móviles establecen identidad Android/Chromium, orientación, entrada táctil y densidad de píxeles (DPR 2,75) solo en la vista previa propia, recargando al entrar, cambiar o salir de la emulación móvil. En escritorio macOS y Linux, los preajustes móviles aplican una identidad móvil WebKit y ajustan el viewport CSS con independencia del zoom de la aplicación, recargando al entrar o salir de la emulación móvil; se aplican límites nativos de densidad y entrada. En la alternativa iframe del navegador web, los preajustes solo redimensionan. Los perfiles son referencias de disposición; teclados de teléfono, barras del sistema y ajustes de texto móvil quedan fuera de su alcance. Guarda el trabajo de la página antes de cambiar de preajuste porque una recarga puede descartar estado sin enviar.

## Registrar un SideCar {#register-sidecar}

1. Inicia la herramienta web por separado en el equipo del backend de CodeNomad, escuchando en `127.0.0.1:<port>`.
2. Abre **Configuración → SideCars**. Introduce **Nombre** y **Puerto**; comprueba la **Ruta base** derivada (`/sidecars/<id>`).
3. Establece **Protocolo** para que coincida con el servicio de destino y elige **Modo de prefijo**.
4. Elige **Añadir SideCar** y ábrelo desde **Explorar**. [pestañas de proyecto](projects.md#open-project).

Un SideCar en ejecución permanece en las pestañas recientes tras cerrar su pestaña.

| Opción | Efecto exacto |
| --- | --- |
| HTTPS (predeterminado del formulario) | CodeNomad conecta al destino como `https://127.0.0.1:<port>`. |
| HTTP | CodeNomad conecta al destino como `http://127.0.0.1:<port>`. Esto no cambia el ajuste TLS de la conexión pública de CodeNomad. |
| Quitar prefijo (predeterminado) | `/sidecars/<id>/path` se reenvía al destino como `/path`. |
| Conservar prefijo | `/sidecars/<id>/path` se reenvía al destino sin cambios. Configura la ruta base del servicio para que coincida. |

El registro es configuración del servidor, compartida por sus clientes; no instala ni inicia el servicio. El puerto está en el equipo del backend, no en el portátil o teléfono desde el que miras. Eliminar el registro no detiene el proceso iniciado por separado. Cerrar su pestaña tampoco lo detiene.

Si no es accesible, comprueba el proceso y el puerto en el backend. Si carga el HTML pero fallan los recursos/WebSockets, comprueba la ruta base y el modo de prefijo de la herramienta. Recrea un registro incorrecto con los ajustes previstos; no expongas públicamente el destino solo para eludir un error de proxy. Las aplicaciones SideCar pueden exponer una terminal o archivos con la autoridad de la cuenta del servidor; confía en sus usuarios y configuración.

Un SideCar es una extensión de confianza de CodeNomad, no una vista previa aislada: su página se ejecuta con el propio origen de CodeNomad, por lo que sus scripts pueden usar CodeNomad con tu acceso de sesión iniciada. Registra solo servicios cuyo código sea de tu confianza. CodeNomad no reenvía al servicio sus propias cookies de inicio de sesión, mientras que las cookies propias del servicio se conservan.

El contenido de SideCar (`/sidecars/`) y sus WebSockets requieren una conexión loopback en el anfitrión. Para abrirlos también desde otros dispositivos, activa **Abrir SideCars por HTTPS** en **Configuración → SideCars** en el anfitrión: los navegadores con sesión iniciada a través de las direcciones HTTPS de este servidor o de un origen HTTPS de `CODENOMAD_ALLOWED_ORIGINS`, como un proxy inverso TLS, podrán abrir SideCars. HTTP sin cifrar, las direcciones `localhost` y Control remoto siguen reservados al anfitrión. El registro mediante `/api/sidecars` está disponible para dispositivos emparejados y clientes directos de LAN autenticados. El contenido de las vistas previas activas (`/previews/`) está disponible mediante acceso directo por LAN con un token de capacidad válido; las vistas previas web de [Control remoto](remote-control.md#remote-surface) siguen disponibles con su token de capacidad mientras estén activadas. Consulta [Orígenes permitidos](remote-access.md#upgrading) para los requisitos del acceso directo.

Mientras exploras un servidor guardado en una pestaña vacía, **Explorar** muestra sus SideCars y actualiza su estado automáticamente. Puedes abrir cada SideCar cuando esté en ejecución. Se abre en una pestaña como vista previa web de ese servidor: aislado en su propio origen, sin el acceso ni las cookies de CodeNomad, y nunca en el navegador del sistema. Su pestaña no se restaura tras reiniciar.

## Ejemplo de OpenVSCode Server {#openvscode}

1. En el equipo del backend, ejecuta Docker con el servicio limitado a loopback:

```sh
docker run -it --init -p 127.0.0.1:8000:3000 -v "${HOME}:${HOME}:cached" -e HOME=${HOME} gitpod/openvscode-server --server-base-path /sidecars/vscode
```

2. Registra **Nombre** `VSCode`, **Puerto** `8000`, **Protocolo** `HTTP`, **Modo de prefijo** **Conservar prefijo**.
3. Verifica que la ruta base mostrada sea `/sidecars/vscode` y abre el SideCar.

Este ejemplo de shell monta tu directorio personal en el contenedor; usa un montaje más limitado si el editor solo debe acceder a eso. El `--server-base-path` del servicio debe coincidir exactamente con el registro. Detén el contenedor por separado al terminar; eliminar el SideCar no lo elimina ni borra sus archivos.

## Ejemplo de terminal ttyd {#ttyd}

1. En el equipo del backend, inicia una terminal shell con escritura limitada a loopback:

```sh
ttyd --interface 127.0.0.1 --writable zsh
```

2. Registra **Nombre** `Terminal`, **Puerto** `7681`, **Protocolo** `HTTP`, **Modo de prefijo** **Quitar prefijo**.
3. Abre el SideCar en su ruta base mostrada `/sidecars/terminal`.

La terminal se ejecuta con los privilegios de la cuenta que inició ttyd. Elige otro shell si `zsh` no está disponible. Usa el puerto real si cambiaste el predeterminado de ttyd y detenlo por separado al terminar. Autentica y protege el acceso a CodeNomad; una terminal con escritura no es un entorno aislado.
