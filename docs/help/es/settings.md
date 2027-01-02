# Configuración y disposición

Encuentra un ajuste, qué hace y dónde se explica.

## Abrir y encontrar un ajuste {#open-settings}

1. Elige el engranaje **Abrir configuración** en la barra de pestañas. Haz clic otra vez para cerrar.
2. Elige una sección. Para saltar desde cualquier sitio a cualquier sección salvo **General**, abre la paleta de comandos (`Ctrl+Shift+P`, o `Cmd+Shift+P` en macOS) y escribe su nombre.

La mayoría de los cambios se aplican al momento. Los colores personalizados, las fuentes, los proveedores de voz y **Archivos de configuración** tienen su propio **Guardar**. La **i** junto a un ajuste lo explica.

| Sección | Qué se ajusta | Más |
| --- | --- | --- |
| **General** | Idioma, aspecto, inicio, opciones de conversación, memoria | [Idioma](#language-appearance), [memoria](#agent-memory) |
| **Chat** | Telegram, Discord y Slack | [Aplicaciones de chat](direct.md#chat-apps) |
| **Atajos de teclado** | Tus propias combinaciones de teclas | [Atajos](shortcuts.md#customize) |
| **Notificaciones** | Qué te avisa, y dónde | [Notificaciones](#notifications) |
| **Voz** | Dictado, reproducción y conversación de voz | [Voz](voice.md#configure) |
| **Acceso remoto** | Acceso desde tus otros dispositivos | [Control remoto](remote-control.md#start-and-pair), [acceso directo](remote-access.md#enable-direct-access) |
| **Servidores** | Otros servidores CodeNomad que has guardado | [Servidores guardados](remote-access.md#saved-servers) |
| **OpenCode** | Qué OpenCode se ejecuta, sus actualizaciones y registros, inicio al arrancar | [OpenCode](opencode.md) |
| **Proveedores** | Cuentas, modelos, búsqueda web e imágenes | [Proveedores](providers.md#connect) |
| **Misiones** | Valores predeterminados de las Misiones nuevas, profundidad de subagentes | [Misiones](missions.md#agents-models) |
| **Estadísticas** | Tokens y coste registrados por OpenCode | [Alcance](#settings-scope) |
| **SideCars** | Tus propias herramientas web, abiertas en una pestaña | [SideCars](browser-sidecars.md#register-sidecar) |
| **Archivos de configuración** | Archivos de configuración globales de OpenCode | [Archivos de configuración](opencode.md#configuration-files) |
| **Avanzado** | Opciones menos habituales y variables de entorno | [Avanzado](#advanced) |
| **Info** | Versión, actualizaciones, diagnósticos, reinicio del servidor y soporte | [Actualizaciones](updates.md), [informar de un error](support.md#report-a-bug) |

### Detalles y límites {#settings-scope}

- Algunas secciones y opciones solo aparecen si tu servidor y tu dispositivo las admiten.
- Desde un proyecto de un servidor guardado, los ajustes se abren en ese servidor. Donde hay un selector **Servidor**, puedes elegir otro. Las preferencias de tu dispositivo, como el idioma, el aspecto, los atajos y las notificaciones, no cambian según el servidor.
- **Estadísticas** muestra al principio todo lo del OpenCode conectado en los últimos 7 días. No es la factura de tu proveedor ni la cuota de tu plan.

## Idioma y aspecto {#language-appearance}

En **General**:

- **Idioma**: inglés, español, francés, ruso, japonés, chino simplificado, hebreo, alemán, nepalí, turco o portugués de Brasil. Solo cambia la interfaz. Los mensajes y las respuestas de los agentes conservan su idioma. Si eliges portugués de Brasil, la ayuda se abre en inglés.
- **Esquema de color**: en **Auto**, **Modo** sigue a tu sistema. **Contraste** también lo hace de forma predeterminada; elige **Activado** si cuesta leer los colores. El claro y el oscuro conservan cada uno su paleta.
- Los colores personalizados y las **Fuentes** (nombres separados por comas) necesitan **Guardar**. **Restablecer** los recupera.

La aplicación web sigue el idioma del navegador hasta que elijas uno. Añadir `?locale=fr` a su dirección lo sustituye.

## Mantener el equipo activo {#keep-computer-awake}

**General → Mantener el equipo activo mientras CodeNomad esté en ejecución** está en la aplicación de escritorio y desactivado de forma predeterminada.

- Activado: el equipo no se suspende mientras su servidor CodeNomad está en marcha, incluso con todas las ventanas cerradas.
- Desactivado: se mantiene activo solo mientras trabaja una conversación, una Misión o un shell en segundo plano.

La pantalla puede apagarse igualmente.

## Permisos de las conversaciones nuevas {#new-conversation-permissions}

**General → Permisos autónomos para conversaciones nuevas** está activado de forma predeterminada. Las conversaciones nuevas siguen entonces las reglas de permisos de OpenCode, que pueden dejar que un agente edite archivos y ejecute comandos sin preguntar. Desactívalo para que empiecen en modo **Supervisado**. Las conversaciones existentes conservan su modo: [cámbialo ahí](permissions.md#conversation-mode).

## Memoria persistente de los agentes {#agent-memory}

La memoria permite que los agentes conserven datos y preferencias útiles de una conversación a otra. Está desactivada de forma predeterminada.

1. En **General**, activa **Memoria**.
2. Elige **Acerca de ti** (todos los proyectos) o **Proyecto** (el proyecto seleccionado y sus worktrees), y abre el número de entradas para verlas.
3. Selecciona una entrada, cambia el **Título**, el **Tipo** o el **Texto**, y elige **Guardar**. Para descartarla, elige **Olvidar** en su menú.

**Ordenar** pide confirmación y abre una conversación nueva que revisa las entradas y fusiona las duplicadas.

- **Olvidar** hace que los agentes dejen de usar una entrada, pero el historial Git local conserva su texto.
- Una entrada nueva con un título igual o un texto muy parecido sustituye a la antigua. Git conserva el texto anterior.
- Desactivar la memoria conserva las entradas. Las instrucciones de memoria ya dadas a una conversación pueden quedarse si falla su eliminación.
- **Requiere revisión** marca una entrada que podría saltarse protecciones o exponer credenciales. Los agentes no la ven hasta que la corrijas u olvides.

### Detalles y límites {#agent-memory-details}

- Hasta 60 entradas sobre ti y 200 por proyecto, con títulos de hasta 60 caracteres y textos de hasta 2000. Cuando está llena, fusiona u olvida entradas.
- **Nuevo** y **Modificado** muestran lo que ha cambiado desde tu última visita.
- La memoria se queda en el servidor CodeNomad y no se sincroniza. Sin Git en él, es de solo lectura.
- En un proyecto abierto a través de un servidor guardado, es la memoria de ese servidor.

## Paneles y secciones de Estado {#panels-status}

Muestra u oculta los paneles laterales con **Panel izquierdo** y **Panel derecho** en las esquinas de la cabecera, y arrastra el borde interior de un panel para cambiar su tamaño. En una ventana estrecha, el panel se abre sobre la conversación.

**Personalizar panel derecho** elige las pestañas y las secciones de **Estado**. Arrastra las pestañas para reordenarlas (en una pantalla táctil, mantén pulsada primero la pestaña si no caben todas), arrastra una sección por su asa para moverla y usa **Restablecer** para recuperar la disposición original. Las nuevas pestañas de proyecto se abren en la primera pestaña visible (**Estado** de forma predeterminada).

- Ocultar una sección no desactiva su servicio ni retira permisos.
- La casilla **Misiones** también [desactiva las Misiones](missions.md#activation), y la casilla de una extensión [ejecuta su código](extensions.md#activate-scope) en todos los proyectos.

## Detalle de la transcripción y tamaño del campo de mensaje {#transcript-composer}

**Contenido de los mensajes**, en una conversación, elige [cuánto detalle ves](history.md#operation-reference). Ocultar nunca borra nada ni libera contexto. Para hacer más alto el campo de mensaje, arrastra su control de tamaño.

En **General**:

| Opción | Predeterminado | Efecto al activarla |
| --- | --- | --- |
| **Mostrar la línea de tiempo de mensajes** | Activada | Muestra la [línea de tiempo](history.md#timeline-navigation). |
| **Colocar las flechas de primer/último mensaje bajo la línea de tiempo** | Desactivada | Mueve las dos flechas. |
| **Dividir los diffs de las llamadas a herramientas** | Activada | Muestra los cambios en paralelo en lugar de en una columna. |
| **Expandir subsesiones automáticamente** | Activada | Abre una rama de la lista cuando sus subsesiones empiezan a trabajar o te necesitan. |
| **Poner en cola los prompts enviados** | Desactivada | Un mensaje enviado mientras el agente trabaja [espera su turno](conversations.md#follow-ups) en lugar de intervenir. |

## Notificaciones e insignias {#notifications}

En **Notificaciones**, elige para cada tipo de evento dónde aparece: **En pantalla** (una burbuja temporal), **Historial** (la campana de la barra de pestañas) y **Sistema** (tu sistema operativo). Los errores aparecen siempre en pantalla y en el Historial.

| De forma predeterminada | Aparece |
| --- | --- |
| **Una sesión espera tu respuesta**, **Una sesión ha terminado**, **Mensajes directos** | Sistema |
| **Actualizaciones** | En pantalla, Historial y Sistema |
| **Git y archivos**, **Proyectos y pestañas**, **Mensajes de OpenCode y de los plugins** | En pantalla e Historial |
| Los demás | En pantalla |

- Los dos primeros eventos se refieren a las conversaciones principales, no a los subagentes. No se anuncia una conversación que detienes tú.
- Las notificaciones del sistema necesitan tu permiso; **Solicitar permiso** lo pide de nuevo. Aparecen cuando CodeNomad no tiene el foco, o siempre con **Notificar cuando la app tenga el foco**.
- Las aplicaciones de Android e iOS muestran notificaciones del sistema mientras están conectadas; al tocar un aviso de un mensaje directo se abre ese hilo en su servidor. Con la aplicación suspendida, solo llegan las [**Notificaciones push**](#notification-details) de un navegador o de la aplicación web de la pantalla de inicio.

### Avisos en el teléfono e icono de la aplicación {#notification-details}

- **Notificaciones push** envía avisos de **Mensajes directos**, **Requiere entrada** y **Sesión completada** a un navegador compatible o a la aplicación web instalada, por HTTPS; en iOS, añade antes CodeNomad a la pantalla de inicio. Los avisos no llevan el texto de los mensajes. Desemparejar o revocar el dispositivo los detiene.
- El icono de la aplicación cuenta las entradas sin leer del Historial. Con **Mostrar el estado de las conversaciones**, cuenta las conversaciones que te esperan o que han terminado y aún no has visto; en Windows, la barra de tareas muestra además una barra ámbar mientras una espera y una barra en movimiento mientras una trabaja.

## Opciones avanzadas {#advanced}

| Opción | Predeterminado | Efecto |
| --- | --- | --- |
| **Limpieza automática de sesiones en blanco** | Activada | Al crear una conversación [se eliminan las vacías](history.md#delete-scrub) del proyecto. |
| **Mantener los marcadores de subagentes inactivos** | Activada | Mantiene un marcador no visto hasta que mires, en lugar de cinco segundos. |
| **Enfocar la ventana existente en el segundo inicio** | Desactivada | Solo en la aplicación de escritorio. |
| **Saldo de créditos del proveedor** | Desactivada | Añade los saldos de créditos a **Uso**. |
| **Ocultar cambios solo de espacios** | Activada | Los archivos no preparados con solo [cambios de espacios](files.md#whitespace-line-endings) desaparecen de **Cambios**, y sus acciones en bloque los omiten. |
| **Respetar archivos .gitignore** | Desactivada | Oculta los archivos ignorados en el panel de archivos y en la búsqueda de archivos con `@`. |
| **Retener respuestas largas del asistente** | Activada | Deja de seguir una respuesta que se hace más alta que la vista. |
| **Usar la configuración regional del sistema** | Desactivada | Mantiene la interfaz en el idioma elegido mientras las fechas, horas, números y la voz del sistema siguen la configuración del sistema o del navegador. |
| **Variables de entorno** | Vacío | [Se aplican](opencode.md#session-environment) antes de cada prompt o comando que envíes. |

La restauración del estado anterior y los perfiles de datos de escritorio se explican en [Ventanas y datos del escritorio](desktop.md#preferences-startup).
