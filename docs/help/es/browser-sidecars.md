# Vistas previas de navegador y SideCars

Las vistas previas iframe y los SideCars rechazan conexiones a las direcciones y puertos de escucha del propio CodeNomad, incluidos los alias DNS. Use el puerto independiente del servidor de su aplicación.

## Abrir el navegador de una sesión {#session-browser}

1. En la barra de herramientas de una conversación, elige **Abrir vista previa web**.
2. En la barra de herramientas de la vista previa, escribe una dirección `http://` o `https://` sin credenciales en **URL de vista previa** y elige **Ir** o pulsa Intro. Usa **Volver**, **Adelante** y **Actualizar** en la barra.
3. Elige **Cerrar vista previa** para volver al chat. Vuelve a abrir la vista previa en la misma pestaña y conversación para cargar la URL guardada.

Los service workers permanecen desactivados en las vistas previas remotas.

Al pulsar un enlace `localhost` o `127.0.0.1` en una conversación, se abre en el navegador del sistema, donde la dirección apunta a tu dispositivo. Para previsualizarlo en el servidor del proyecto, elige **Abrir vista previa web** e introduce allí la URL.

Guarda el trabajo de la página, incluidos los datos de formularios sin enviar, antes de cerrar la vista previa o elegir **Abrir aquí**. Mover una vista previa flotante, cambiar de servidor o volver a conectar una vista previa remota puede recargar la página.

En escritorio, elige **Ventana flotante** en la barra de herramientas de la vista previa para separar la vista previa de la sesión en una ventana flotante mientras el chat permanece visible en la ventana principal. Elige **Acoplar en la conversación** o el botón de vista previa de la cabecera de la conversación para acoplarla de nuevo; cerrar la ventana flotante cierra la vista previa. Los agentes pueden usar la vista previa aunque la ventana flotante esté minimizada. **Modo de comentarios** y el selector **Tamaño del viewport** siguen disponibles cuando la vista previa está acoplada. Al separar y volver a acoplar la vista, se conservan la página, los datos de formularios sin enviar, los archivos seleccionados y la pestaña del agente.

Si activas la restauración al iniciar, al seleccionar una pestaña que tenía la vista previa abierta se puede volver a cargar la página en cuanto se reconecte la conversación. CodeNomad guarda la posición en el historial y hasta 64 URL por sesión, con un límite de almacenamiento compartido por ventana. Guarda los datos de los formularios antes de cerrar la página, ya que se cargará de nuevo.

Las vistas previas remotas usan el servidor del proyecto y muestran la URL de la aplicación. Al cerrar la vista previa o su pestaña, desconectar el servidor o salir, se cierra la página y se pierden los cambios sin guardar. Mantén privadas las direcciones internas.

Cerrar la vista previa conserva la dirección y el historial de esa sesión en ese servidor. Cerrar la pestaña con la vista previa abierta los borra, salvo que otra pestaña también tenga seleccionada esa vista previa. Si una dirección guardada no tiene un servidor asociado, vuelve a introducirla en el servidor que quieras usar.

**Abrir vista previa web** sigue visible en una conversación activa. El acceso a las vistas previas remotas depende de la política del host.

En el escritorio, las vistas previas remotas se comportan como las locales: funcionan los menús contextuales, el portapapeles, arrastrar enlaces y las descargas, y también la impresión y los diálogos de página en Windows y Linux. Una dirección interna copiada de un enlace o impresa con una página solo se abre en este equipo mientras la vista previa está abierta. La cámara, el micrófono, la ubicación y las notificaciones siguen denegados. Guarda el trabajo de la página antes de cerrar.

