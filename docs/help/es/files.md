# Archivos y Git

La pestaña **Archivos** del panel derecho combina exploración de copias de trabajo, cambios locales e historial de commits. Seleccionar una fila es distinto de abrir su lector central.

## Explorar una copia de trabajo {#browse-workspace}

1. Abre **Archivos** y elige **Espacio de trabajo**.
2. Selecciona **Worktree para consultar** cuando quieras otra copia de trabajo; expande las carpetas según necesites.
3. Haz clic en la fila de un archivo para seleccionarlo. Usa su acción del ojo para abrir o cerrar la vista previa central, incluso sin una sesión activa. Cerrar la vista previa devuelve a la vista del proyecto; iniciar o seleccionar una conversación la cierra.
4. Usa **Actualizar** si necesitas volver a comprobar la instantánea visible.

| Modo | Qué lee | Efecto sobre la conversación |
| --- | --- | --- |
| Espacio de trabajo | Archivos de la copia de trabajo explorada | No mueve sesiones ni cambia de rama |
| Cambios | Cambios del índice y del árbol de trabajo | Las modificaciones de Git solo ocurren mediante acciones explícitas |
| Commits | Historial paginado de commits y contenido de revisiones | Historial de solo lectura; no cambia la copia de trabajo |

Las carpetas expandidas sobreviven a los cambios de modo. Las carpetas visibles de Espacio de trabajo detectan por sí solas los archivos creados, editados, renombrados o eliminados en el equipo del backend, como máximo una vez cada cinco segundos durante una actividad continua; las carpetas contraídas y los demás worktrees solo se vuelven a leer cuando los muestras.

Los archivos y carpetas ignorados por Git permanecen visibles por defecto. Activa **Configuración → Avanzado → Respetar archivos .gitignore** para ocultarlos del Espacio de trabajo y de la búsqueda de archivos `@`. Las reglas `.ignore` (incluidas las negaciones `!`) siempre se aplican a la búsqueda `@` y prevalecen sobre `.gitignore`.

Las acciones de fila incluyen **Copiar ruta** y, cuando el cliente permite abrir rutas del backend, acciones de administrador de archivos/editor/terminal como **Abrir con la aplicación predeterminada**, **Mostrar en la carpeta**, **Abrir en el explorador de archivos** y **Abrir terminal aquí**. Las acciones pueden trasladarse a **Más acciones para {name}** cuando el espacio es limitado; el nombre del archivo o carpeta reemplaza `{name}`. Un navegador remoto no puede suponer que una ruta del servidor es local al dispositivo; consulta [Control remoto](remote-control.md). En Android, adjuntar archivos del dispositivo y guardar adjuntos o diagnósticos abren el selector de archivos nativo del sistema (Storage Access Framework).

