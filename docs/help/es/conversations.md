# Conversaciones

Los mensajes muestran Markdown, matemáticas LaTeX en Unicode, código, diferencias e imágenes compatibles de resultados de herramientas. Las expresiones LaTeX en línea (`$...$`, `\(...\)`) y en bloque (`$$...$$`, `\[...\]`) se muestran con tipografía Unicode legible sin alterar importes monetarios, variables de shell ni código. Los parches de varios archivos muestran los cambios por archivo hasta el límite de visualización; al copiar la salida de la herramienta se incluyen todos los archivos. **Contenido de los mensajes** cambia la visibilidad sin eliminar las partes almacenadas; [Historial](history.md#operation-reference) distingue los controles de visualización de la limpieza.

Los encabezados de razonamiento y de herramientas muestran cuánto duró cada paso, con un contador en vivo mientras se ejecuta; no se muestran duraciones inferiores a un segundo. Cuando **Tokens** se muestra en **Contenido de los mensajes** (el preajuste **Todo** lo muestra), cada mensaje del agente termina con una línea de tokens y coste después de su texto final. Esa línea suma el mensaje y los mensajes que contienen las herramientas y el razonamiento que cubre su acción **Eliminar herramientas y razonamientos de esta respuesta**, dentro de la transcripción cargada; despliégala para ver los recuentos de razonamiento y de caché.

## Diagramas Mermaid {#mermaid}

Los diagramas de flujo anchos pueden disponerse de arriba abajo para ajustarse al ancho disponible.

CodeNomad dibuja los bloques `mermaid` y `mmd` a medida que llegan líneas completas. Si una línea no se puede dibujar, el último diagrama válido puede seguir visible hasta que se cierre el bloque. Usa **Mostrar código fuente** / **Mostrar diagrama** en la cabecera del código; Copiar conserva el texto fuente. Los diagramas de arquitectura, kanban y paquetes muestran su código fuente. El renderizado es local, sin red, con un límite de 50.000 caracteres y 500 aristas.

## Buscar y recorrer conversaciones {#navigate-conversations}

1. Selecciona una fila en **Sesiones** o usa **Nueva sesión** para iniciar una conversación padre.
2. Haz clic en el chevrón de una conversación padre para expandir o contraer sus subsesiones conservando sus insignias. Expandido o contraído, el chevrón muestra el estado más urgente de sus descendientes: necesitan entrada, están trabajando, compactando o inactivos; su etiqueta accesible los cuenta. Haz clic derecho en él y elige **Marcar como leído** para borrar de una vez las insignias **Inactiva** e **Interrumpido** de la conversación y de todas sus subsesiones.
3. Usa **Buscar sesiones…**, **Sesiones principales** / **Subsesiones**, el filtro de worktree y la ordenación por **Actividad**, **Nombre** o **Worktree** para acotar la lista. En los resultados de búsqueda, arrastra sobre las casillas de las filas para seleccionar o deseleccionar varias conversaciones a la vez.
4. Usa **Atrás** y **Adelante** en la barra lateral para volver a conversaciones que hayas mostrado.

Haz clic en una insignia **Inactiva** o **Interrumpido** (**Descartar**) para reconocerla sin abrir la conversación, o pulsa Intro/Espacio cuando tenga el foco. Con ratón o lápiz, mantén pulsada una insignia y arrastra sobre otras para descartar varias; el gesto táctil sigue desplazando la lista. Los indicadores de trabajo y de entrada/permisos pendientes permanecen visibles. Ver la sesión descarta **Inactiva**; **Interrumpido** requiere un gesto explícito de descarte. Los reconocimientos se guardan con el estado de sesiones de esta ventana; una nueva interrupción vuelve a mostrar la insignia.

La exploración normal es jerárquica; los resultados de búsqueda/filtro son entradas planas con la identidad y el worktree propios de cada conversación. En **Ajustes → General**, **Expandir subsesiones automáticamente** está activado por defecto. Las ramas visibles de la conversación seleccionada se abren cuando las subsesiones empiezan a trabajar, compactar o esperar una respuesta. Desactiva la opción para que la actividad no abra ramas; la expansión manual y la navegación explícita siguen disponibles. Las ramas abiertas, incluidas las abiertas automáticamente, se guardan para restaurarlas.

Atrás/Adelante es un historial de visitas por pestaña de proyecto y ventana, no el orden de la lista. En cambio, **Sesión anterior** / **Siguiente sesión** en la paleta recorren cíclicamente la lista visible.

## Guardar conversaciones en favoritos {#favorites}

Pasa el puntero por una fila de sesión o enfócala para ver sus acciones. En pantallas táctiles están visibles directamente. Usa el botón de la estrella o, si falta espacio, abre **Más acciones** (⋯) y elige **Añadir a favoritos** o **Quitar de favoritos**.

En el árbol van primero las solicitudes que esperan tu respuesta. Los favoritos solo suben entre sesiones del mismo nivel y con la misma sesión padre. Cada rama conserva su estado expandido o contraído. En la búsqueda, **Actividad** da prioridad a los favoritos que coinciden, incluidas las subsesiones que se muestran. **Nombre** y **Worktree** siguen su propio orden.

En la búsqueda de sesiones, elige **Solo favoritas**. **Mostrar … resultados ocultos** habilita ambos tipos de sesión sin cambiar la búsqueda, el worktree ni los demás filtros. **Restablecer** recupera los filtros y el orden predeterminados.

Las ventanas conectadas al mismo servidor CodeNomad que abren la misma carpeta comparten los favoritos. La limpieza conserva los favoritos y sus antecesores; eliminarlos explícitamente sigue siendo posible.

## Exportar una conversación {#export-conversation}

Abre la conversación y elige **Exportar conversación (JSON)** en la **Paleta de comandos**. La opción **Ocultar parte de los datos sensibles** está marcada de forma predeterminada. Los identificadores, las subrutas y los permisos pueden seguir visibles. Revisa el archivo antes de compartirlo. Si desmarcas la opción, el archivo puede contener mensajes privados, comandos y secretos.

Elige **Exportar** y selecciona el destino o, en la web, **Descargar JSON**. El archivo incluye los mensajes que OpenCode ha terminado de registrar, incluso fuera del historial visible. Se omiten las respuestas, los comandos de shell y las compactaciones en curso. Se rechazan las exportaciones de más de 32 MiB.

## Importar una conversación {#import-conversation}

Elige **Importar una conversación…** en la **Paleta de comandos** y después un archivo JSON exportado. La conversación se abre en el proyecto actual con tus ajustes para conversaciones nuevas: se ignoran los permisos, el agente y el modelo guardados en el archivo. Una conversación que ya tienes no se modifica. Se rechazan los archivos de más de 32 MiB.

## Archivar y restaurar {#archive}

Elige **Archivar sesión** en las acciones de una fila para conservar su historial y ocultar su rama inactiva de la navegación normal. La conversación seleccionada y las que tienen trabajo en curso o preguntas pendientes siguen accesibles. Archivar no detiene el trabajo, no elimina mensajes ni cambia el estado de archivo propio de las subsesiones.

Abre la búsqueda de sesiones y elige **Sesiones archivadas** o **Todas las sesiones**. Las filas muestran **Archivada** y ofrecen **Restaurar sesión**. Activa las subsesiones para encontrar hijos de forma independiente, incluso bajo un padre archivado. **Sesiones sin archivar** filtra por el estado propio de cada conversación. Restaura un antecesor archivado para volver a mostrar su rama inactiva en la navegación normal.

## Elegir Agente, Modelo y Razonamiento {#agent-model-thinking}

1. Usa los selectores de agente y modelo del pie del editor de mensajes antes de enviar.
2. Si el modelo ofrece variantes, selecciona su esfuerzo de **Razonamiento**; **Por defecto** mantiene el valor nativo predeterminado. El nivel sigue a la conversación en todas las pestañas. Los nuevos subagentes lo heredan salvo que tengan su propio modelo.
3. Envía el siguiente mensaje y comprueba los metadatos de agente/modelo de la respuesta al diagnosticar un resultado.

Una conversación nueva empieza con el agente que OpenCode resuelve como predeterminado, que un plugin puede establecer, salvo que elijas otro. Los perfiles de subagente se marcan con la insignia **subagente** en el selector de agentes y en el selector `@`. Las informaciones emergentes de los selectores muestran sus atajos.

Son elecciones de ejecución para los envíos posteriores, no modificaciones de respuestas anteriores. Leer un pasaje antiguo de la línea de tiempo no reemplaza las elecciones actuales del editor con metadatos históricos. La visibilidad de modelos, los favoritos y las conexiones de proveedores se gestionan en [Proveedores](providers.md).

## Borradores y adjuntos {#drafts-attachments}

Selecciona texto en un mensaje y haz clic derecho en la selección. En el teléfono, las acciones aparecen automáticamente. **Añadir como cita** y **Añadir como código** insertan el texto en la posición del cursor o sustituyen la selección del borrador. **Copiar** lleva solo el texto seleccionado al portapapeles.

Con la restauración al iniciar activada, la aplicación de escritorio recupera los archivos y las imágenes pegadas en los borradores guardados dentro de los límites de adjuntos.

Pasa el puntero por una imagen adjunta para verla o elige **Ampliar imagen** en una imagen adjunta o en una imagen de herramienta.
Usa **+** y **−** para cambiar el zoom, y selecciona el porcentaje para ajustar la imagen a la ventana. A escala ajustada, usa **←** y **→** para moverte entre las imágenes de la misma respuesta o del mismo grupo de adjuntos. **Esc** primero restablece el zoom y después cierra la vista previa.

1. Escribe en la conversación seleccionada. Cambiar de conversación conserva su borrador en lugar de enviarlo.
2. Elige **Adjuntar archivo…** en el menú **Más acciones** del editor, o arrastra o pega, para archivos de este dispositivo; o escribe `@` para seleccionar archivos del proyecto, agentes o habilidades.
3. Revisa las etiquetas de adjuntos y quita lo que no quieras incluir en el próximo envío.

| Entrada | Origen y efecto |
| --- | --- |
| Adjunto del dispositivo | El selector, el arrastre o el portapapeles leen bytes del dispositivo que ejecuta la interfaz; no es una ruta del servidor. Escribe `@` para mencionar adjuntos de imagen, audio o vídeo ya incluidos en el borrador actual bajo **Adjuntos**, insertando un marcador como `[Image #1]` sin duplicar el adjunto |
| Referencia `@` del proyecto | Se resuelve en el proyecto/Location de la conversación en el backend, incluido su worktree. Añadir `#7` o `#10-25` y seleccionar el resultado adjunta una captura de texto UTF-8 de esas líneas (lectura de hasta 5 MiB, incluida en el límite de adjuntos); **Tab** completa sin leer y **Mayús+Intro** conserva solo la ruta |
| Mención de agente | Adjunta la referencia del agente seleccionado en lugar de cambiar mensajes anteriores |
| Habilidad | Busca las habilidades de la Location por nombre/descripción y adjunta una selección de habilidad que se puede quitar |

Los archivos del dispositivo deben poder leerse y ajustarse al límite de adjuntos: como máximo 20 MiB cada uno, 10 archivos y 20 MiB en total. Un archivo rechazado no se adjunta; revisa el aviso en lugar de suponer que toda la selección se adjuntó correctamente.

Un hilo de **Directo** también admite archivos, con los mismos límites: pégalos o suéltalos en su campo de respuesta, o usa **Adjuntar archivo…**. Cuando falla un mensaje con archivos, su botón **Reintentar** aparece solo mientras la aplicación aún los conserva. Una imagen enviada aparece en su mensaje; selecciónala para ampliarla. Tras reiniciar o en otro dispositivo, el proyecto del hilo debe estar abierto; si no, solo se muestra el nombre del archivo.

Elegir una habilidad retira el token `@query` y añade una etiqueta. Enviar borra esa selección del editor, no las instrucciones ya almacenadas por OpenCode con el mensaje enviado. Los mensajes históricos conservan las etiquetas de habilidades.

Al enviar un mensaje, la conversación vuelve al final, aunque te hubieras desplazado hacia arriba. En el escritorio, enviar mueve el foco del teclado a la conversación, de modo que las flechas, las teclas de página y Espacio la desplazan; escribir un carácter vuelve al editor con ese carácter. **Borrar el texto del prompt** en **Más acciones** (por defecto **Ctrl/Cmd+K**) borra el borrador del editor.

Los borradores son estado de trabajo del cliente, no mensajes nativos compartidos. La restauración al iniciar puede conservar el estado compatible del editor, pero no trates un borrador o adjunto sin enviar como una copia de seguridad ni supongas que aparece en otro dispositivo. Guarda el texto importante antes de borrar los datos de inicio o cerrar un cliente cuya política de restauración esté desactivada; consulta [Escritorio](desktop.md).

## Abrir archivos desde las respuestas {#open-files-from-replies}

1. Las respuestas del agente enlazan archivos del proyecto con rutas relativas y absolutas.
2. Una ruta escrita como texto sin formato o dentro de código en línea también se convierte en un enlace cuando se sabe que el worktree de la conversación contiene el archivo, incluidos nombres de archivo en cualquier sistema de escritura; las rutas inexistentes permanecen como texto sin formato. En la aplicación de escritorio, para un proyecto en este equipo, las carpetas también se convierten en enlaces.
3. Un clic normal abre el archivo enlazado en la vista previa del archivo, leído del worktree de la conversación.
4. En la aplicación de escritorio, para un proyecto en este equipo, la vista previa del archivo conserva los archivos de texto y las imágenes que puede mostrar. Las carpetas, los demás archivos (vídeos, PDF…), las rutas fuera del worktree y los enlaces `file:` se abren con tu sistema, como siempre con Ctrl/⌘-clic y el clic central; si no se pueden abrir, aparece un error.
5. En los demás casos, los clics con modificadores (Ctrl/⌘-clic, Mayús-clic, clic central) y los enlaces fuera del worktree de la sesión mantienen el comportamiento normal de los enlaces.

## Comandos y modo shell {#commands-shell}

1. Escribe `/`, selecciona un comando personalizado e introduce sus argumentos. Para usar un borrador como argumentos, escribe `/` al principio del borrador y elige el comando. Se conserva el texto que sigue al cursor.
2. Para un comando de shell directo, escribe `!` al principio de un editor vacío —o mientras lees la conversación con el editor vacío— para enfocarlo y entrar en **Modo shell**.
3. Envía el comando. El comando y su salida aparecen en la conversación como una llamada de shell del agente. Para salir del modo shell sin ejecutarlo, usa Escape o Retroceso con el campo vacío.

Solo los nombres conocidos de comandos con barra usan la ruta de comandos personalizados; un `/text` desconocido es un mensaje normal. Los adjuntos de archivo/imagen no se envían por esa ruta de comandos y quedan disponibles para un mensaje posterior; el texto pegado usado en los argumentos se resuelve dentro de ellos.

El modo shell ejecuta una solicitud shell nativa de la sesión, no una petición para que el modelo sugiera un comando. Puede modificar archivos e iniciar procesos en el equipo de ejecución. Los ajustes de entorno del perfil se aplican antes del siguiente mensaje, comando personalizado o solicitud shell; no reinician un servicio existente. Consulta [Integraciones](integrations.md) y [configuración de OpenCode](opencode.md).

## Dirigir, poner en cola y editar seguimientos {#follow-ups}

1. En **Configuración → General**, activa **Poner en cola los prompts enviados** para poner en cola los seguimientos enviados mientras la sesión está ocupada; déjalo desactivado (el valor predeterminado) para dirigir la tarea en curso.
2. Mientras la sesión esté ocupada, envía un seguimiento con ese comportamiento. Para el otro comportamiento, elige **Poner mensaje en cola** o **Intervenir ahora** en el menú **Más acciones** del editor, o usa el atajo de envío alternativo (por defecto **Alt+Enter** en Windows y Linux, **Cmd+Shift+Return** en macOS; consulta [Atajos](shortcuts.md)).
3. En la cola de mensajes, usa **Copiar**, **Intervenir ahora**, **Mover a la cola**, **Editar prompt en cola** o **Eliminar prompt en cola** mientras la entrada siga pendiente. Un prompt que CodeNomad aún no ha entregado a OpenCode ofrece las mismas acciones, salvo editar.

| Entrega | Efecto |
| --- | --- |
| Dirigir | Entrada nativa de orientación para la ejecución en curso |
| Poner en cola | Seguimiento nativo en cola, retenido para procesarlo posteriormente |

En reposo, un envío normal usa la ruta inmediata habitual independientemente de ese interruptor, y la alternativa de **Más acciones** no está disponible. Editar restaura un mensaje pendiente y sus adjuntos removibles en el editor; **Cancelar edición** sale del proceso de edición. Un mensaje ya consumido por OpenCode deja de ser una entrada pendiente editable. Eliminar una entrada no deshace el trabajo ya realizado.

Si el envío sigue sin confirmarse después del intento, elige **Conservar como borrador**. CodeNomad comprueba una vez si la sesión está inactiva y OpenCode indica que no encontró el mensaje con ese ID exacto. Si se cumplen ambas condiciones, puedes volver a enviar el borrador. Si la sesión sigue activa, se encuentra el mensaje o falla la comprobación, CodeNomad indica por qué el envío sigue bloqueado. No se envía nada automáticamente. El mensaje original aún podría llegar o haberse procesado; revisa la conversación y la cola de mensajes antes de enviarlo de nuevo.

## Hacer una pregunta aparte con /btw {#side-question}

1. Envía `/btw your question` en una conversación existente, o `/btw` para abrir la ventana de pregunta aparte.
2. Lee la respuesta, usa **Copiar respuesta** o elige **Cancelar pregunta** mientras esté pendiente.
3. Cierra la ventana cuando termines.

Es una solicitud de modelo independiente que usa el contexto de la sesión. No ejecuta un bucle de herramientas, no realiza acciones ni añade su pregunta/respuesta a la conversación. Los adjuntos de archivo/imagen permanecen en el editor; el texto pegado usado en la pregunta se incluye como texto.

La ventana de pregunta aparte flota como una superposición no modal sobre la conversación sin desplazar el editor; pulsa **Escape** para cerrarla y envía `/btw` de nuevo para volver a abrir la última respuesta sin lanzar otra petición al modelo. Cerrar cancela una solicitud aparte pendiente sin interrumpir la sesión principal. Salir de la conversación activa borra esta ventana efímera; copia primero lo que necesites.

## Seguir trabajando hacia un objetivo con /goal {#goal}

1. Envía `/goal` seguido de un objetivo, por ejemplo `/goal Make every test pass`. La sesión sigue trabajando, turno tras turno, hasta que el revisor de objetivos de OpenCode decide que el objetivo se ha cumplido.
2. Mientras la conversación tiene un objetivo, **Estado** lo muestra en una línea encima de **Tokens**: su estado (**Activo**, **En pausa** o **Cumplido**), el objetivo y las rondas usadas sobre el máximo permitido. Pasa el puntero por el objetivo o dale el foco para leerlo completo, con el motivo del último cambio, como por qué el objetivo se pausó o se cumplió.
3. Usa **Pausar objetivo** o **Reanudar objetivo** en esa línea, o envía `/goal pause` o `/goal resume`. Usa **Borrar objetivo** o `/goal clear` para quitar el objetivo.

Un objetivo pertenece a su conversación: las subsesiones y las bifurcaciones empiezan sin ninguno. OpenCode también pausa un objetivo por sí mismo cuando detienes la sesión, cuando una ejecución falla, cuando deja de avanzar, al llegar a su límite de rondas o cuando el servicio se reinicia; reanúdalo para continuar. Pausar o borrar no deshace el trabajo ya hecho. Sin objetivo, o con un servicio de OpenCode sin soporte de objetivos, la línea no aparece.

## Seguir automatizaciones de la sesión con /automation {#automations}

1. Crea o gestiona automatizaciones programadas o por eventos en una conversación con `/automation` (o mediante las herramientas de automatización del agente).
2. Mientras la conversación tiene automatizaciones, **Estado** las muestra encima de **Tokens** (debajo de **Objetivo** si hay uno activo): cada fila muestra su estado (**Activa**, **En pausa** o **Finalizada**), el nombre, la próxima ejecución o regla y el número de ejecuciones. Las finalizadas permanecen plegadas bajo **Finalizadas (N)** hasta que las despliegues.
3. Pasa el puntero por una fila o dale el foco para ver su disparador, programación y última salida, o haz clic para abrir la ventana de detalles. Usa **Ejecutar ahora** (en automatizaciones programadas activas cuando OpenCode lo admite), **Pausar automatización**, **Reanudar automatización** o **Eliminar automatización** en la fila para controlarla directamente. Mientras una ejecución está en curso, la fila muestra **En ejecución** y oculta **Ejecutar ahora**.
4. **Editar automatización** cambia el nombre, la programación, el prompt y la expiración de una automatización de prompt programada por tiempo, y conserva su historial. Escribe las horas como `2027-01-31T09:00` o `in 8 hours`, y deja **Expira** vacío para quitar la expiración. Las automatizaciones de shell, de código o activadas por eventos se cambian a través del agente. Si la automatización ha cambiado entretanto, no se guarda nada.

Solo se muestran las automatizaciones de la conversación activa. Eliminar una automatización es irreversible y no deshace el trabajo ya realizado. Sin automatizaciones, o con un servicio de OpenCode sin API de automatizaciones, el bloque no aparece.

## Seguir tareas en segundo plano de la sesión {#background-jobs}

1. Abre **Estado** en el panel derecho con una conversación activa y despliega **Tareas en segundo plano**, separada de **Shells en segundo plano** del worktree.
2. Cada fila muestra una tarea en segundo plano sin shell (**Subagente**, **Imagen**, **Vídeo** o **Modo Código**) con su estado (**En ejecución**, **Completada**, **Fallida** o **Cancelada**), título, barra de progreso real cuando se informa, fase o mensaje de estado y tiempo restante estimado mientras se ejecuta. Pasa el puntero por una fila, dale el foco, pulsa `Intro` o `Espacio`, o tócala para leer sus detalles completos acotados.
3. Cuando hay más de 32 tareas, usa **Página anterior** y **Página siguiente** para recorrer toda la lista. Pliega **Tareas en segundo plano**, ocúltala o reordénala desde **Personalizar panel derecho**.

Cada fila en ejecución tiene un botón **Detener** que detiene esa tarea sin pedir confirmación; la fila muestra después el estado que indica OpenCode. Si OpenCode no puede cancelar tareas, el botón no aparece. La sección comienza plegada, carga solo al desplegarla para la conversación activa, se vuelve a plegar al cambiar de conversación, se actualiza con los eventos de actualización de tareas mientras está desplegada, muestra **No hay tareas en segundo plano.** cuando no hay ninguna y muestra **Reintentar** si falla una lectura temporal. Si un servicio de OpenCode no expone esta ruta, la sección permanece oculta.

## Bifurcar, deshacer y recuperar una ejecución fallida {#fork-errors}

Deshacer quita el mensaje elegido y todo lo que viene después, y vuelve a poner su texto en el cuadro de redacción, en lugar del borrador. Antes detiene una respuesta en curso. En un repositorio Git, los archivos también vuelven atrás: los que cambiaron las respuestas quitadas recuperan su estado anterior y pierden los cambios que hayas hecho tú, u otra conversación en la misma carpeta, desde entonces. Los archivos que Git ignora y los archivos nuevos de más de 2 MiB se quedan como están, igual que todos los archivos de una carpeta sin Git. Mientras no envíes un mensaje nuevo ni compactes la conversación, **Rehacer último mensaje**, encima de la conversación, recupera los mensajes y los archivos, y sustituye cualquier cambio posterior en esos archivos. Para volver atrás sin tocar ningún archivo, usa **Bifurcar después de este mensaje** en la última respuesta que quieras conservar. Deshacer y eliminar herramientas y razonamientos requieren compatibilidad del servidor.

1. Elige **Bifurcar después de este mensaje** para iniciar una conversación independiente desde ese punto. La copia aparece en el primer nivel de la lista de sesiones. La conversación original queda intacta. Copiar una conversación larga lleva un tiempo: el botón muestra que la copia está en curso y puedes seguir trabajando. La copia se abre cuando está lista si sigues en la original; si no, aparece en la lista de sesiones.
2. Para deshacer, revisa cuidadosamente **Deshacer cambios hasta aquí (elimina mensajes)**. La paleta ofrece **Deshacer último mensaje** en el turno más reciente si hay un mensaje de usuario que se pueda deshacer, y **Rehacer último mensaje** si hay una operación de deshacer preparada.
3. Si la ejecución falla, inspecciona el error de la respuesta y los detalles de **Error al enviar** antes de volver a enviar.

La bifurcación copia el contexto de la conversación hasta el punto seleccionado; no crea un worktree de Git ni aísla los archivos. Usa una bifurcación cuando quieras una discusión alternativa sin reescribir el recorrido original.

Un estado **Reintentando** con cuenta atrás significa que OpenCode está reintentando por sí mismo tras un error del proveedor; espera o detén la sesión en lugar de volver a enviar. Una ejecución fallida puede haber ejecutado ya herramientas: inspecciona [Archivos](files.md), las [solicitudes](permissions.md) pendientes y la actividad nativa antes de reintentar. **Detener sesión** interrumpe la ejecución, no revierte los cambios en archivos o servicios externos.

**Reconectando** puede indicar que CodeNomad está restableciendo el flujo de eventos o actualizando el historial de la conversación. En una conversación ya cargada, puedes enviar mensajes normales mientras el historial se pone al día tras la reconexión, salvo que hubiera una solicitud de página anterior en curso al desconectarse. Las acciones que usan el historial, como `/undo`, esperan a que termine la actualización. Un envío rechazado conserva el borrador y muestra un error. Si un mensaje sigue sin confirmarse, compruébalo con [**Conservar como borrador**](#follow-ups). Un comando de barra sin confirmar espera su confirmación. Al reconectar no se reenvía nada automáticamente.

El guardado automático puede descartar las confirmaciones pendientes más antiguas de mensajes o comandos en conversaciones cerradas. Las confirmaciones descartadas dejan de bloquear el envío tras reiniciar.