En el host, **Vistas previas web** está activado por defecto en **Configuración → Acceso remoto → Control remoto**. Al desactivarlo se bloquea el acceso y se cierran las vistas previas activas y sus WebSockets. El botón **Abrir vista previa web** sigue visible. Cerrar sesión en un navegador emparejado elimina su cookie de dispositivo y revoca el acceso a las vistas previas de ese dispositivo. También puedes cortar su acceso con [**Revocar** en el host](remote-control.md#paired-devices).

## Inicios de sesión compartidos y límites de automatización {#signins-automation}

El reinicio automatizado de escritorio (`codenomad.act`, `restart`) vuelve a iniciar el perfil, la configuración y la compilación inspeccionados. Si se restaura la ventana original, la vuelve a inspeccionar; si no, informa de su ausencia sin inspeccionar otra ventana. Una inspección que se complete correctamente durante la reconexión tiene prioridad.

Si se cancela el reinicio, usa `codenomad.inspect` con `targets: true` para listar las ventanas abiertas y luego inspecciona la que quieras mediante su `target`.

Las vistas previas nativas comparten cookies, inicios de sesión y almacenamiento de sitios entre proyectos/sesiones dentro del mismo motor de escritorio y ámbito de perfil/configuración, separados del renderer de confianza de CodeNomad. Cerrar sesión en un sitio desde una vista previa afecta a las demás que usen ese almacén. Documentos, formularios, almacenamiento de sesión, historiales de navegación y vínculos de automatización pertenecen a cada sesión.

Cada ventana de escritorio admite como máximo una vista previa nativa por sesión. Si una pestaña duplicada muestra **Vista previa abierta en otra pestaña**, elige **Ir a la pestaña** para encontrarla o **Abrir aquí** para moverla a esta pestaña. En el mismo servidor, una vista previa directa acoplada mantiene la página activa. Una vista flotante se vuelve a abrir acoplada en la dirección guardada. Cerrar la pestaña que contiene la vista previa cierra la página activa y libera la vista previa para otra pestaña.

Si varias ventanas tienen una vista previa de la misma sesión, la automatización da prioridad a una página disponible, después a una vista previa activa y, por último, a la ventana que usó más recientemente.

Mientras el proyecto esté conectado en la aplicación de escritorio, los agentes pueden abrir la vista previa de su sesión, navegar y tomar instantáneas con las herramientas de navegador de OpenCode (2.4.2 o posterior). La vista previa conserva la misma página al cambiar de proyecto o conversación. En Windows, la entrada y las capturas PNG también funcionan en segundo plano. Si WebView2 rechaza una operación con la vista previa oculta, muéstrala e inspecciona la página antes de volver a intentarlo. En una vista previa local, `localhost` es este equipo aunque OpenCode se ejecute en WSL. La vista previa de un proyecto remoto guardado pasa por su servidor; allí `localhost` es el servidor remoto.

El agente toma una instantánea antes de interactuar con la vista previa o capturarla. Si la vista previa cambia, el comando se detiene en lugar de usar otra.

En Windows, un agente puede adjuntar archivos a un formulario en la vista previa integrada con `browser.files.upload`, sin abrir el selector de archivos. La herramienta admite hasta ocho archivos del equipo donde se ejecuta OpenCode (5 MiB en total) y requiere permiso para leerlos.

| Cliente | Implementación de vista previa | Automatización de navegador del agente | Preajustes móviles |
| --- | --- | --- | --- |
| Escritorio Windows | Vista previa integrada WebView2; descargas, diálogos e impresión | Apertura, navegación, instantáneas, entrada nativa, capturas PNG y subida mediante campos de archivo. JavaScript (`browser.evaluate`) está disponible en las vistas previas directas. | Emulación de identidad Android/Chromium, entrada táctil y densidad de píxeles |
| Escritorio macOS y Linux | Vista previa integrada WKWebView (macOS) o WebKitGTK (Linux, requiere una ventana X11); descargas; diálogos e impresión en Linux | Apertura, navegación, instantáneas y selección por script. No admite entrada nativa de ratón o teclado, capturas PNG, subida de archivos ni evaluación de JavaScript. | Identidad móvil WebKit y viewport CSS; límites nativos de densidad/entrada |
| Aplicación de Android | Vista previa integrada Android WebView | Sin objetivo local de escritorio | Se ajusta al área de vista previa disponible |
| Navegador web / vista remota | Alternativa iframe | Sin objetivo local de escritorio | Solo dimensiones |

Activa **Modo de comentarios** en la barra de herramientas de la vista previa (disponible en vistas previas de escritorio y web), selecciona un elemento de la página, escribe tu nota y elige **Agregar comentario** para añadirlo al borrador de la conversación. Para sitios que bloqueen la inserción en iframe en una vista de navegador, ábrelos en un navegador externo.

En escritorio, las pestañas nuevas se abren en la misma vista previa. **Volver** regresa a la página anterior. En una vista previa web directa, las ventanas emergentes como las de inicio de sesión y las URL adicionales abiertas por un agente se abren en ventanas secundarias flotantes independientes (hasta ocho por sesión) con su propio identificador de pestaña del navegador, de modo que la página original conserva los datos del formulario. Cerrar la vista previa principal cierra sus ventanas secundarias. Las vistas previas remotas y los SideCars se mantienen en una sola vista. En Windows, las ventanas emergentes y pestañas nuevas iniciadas por un sitio requieren una acción del usuario.

Las direcciones introducidas/restauradas permiten HTTP(S) sin credenciales; los sitios también pueden abrir documentos vacíos y blob del mismo origen. Se bloquean los esquemas de archivos y de la aplicación. En escritorio, las descargas se guardan en la carpeta de descargas, conservan los archivos existentes y se abren manualmente. En Android, las vistas previas remotas bloquean las descargas; una vista previa sin restricciones entrega las URL aptas al sistema. Se deniegan cámara, micrófono, ubicación y notificaciones; los permisos clasificados requieren consentimiento y las solicitudes desconocidas muestran un error. En Windows y Linux, las vistas previas admiten los diálogos de página `alert`, `confirm` y `prompt` y la impresión.

Guarda el trabajo de la página antes de cerrar o recargar la ventana de CodeNomad que la contiene.

## Elegir una de seis plantillas de área visible {#templates}

1. Abre el botón compacto **Tamaño del viewport** en la barra de herramientas de la vista previa (mostrado como el icono del dispositivo actual y un chevrón).
2. Selecciona un ajuste con el puntero o las flechas y Enter (`Escape` cierra la lista y devuelve el foco al selector). Elige el ajuste vertical u horizontal según la orientación deseada.
3. En vistas previas de escritorio, espera una recarga al activar, cambiar o salir de la emulación móvil.

- **Viewport adaptable** usa el espacio disponible en la vista previa.
- **Viewport de escritorio (1440 x 900)**
- **Viewport de tablet (768 x 1024)**
- **Tablet horizontal (1024 x 768)**
- **Viewport móvil (390 x 844)**
- **Móvil horizontal (844 x 390)**

En Windows, los ajustes móviles aplican a la vista previa identidad Android/Chromium, orientación, entrada táctil y DPR 2,75. En macOS y Linux aplican una identidad móvil WebKit y ajustan la ventana gráfica CSS independientemente del zoom, con los límites de densidad y entrada nativos. En las tres plataformas, la página se recarga al entrar, cambiar o salir de la emulación móvil. En el iframe del navegador solo cambian las dimensiones. Estos perfiles sirven de referencia de diseño y quedan fuera de su alcance el teclado, las barras del sistema y los ajustes de texto del sistema móvil. Guarda el trabajo antes de cambiar el ajuste.

## Registrar un SideCar {#register-sidecar}

1. Inicia la herramienta web por separado en el equipo del backend de CodeNomad, escuchando en `127.0.0.1:<port>`.
2. Abre **Configuración → SideCars**. Introduce **Nombre** y **Puerto**; comprueba la **Ruta base** derivada (`/sidecars/<id>`).
3. Establece **Protocolo** para que coincida con el servicio de destino y elige **Modo de prefijo**.
4. Elige **Añadir SideCar** y luego **Abrir vista previa** junto al servicio en ejecución. [pestañas de proyecto](projects.md#open-project).

Los SideCars aparecen en **Pestañas recientes** del dispositivo que los abrió, incluso si se alojan en un servidor guardado.

| Opción | Efecto exacto |
| --- | --- |
| HTTPS (predeterminado del formulario) | CodeNomad conecta al destino como `https://127.0.0.1:<port>`. |
| HTTP | CodeNomad se conecta al servicio en `http://127.0.0.1:<port>`. La conexión pública de CodeNomad conserva su propia configuración TLS. |
| Quitar prefijo (predeterminado) | `/sidecars/<id>/path` se reenvía al destino como `/path`. |
| Conservar prefijo | `/sidecars/<id>/path` se reenvía al destino sin cambios. Configura la ruta base del servicio para que coincida. |

El registro es configuración del servidor, compartida por sus clientes; no instala ni inicia el servicio. El puerto está en el equipo del backend, no en el portátil o teléfono desde el que miras. Eliminar el registro no detiene el proceso iniciado por separado. Cerrar su pestaña tampoco lo detiene.

Si no es accesible, comprueba el proceso y el puerto en el servidor. Si el HTML carga pero fallan los recursos o los WebSockets, revisa la ruta base y el modo de prefijo de la herramienta. Usa **Editar** en la fila del SideCar existente, en **Configuración → SideCars**, para corregir su registro. Mantén el servicio de origen en la interfaz de bucle local. Las aplicaciones SideCar pueden dar acceso a un terminal o a archivos con los permisos de la cuenta del servidor; asegúrate de confiar en sus usuarios y su configuración.

Un SideCar es una extensión de confianza de CodeNomad, no una vista previa aislada: su página se ejecuta con el propio origen de CodeNomad, por lo que sus scripts pueden usar CodeNomad con tu acceso de sesión iniciada. Registra solo servicios cuyo código sea de tu confianza. CodeNomad no reenvía al servicio sus propias cookies de inicio de sesión, mientras que las cookies propias del servicio se conservan.

Las páginas de SideCar (`/sidecars/`) y sus WebSockets usan por defecto el bucle local del host. Para abrirlos desde otro dispositivo, activa **Abrir SideCars por HTTPS** en **Configuración → SideCars** en el host y usa un [navegador emparejado por HTTPS directo](remote-control.md#direct-https). El [túnel de Control remoto](remote-control.md#remote-surface) bloquea esas páginas y WebSockets. Los dispositivos emparejados pueden seguir usando la API de registro (`/api/sidecars`). Las vistas previas web (`/previews/`) tienen sus propios tokens de acceso y siguen disponibles mientras estén activadas.

En una pestaña vacía, **Explorar → SideCars** abre la configuración del equipo principal. Usa **Servidor** para cambiar de equipo y añadir, editar o eliminar sus SideCars. Los SideCars remotos se abren en pestañas de vista previa aisladas, sin acceso a CodeNomad ni a sus cookies.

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