Los archivos `.mmd` del Workspace se abren como diagramas. Usa **Mostrar código fuente** para editar y **Mostrar diagrama** para previsualizar el borrador actual; Guardar sigue siendo explícito. Se aplican los mismos [formatos y límites de Mermaid](conversations.md#mermaid).

Los archivos `.html` y `.htm` del Workspace se abren como vista previa renderizada. Usa **Mostrar fuente** para editar y **Vista previa HTML** para ver el borrador actual. La vista previa permanece sin conexión: no carga archivos externos ni hermanos, y sus enlaces no abandonan la página.

## Buscar texto en archivos {#search-file-contents}

1. Abre **Archivos** y elige **Espacio de trabajo** en la carpeta o worktree donde quieras buscar. Funciona incluso sin una sesión activa.
2. Introduce una sola línea de texto literal Unicode en **Buscar en archivos…** (se conservan los espacios, hasta 512 bytes) y activa **Coincidir mayúsculas y minúsculas** cuando lo necesites.
3. Pulsa **Intro** o elige **Buscar** para lanzar la búsqueda. Elige **Cancelar** durante la búsqueda para detenerla.
4. Selecciona una fila de resultado para abrir el archivo en el lector de código fuente en la línea correspondiente (numerada desde 1).

Los resultados cuentan las líneas coincidentes (hasta 100 líneas por búsqueda), no las apariciones individuales dentro de una misma línea. Cada fila resalta las coincidencias dentro de un presupuesto de extracto de 400 bytes (que puede ampliarse para incluir una primera coincidencia más larga); un extracto puede seguir acortándose incluso cuando la búsqueda en sí no está truncada. Si el presupuesto de análisis o el límite de 100 líneas detienen la búsqueda antes de terminar, CodeNomad muestra un aviso de truncamiento.

Abrir un resultado conserva tu borrador del compositor, los borradores de archivos sin guardar, el árbol de **Espacio de trabajo** y los resultados de búsqueda al cerrar el lector. Usa **Volver a archivos** para regresar al árbol manteniendo tus resultados accesibles mediante **Mostrar resultados**, o **Limpiar búsqueda** para borrar la consulta y los resultados. Si el servidor conectado no admite búsqueda de texto o está ocupado, CodeNomad informa que no está disponible sin recurrir a un escaneo local. La búsqueda dentro del archivo abierto (**Ctrl/Cmd+F**) sigue siendo independiente.

## Editar código fuente y guardar con seguridad {#edit-save}

1. Abre un archivo de texto de Espacio de trabajo con su acción del ojo.
2. Para Markdown, elige **Mostrar fuente** para editar o **Vista previa Markdown** para leer su representación.
3. Edita y elige **Guardar**, o pulsa **Ctrl/Cmd+S** mientras el editor tenga el foco. Cambia o borra **Guardar archivo** en [Atajos de teclado](shortcuts.md).
4. Si el archivo cambió externamente, revisa la confirmación de sobrescritura; elige **Cancelar** para conservar tu borrador sin sobrescribir ese cambio.

Si la aplicación de escritorio abre una ventana de recuperación de borradores, usa **Copiar** para conservar los cambios antes de cerrarla.

Guardar escribe el archivo real en la copia de trabajo explorada, incluido un worktree vinculado; no envía un mensaje ni prepara/confirma la edición. El diálogo de conflicto dice **El archivo fue modificado por el agente. ¿Sobrescribir los cambios del agente?**; trata con el mismo cuidado los cambios de cualquier otro escritor externo. Al guardar se comprueba la versión del archivo antes de reemplazarlo; si se detecta un cambio mientras se guarda, el guardado se rechaza y tu borrador se conserva para que puedas elegir **Actualizar** o **Guardar** de nuevo.

Con **Restaurar el estado anterior** activado, vuelve a abrir el mismo archivo en el mismo proyecto y copia de trabajo tras reiniciar la aplicación de escritorio para recuperar el borrador. Si el archivo cambió en el disco, CodeNomad conserva el borrador y señala el conflicto. El original solo cambia cuando guardas expresamente. Cada ventana de escritorio admite hasta 32 borradores de archivos con un límite total de 256 KiB. El cierre de la ventana continúa aunque haya un borrador de archivo sin guardar; los cambios que no se pudieron conservar se abren en una ventana de recuperación independiente con **Copiar**. **Actualizar** pide confirmación antes de descartar un borrador.

Cerrar el lector con su botón de cierre final devuelve a la conversación; el editor de mensajes permanece disponible debajo del lector. Ocultar el panel con **Panel derecho**, o una ventana demasiado estrecha para él, deja el lector abierto con el ancho liberado; volver a mostrar el panel lo conserva tal cual. Cambiar de sesión/worktree borra el lector seleccionado, lo que no implica que se guarde su borrador. Abrir una vista previa de navegador reemplaza el lector; abrir un archivo devuelve esa vista al modo de chat.

En Windows, macOS y Linux, elige **Ventana flotante** en la barra de herramientas del lector para separar el lector de archivos mientras la conversación sigue disponible en la ventana principal. Elige **Acoplar en la conversación**, o cierra la ventana flotante del documento, para volver a acoplarlo sin escribir el archivo y conservar el mismo borrador; cerrar la ventana flotante de una vista previa web cierra esa vista previa. Cambiar a otra pestaña de proyecto oculta la ventana flotante, y volver a su pestaña propietaria la muestra de nuevo mientras el lector siga abierto.

Reemplazar o cerrar el lector afecta solo a la pestaña de proyecto actual. Las pestañas duplicadas pueden leer archivos distintos o mantener un archivo junto al chat, la web o el contenido de una Misión. La elección entre fuente y vista renderizada, la selección del editor y el desplazamiento se conservan al cambiar de pestaña mientras su destino y modelo sigan en memoria. El modo de Archivos se restaura por pestaña; las preferencias de diff y ajuste de línea siguen compartidas.

El lector de código conserva el ajuste de línea al cambiar de archivo o pestaña de proyecto y lo restaura con el estado de la ventana.
Al volver a abrir un archivo de código reciente en la misma pestaña de proyecto, se restauran la selección y la posición de desplazamiento.
Al actualizar el archivo o cambiar el tamaño del lector, la primera línea de código visible permanece a la vista.

## Vistas previas de solo lectura y acotadas {#preview-limits}

En la vista previa Markdown renderizada, selecciona el encabezado de una sección de detalles para expandirla o contraerla. Los detalles aparecen contraídos salvo que el archivo los marque con `open`. Los enlaces de ruta relativa abren el archivo enlazado en el lector, y los enlaces externos `http`/`https` y `mailto` se abren en tu navegador del sistema.

1. Abre una imagen, un archivo binario o un cambio histórico con la acción del ojo.
2. Para una diferencia, usa **Cambiar a vista dividida** / **Cambiar a vista unificada**, ajuste de línea y controles de regiones sin cambios según necesites.
3. Cierra el lector para volver al chat.

| Contenido | Comportamiento disponible |
| --- | --- |
| Texto del espacio de trabajo, incluido el código fuente Markdown | Editable con Guardar explícito |
| `.html` / `.htm` del Workspace | Vista previa renderizada sin conexión; **Mostrar fuente** para editar |
| Imagen del espacio de trabajo | Vista previa de solo lectura. Usa **+** y **−** para cambiar el zoom, arrastra la imagen para moverla o elige **Ajustar a la ventana** para restablecer la vista. |
| Otro contenido binario | Alternativa de vista previa no disponible, de solo lectura |
| Diferencia de texto de Cambios/Commits | Comparación de solo lectura, no un editor para ninguno de los lados |
| Diferencia de imagen de Git | Imágenes Antes/Después de las revisiones exactas comparadas |

Las lecturas de vista previa están acotadas; el contenido grande/no compatible puede no estar disponible en lugar de cargarse sin límite. Las imágenes históricas nunca se sustituyen por el archivo actual del worktree. Abre el archivo con una aplicación externa adecuada cuando esté disponible, sin cambiar su revisión solo para obtener una vista previa.

## Preparar, retirar de preparación y confirmar {#stage-commit}

1. Elige **Cambios** e inspecciona **Cambios preparados** y **Cambios**.
2. Usa **Preparar archivo** / **Quitar del área preparada**, selecciona varias filas para la acción correspondiente sobre archivos seleccionados o arrastra filas entre las secciones.
3. Introduce un mensaje en la parte superior de **Cambios preparados** y elige **Commit**.

Elige **Reemplazar** para modificar el commit de la rama indicada al lado. **Reemplazar** omite los hooks de commit de Git y no está disponible con HEAD separado. Si HEAD cambia, CodeNomad actualiza el árbol de trabajo y conserva el borrador del mensaje. Revisa el destino actualizado antes de volver a elegir **Reemplazar**.

Las pestañas abiertas en la raíz de un árbol de trabajo y en sus subcarpetas comparten el mismo índice de Git. Si hay cambios preparados fuera de la carpeta abierta, **Commit** se rechaza. Abre la raíz del árbol de trabajo para revisarlos y hacer el commit.

Las cabeceras de secciones contraídas siguen aceptando archivos arrastrados. Contraer secciones o cambiar de modo conserva su estado y el borrador del mensaje de commit. Una sección larga muestra sus primeros 200 archivos y después una línea como **480 archivos no mostrados** con **Mostrar 200 más** para revelar los siguientes en su lugar; los recuentos de sección siguen siendo los totales completos, y los archivos actual, en vista previa y seleccionados permanecen visibles. Los rangos con Mayús+clic solo cubren las filas mostradas, de modo que una acción masiva nunca incluye un archivo que no puedes ver. Preparar/retirar de preparación cambia el índice en el worktree explorado; confirmar registra solo el contenido preparado. Retirar del área preparada no descarta la edición del worktree.

Revisa los archivos preparados antes de confirmar, sobre todo cuando agentes u otro cliente también escriban allí.

Cada árbol de trabajo conserva su propio borrador del mensaje de commit. Al descartar cambios preparados, la confirmación incluye los cambios sin preparar afectados aunque el filtro de espacios los oculte.

## Leer el historial de commits {#commit-history}

1. Elige **Commits** y selecciona uno para leer su mensaje y los archivos cambiados.
2. Usa **Filtrar commits cargados…** para filtrar el conjunto cargado o **Cargar commits anteriores** para obtener otra página.
3. Abre un archivo cambiado con su acción del ojo.

El historial de texto compara el commit con su primer padre, o con una base vacía si es el commit raíz. Conserva HEAD y la ubicación de la sesión. El filtro busca en los commits ya cargados. Actualiza para partir del historial actual tras nuevos commits; la paginación mantiene su punto de partida.

## Espacios en blanco y finales de línea {#whitespace-line-endings}

1. Abre **Configuración → Avanzado → Ocultar cambios solo de espacios**.
2. Desactívalo si necesitas inspeccionar ediciones sin preparar que solo cambian espacios en blanco y se omiten en Cambios.
3. Revisa la diferencia real y el contenido preparado antes de confirmar.

El ajuste está activado por defecto. Su efecto principal es ocultar de la lista Cambios, los recuentos, la selección, la preparación masiva y las acciones de arrastre las modificaciones de texto con seguimiento, sin preparar, que solo cambian espacios en blanco y cumplen los criterios. Los archivos ocultos permanecen sin preparar. Los archivos preparados siguen visibles, al igual que los archivos sin seguimiento, añadidos/eliminados/renombrados y binarios.

La detección de Git para la lista puede ignorar espacios internos, cambios que solo afectan a CRLF y saltos de línea finales añadidos o eliminados. Con **Ocultar cambios solo de espacios** activado, el visor de diferencias ignora la sangría y los espacios o tabulaciones al final de línea. Al desactivarlo, CodeNomad compara las líneas completas: cambiar un espacio final por una tabulación marca la línea como modificada. La preparación y el commit usan el contenido real, independientemente de la preferencia de visualización.

El visor normaliza los finales de línea y quita la marca de orden de bytes inicial antes de comparar las líneas, independientemente del ajuste de espacios. Si solo cambian esos bytes, CodeNomad muestra una nota en lugar de resaltar líneas. Inspecciona los bytes del archivo si te importan las diferencias exactas.

## Inicializar Git {#initialize-git}

1. Abre **Cambios** o **Commits** en una carpeta que no sea un repositorio.
2. Elige **Inicializar Git**; se ejecuta inmediatamente sin confirmación.
3. Espera a que se actualicen proyecto/sesión y después prepara y confirma explícitamente cuando esté listo.

La inicialización crea `.git` en la carpeta abierta explícitamente; no inicializa un directorio padre ni crea un primer commit. Si falta Git en el backend, siguen siendo posibles las conversaciones limitadas al directorio y la exploración de Espacio de trabajo, pero la inicialización y las operaciones Git no están disponibles. Consulta [Proyectos](projects.md).
