# Conversaciones

Una conversación es donde pides algo a un agente y sigues su trabajo. Pertenece a una carpeta y conserva su propio agente, modelo y borrador. La aplicación también la llama sesión.

## Empezar o reabrir una conversación {#navigate-conversations}

- Para empezar una, elige **Nueva sesión**. Empieza con tu agente y tus permisos predeterminados.
- Para reabrir una, selecciónala en **Sesiones**. Si la lista es larga, usa **Buscar sesiones…**. Cuando vuelves a una conversación, retomas la lectura donde la dejaste.

Si una Misión inicia una conversación en esta carpeta o la inicias desde otro dispositivo, aparece automáticamente en la lista. Una conversación que no ves puede pertenecer a otra carpeta o worktree, o estar [archivada](#archive).

Con **Restaurar el estado anterior** activado, la aplicación de escritorio y la móvil vuelven a abrir la conversación donde dejaste de leer. Si el mensaje ya no está, verás los últimos mensajes.

## Escribir y adjuntar {#drafts-attachments}

Escribe en el campo de mensaje y pulsa Intro para enviar. Usa Mayús+Intro para una línea nueva. Tu borrador se queda con su conversación cuando cambias a otra.

- **Archivos e imágenes de este dispositivo**: pégalos, arrástralos al campo del mensaje (también en un navegador) o elige **Más acciones → Adjuntar archivo…**. Hasta 10 archivos y 20 MiB en total.
- **Archivos del proyecto**: escribe `@` y parte del nombre. Añade `#10-25` para adjuntar solo esas líneas.
- **Un agente o una skill**: escribe `@` y su nombre.
- **Parte de un mensaje**: selecciona el texto, haz clic derecho y elige **Añadir como cita** o **Añadir como código**.

Comprueba los adjuntos sobre tu texto antes de enviar. Si un archivo se rechaza, un aviso explica por qué y los demás se quedan.

### Detalles sobre borradores y archivos {#draft-details}

- Los borradores se quedan en este dispositivo. Con **Restaurar el estado anterior** activado, sus archivos e imágenes también vuelven tras reiniciar la aplicación o recargar la pestaña del navegador.
- `@` también encuentra las imágenes, el audio y el vídeo ya adjuntos al borrador e inserta un marcador como `[Image #1]`, para que puedas decir a cuál te refieres.
- Después de `@file#10-25`, **Tab** completa solo el nombre y **Mayús+Intro** inserta la ruta sin el texto. De un archivo se pueden leer hasta 5 MiB.
- Haz clic en **Ampliar imagen** para ampliar una imagen. Las flechas muestran la siguiente y **Esc** la cierra.
- **Más acciones → Borrar el texto del prompt** vacía el borrador.

## Cambiar el agente, el modelo o el razonamiento {#agent-model-thinking}

Usa los selectores que hay bajo el campo de mensaje, incluso en una carpeta sin conversaciones todavía. Puedes cambiarlos en cualquier momento: antes del primer mensaje se aplican a la nueva conversación y, en una conversación existente, desde tu siguiente mensaje manteniendo su historial.

- **Agente**: cómo trabaja. Plan y Build, por ejemplo, son agentes.
- **Modelo**: solo aparecen los modelos que has dejado visibles en [Proveedores](providers.md#models).
- **Razonamiento**: cuánto razona el modelo, si permite elegirlo. Los nuevos subagentes usan el mismo nivel, salvo que tengan su propio modelo.

## Enviar mientras el agente trabaja {#follow-ups}

No tienes que esperar. Un mensaje enviado durante el trabajo aparece como **Intervención en curso**: el agente lo tiene en cuenta sobre la marcha.

Para que lo atienda después del trabajo actual, elige **Más acciones → Poner mensaje en cola**, o pulsa Alt+Intro (Cmd+Mayús+Retorno en macOS). Para que esto sea lo predeterminado, activa **Poner en cola los prompts enviados** en **Configuración → General**; entonces el mismo atajo interviene en el trabajo en curso.

Mientras un mensaje espera, puedes copiarlo, editarlo o eliminarlo, o cambiarlo de un modo al otro.

Para detener al agente, pulsa Esc dos veces o elige **Detener sesión**. Lo que ya ha hecho queda hecho. Si un mensaje aún muestra **Intervención en curso**, el agente pasa a atenderlo.

## Deshacer, rehacer o bifurcar {#fork-errors}

- **Deshacer** vuelve a antes de uno de tus mensajes. Elige **Deshacer cambios hasta aquí (elimina mensajes)** en ese mensaje, o escribe `/undo` para el último. Su texto vuelve al campo de mensaje para que puedas cambiarlo.
- **Rehacer** recupera lo que deshiciste, hasta que envíes un mensaje nuevo: elige **Rehacer último mensaje** o escribe `/redo`. También deja los archivos como estaban antes de deshacer, así que se pierden las ediciones posteriores.
- **Bifurcar** empieza una conversación nueva desde el punto que elijas y deja intacta la original. Elige **Bifurcar después de este mensaje**.

**Deshacer también restaura archivos.** Todo archivo que cambió mientras el agente trabajaba después de ese mensaje, lo cambiara quien lo cambiara, vuelve a su estado anterior. También se pierde lo que hayas cambiado en él desde entonces, o lo que haya cambiado otra conversación. Para volver atrás sin tocar ningún archivo, usa una bifurcación.

Esto necesita un repositorio Git. En una carpeta sin Git, los archivos se quedan como están. Lo mismo pasa con los archivos que Git ignora y los archivos nuevos de más de 2 MiB.

Una bifurcación copia la conversación, no los archivos: las dos conversaciones trabajan en la misma carpeta. Para separar sus archivos, usa un [worktree](projects.md#select-create-worktree).

## Cuando una respuesta falla o se detiene {#failed-reply}

- **Reintentando**, con una cuenta atrás: OpenCode lo intenta de nuevo por su cuenta. Espera o detén la sesión.
- **Error al enviar**: tu texto sigue en el campo de mensaje. Lee el error y vuelve a enviarlo.
- **Reconectando**: CodeNomad se está poniendo al día. No se envía nada dos veces.
- **Conservar como borrador**: CodeNomad no ha podido confirmar que tu mensaje llegara. Elígelo para comprobarlo. Podrás enviarlo de nuevo cuando CodeNomad confirme que OpenCode no lo recibió.

Un agente que ha fallado puede haber cambiado ya archivos. Mira [Archivos](files.md) antes de volver a pedírselo.

## Usar comandos {#commands-shell}

Escribe `/` para ver los comandos disponibles:

- `/compact`: resume la conversación para liberar contexto. Los mensajes anteriores se pueden seguir leyendo.
- `/undo` y `/redo`: volver atrás y avanzar de nuevo.
- `/btw`: [hacer una pregunta al margen](#side-question).
- `/goal` y `/automation`: [seguir hasta conseguir un resultado](#goal) o [ejecutar más tarde](#automations), si tu OpenCode los ofrece.
- Tus propios [comandos personalizados](integrations.md).

### Ejecutar tú un comando de shell {#shell-mode}

Escribe `!` en el campo de mensaje vacío y después tu comando. Se ejecuta enseguida en la carpeta de la conversación y su salida se añade a ella. Pulsa Esc para salir sin ejecutar nada.

### Preguntar al margen con /btw {#side-question}

Envía `/btw` y tu pregunta mientras el agente trabaja. La respuesta se abre en su propia ventana y no pasa a formar parte de la conversación. El modelo responde a partir de la conversación, pero no puede usar herramientas ni cambiar archivos. Copia lo que quieras conservar: la ventana se vacía cuando vas a otra conversación.

## Seguir trabajando hacia un objetivo {#goal}

Envía `/goal` y el resultado que quieres, por ejemplo `/goal Haz que pasen todas las pruebas`. El agente continúa, turno tras turno, hasta que OpenCode considera que el objetivo se ha cumplido.

**Estado** muestra el objetivo, su progreso y botones para pausarlo, reanudarlo o borrarlo. OpenCode también lo pausa cuando detienes la sesión, cuando una ejecución falla o deja de avanzar, cuando llega a su número máximo de rondas o cuando OpenCode se reinicia. Reanúdalo para continuar.

Para trabajos más largos repartidos entre varios agentes, usa una [Misión](missions.md).

## Ejecutar algo más tarde o de forma repetida {#automations}

Pídeselo al agente o usa `/automation`, por ejemplo para revisar una compilación cada hora. El resultado llega a esta conversación.

**Estado** muestra las automatizaciones de la conversación. Desde ahí puedes ejecutar una ahora, pausarla, cambiarla o eliminarla. Las que ejecutan un comando o esperan un evento se cambian a través del agente.

Una automatización pertenece a una conversación. Para trabajo repetido que necesita un plan y varios agentes, usa una [Misión programada](missions.md#daily-schedules).

## Ver lo que se ejecuta en segundo plano {#background-jobs}

Abre **Estado** en el panel derecho:

- **Tareas en segundo plano**: subagentes, imágenes y vídeos en curso de esta conversación. Selecciona uno para ver sus detalles o elige **Detener**.
- **Shells en segundo plano**: comandos que siguen ejecutándose en esta carpeta, como un servidor de desarrollo. Haz clic en uno para leer su salida. **Detener y eliminar** termina el comando.

Para liberar a un agente que está esperando un comando largo, pulsa Ctrl+B (Cmd+B en macOS): el comando continúa en segundo plano.

## Abrir los archivos que menciona un agente {#open-files-from-replies}

Haz clic en un archivo de una respuesta para leerlo en CodeNomad. Los archivos fuera del proyecto son de solo lectura. En el escritorio, el sistema abre las carpetas locales y los archivos que CodeNomad no puede mostrar.

[Abrir fuera de CodeNomad](browser-sidecars.md#links) usa el original si es local. Solo al abrir un archivo remoto fuera se crea una copia: en **Descargas/CodeNomad** en el ordenador, mediante el menú de compartir en el teléfono o, en un navegador, con **Descargar una copia** en el menú del enlace. Los cambios en la copia no afectan al original.

## Organizar tus conversaciones {#organize}

### Leer la lista {#session-list}

Un agente puede pasar parte de su trabajo a un subagente, que tiene su propia conversación bajo la primera. Haz clic en el chevrón para mostrar u ocultar estas subsesiones.

- Las conversaciones marcadas como **Trabajando**, y las que se están compactando, están ocupadas.
- Una conversación que necesita tu respuesta aparece la primera de la lista.
- **Inactiva** significa que el agente ha terminado desde la última vez que miraste. Abrir la conversación quita la insignia.
- **Interrumpida** significa que el trabajo se detuvo antes de terminar. Haz clic en la insignia para quitarla.

Para quitar muchas insignias, arrastra sobre ellas con el ratón, o haz clic derecho en un chevrón y elige **Marcar como leído**.

Puedes filtrar por worktree o por **Sesiones principales** y **Subsesiones**, y ordenar por **Actividad**, **Creación**, **Nombre** o **Worktree**. El orden elegido sigue activo al cerrar la barra de filtros. En los resultados de búsqueda, arrastra sobre las casillas para seleccionar varias conversaciones. **Atrás** y **Adelante** vuelven a las que has visitado.

Las subsesiones se abren en la lista cuando empiezan a trabajar. Para mantenerlas cerradas, desactiva **Expandir subsesiones automáticamente** en **Configuración → General**.

### Favoritos {#favorites}

Pasa el puntero por una conversación y elige la estrella. Las favoritas aparecen primero en la lista y la limpieza las conserva.

### Archivar {#archive}

Elige **Archivar sesión** para quitar una conversación de la lista sin borrar nada. Para recuperarla, abre **Buscar sesiones…**, elige **Sesiones archivadas** y después **Restaurar sesión**.

### Exportar {#export-conversation}

Abre la paleta de comandos y elige **Exportar conversación (JSON)**. **Ocultar parte de los datos sensibles** está activado: oculta mucho, pero no todo, así que lee el archivo antes de compartirlo. Una respuesta que aún se está escribiendo no se incluye.

### Importar {#import-conversation}

Elige **Importar una conversación…** en la paleta de comandos y después el archivo exportado. Se abre en el proyecto actual con tus propios permisos, agente y modelo. Los archivos están limitados a 32 MiB en los dos sentidos.

## Lo que muestran los mensajes {#message-display}

Las respuestas muestran texto con formato, código, diffs, imágenes y fórmulas matemáticas. El razonamiento y las herramientas muestran cuánto tardaron. Para ver más o menos detalle, usa **Contenido de los mensajes**: oculta, nunca borra. Su preajuste **Todo** añade los tokens y el coste de cada respuesta.

Selecciona una fila de razonamiento o herramienta para desplegarla; las filas de razonamiento agrupadas muestran la duración total y el número de pasos. En escritorio, al pasar el cursor o enfocar una fila de herramienta, sus botones de acción sustituyen el estado y la duración (las herramientas en ejecución mantienen visible la acción de segundo plano). En pantallas táctiles, estrechas o cuando un panel flota, toca **⋯** al final de la fila para ver las acciones manteniendo visibles el estado y la duración. En pantallas compactas, las filas completadas y en ejecución muestran solo su icono y duración; las de error y pendientes conservan su etiqueta.

### Diagramas {#mermaid}

Los agentes pueden dibujar diagramas con Mermaid. Elige **Mostrar código fuente** para leer el texto de uno. Los diagramas se dibujan en tu dispositivo. Los muy grandes, y los de tipo arquitectura, kanban y paquetes, solo muestran su código fuente.
