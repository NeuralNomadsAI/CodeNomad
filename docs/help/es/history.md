# Historial, búsqueda y limpieza

El historial almacenado, lo que muestra actualmente la transcripción y el contexto compactado del modelo son cosas distintas. Elige navegar o filtrar antes de eliminar nada.

Para leer el historial y limpiarlo, CodeNomad tiene que ejecutarse en el mismo sistema que OpenCode. Si OpenCode se ejecuta en WSL o en otro equipo, ejecuta CodeNomad allí también.

## Buscar en todo el historial {#full-history-search}

1. Abre **Buscar en el historial del chat** en la cabecera de la conversación o usa su atajo configurado (por defecto **Ctrl/Cmd+F**).
2. Selecciona **Toda la sesión** o **Todo el espacio de trabajo** e introduce un término de búsqueda.
3. Activa **Incluir herramientas y razonamiento** si necesitas contenido técnico además del texto legible.
4. Selecciona un fragmento. En **Toda la sesión**, los resultados más recientes aparecen primero. Usa **Siguientes resultados** para ver coincidencias anteriores.

**Toda la sesión** busca una frase literal sin distinguir mayúsculas en el historial guardado. **Todo el espacio de trabajo** clasifica los resultados del árbol y los worktrees autorizados del proyecto abierto con hasta seis términos y muestra los 40 mejores en una lista. Primero aparece el mejor resultado de cada conversación, con títulos y etiquetas del worktree actual en orden de relevancia. Los términos se resaltan en los fragmentos y en la transcripción de destino tras **Abrir en la sesión**. Se busca texto legible y, opcionalmente, herramientas y razonamiento.

Las páginas de conversación muestran **Esta página: … resultados · … mensajes examinados** al llegar los lotes. El proyecto muestra **Mejores resultados: …** y avisos compactos de búsqueda parcial o directorios excluidos. Si la búsqueda clasificada no está disponible en el entorno, usa **Toda la sesión**. Se indican los mensajes omitidos; inicia otra búsqueda para incluir mensajes nuevos.

La búsqueda empieza por hasta 16 384 mensajes guardados más recientes por ubicación. **Buscar más atrás** sustituye la lista por los mejores resultados de la siguiente ventana anterior. La nota indica el intervalo examinado, del más nuevo al más antiguo por ubicación del proyecto. La clasificación corresponde solo a esa ventana. Cambiar consulta, ámbito o contenido técnico, cerrar la búsqueda o salir de la sesión reinicia la ventana. Una búsqueda nueva incluye los mensajes nuevos.

Si una ventana de búsqueda caduca o su historial cambia, **Iniciar búsqueda nueva** vuelve a los mensajes más recientes con la misma consulta y opciones.

## Abrir resultados y usar la línea de tiempo {#timeline-navigation}

1. Elige un resultado de búsqueda de la sesión actual para saltar al pasaje que lo rodea.
2. Elige un resultado de otra sesión para abrir una vista previa independiente de ese mensaje; usa **Abrir en la sesión** para ir a esa conversación en el resultado.
3. En **Línea de tiempo de mensajes**, pasa el puntero o enfoca un marcador para ver un fragmento y selecciónalo para navegar: su bloque pasa arriba y el marcador sigue resaltado hasta que te desplaces; después, el resaltado sigue al bloque de la parte superior de la conversación. Usa las flechas de primer/último mensaje para volver a los extremos del historial almacenado. Flotan sobre la conversación; si activas **Colocar las flechas de primer/último mensaje bajo la cronología** en **General**, pasan a la esquina bajo la cronología, a la derecha de **Enviar mensaje**, y la flecha del extremo en el que estás aparece atenuada.

La línea de tiempo representa la estructura completa de la sesión aunque la transcripción solo contenga un pasaje acotado. Los saltos cargan el destino en lugar de obtener todos los mensajes intermedios. Las vistas previas de resultados de otras sesiones no cargan toda su transcripción ni las seleccionan; solo **Abrir en la sesión** cambia de conversación.

Los marcadores de herramientas siguen **Contenido de los mensajes**: un tipo de herramienta oculto allí no tiene marcador (ninguno con **Nada**), salvo una herramienta que espera un permiso. Un paso que solo ejecutó herramientas muestra únicamente sus marcadores de herramientas, sin un marcador de agente vacío.

La línea de tiempo se oculta cuando la conversación es demasiado estrecha (menos de 420 píxeles CSS); usa allí la búsqueda y los controles de la transcripción. Ese cambio adaptable no borra su preferencia de visibilidad guardada.

Un grupo de herramientas contraído tiene un solo marcador en la línea de tiempo con el icono de la primera herramienta. Expande el grupo para ver el icono de cada herramienta.

## Elegir la operación de historial adecuada {#operation-reference}

La búsqueda despliega el resultado seleccionado. Si está oculto, muestra su tipo o las entradas de herramientas en **Contenido de los mensajes** y vuelve a seleccionarlo. Un resultado oculto de otra sesión te deja en la conversación actual.

| Operación | Dónde | Ámbito y consecuencia |
| --- | --- | --- |
| Filtrado de visualización | **Contenido de los mensajes** | Preferencias compartidas de visualización de la transcripción; oculta/contrae contenido sin eliminarlo |
| Compactación | **Compactar sesión** en la paleta | Resumen/compactación de contexto nativo para la sesión seleccionada, no eliminación de salida técnica |
| Limpieza de una respuesta | **Más acciones → Eliminar herramientas y razonamientos de esta respuesta** en el mensaje | Elimina permanentemente las partes técnicas completadas aptas; conserva el texto final |
| Limpieza técnica de la sesión | **Eliminar herramientas y razonamientos de la sesión** en la paleta | Eliminar razonamientos, herramientas o mensajes antiguos |
| Eliminar sesión | **Eliminar sesión** en la fila de la sesión, o eliminación de sesiones seleccionadas | Elimina recursivamente la conversación nativa y sus subsesiones/historial descendientes tras confirmar; no se puede deshacer |
| Depurar sesiones | Paleta de comandos | Eliminación más amplia de sesiones, no un ajuste de visualización ni de tamaño del contexto |

**Contenido de los mensajes** se aplica a todas las conversaciones. Elige un preajuste (**Nada**, **Mínimo**, **Equilibrado** o **Todo**) en su parte superior y después ajusta filas individuales; el menú de preajustes de **Contenido de los mensajes** muestra entonces **Personalizado**. Elegir otro preajuste conserva esas filas: vuelve a elegir **Personalizado** para recuperarlas. Ocultar herramientas no las desactiva, no cambia permisos ni elimina la salida almacenada. Para mantener la fluidez de representación, los mensajes muy grandes muestran **Mostrar … más** en un hueco omitido, y los textos o salidas de herramientas muy largos se detienen en una línea **… caracteres más ocultos** con **Mostrar todo**, o **Mostrar … más** cuando queda mucho, lo que puede requerir varios pasos. Revelar cualquiera de ellos solo afecta a la visualización y no recupera contenido eliminado. Arrastra sobre sus botones de ojo o de flecha para ajustar varias filas a la vez: el primer botón del que sales cambia, y cada botón que cruzas en la misma columna toma su nuevo estado. La conversación se actualiza al soltar el botón.

En **Grupos de herramientas**, desactiva el ojo para mostrar cada llamada por separado o usa la flecha para abrir los grupos de forma predeterminada. Cada tipo de herramienta conserva su propio ajuste de visibilidad. **Todo** abre los grupos de forma predeterminada; los demás preajustes los dejan colapsados.

## Inspeccionar el uso del contexto {#context-usage}

1. Selecciona una conversación activa y luego selecciona el medidor de contexto en el encabezado para abrir **Uso del contexto**.
2. Usa **Actualizar** para leer una nueva instantánea bajo demanda, o **Cancelar** para detener una lectura en curso. Pulsa **Esc** o selecciona **Cerrar uso del contexto** para cerrar el diálogo y devolver el foco al medidor.

CodeNomad solo consulta el uso del contexto cuando abres o actualizas **Uso del contexto**; no realiza lecturas en segundo plano mientras el diálogo está cerrado.

- **Ventana** muestra el **Último prompt medido** del turno más reciente del modelo, los tokens de salida y razonamiento, y cualquier umbral de compactación o reserva. Cuando el modelo no informa un límite, **Límite de contexto** muestra **Desconocido**.
- **Desglose estimado** agrupa los tokens aproximados por categoría y muestra el total estimado. Los tokens medidos y el desglose estimado se calculan por separado y pueden diferir.
- **Caché y compactación** resume lecturas y escrituras de caché, entrada sin caché, fallos y estado de compactación.
- **Pasos recientes** grafica la evolución acotada del tamaño del prompt y el delta con signo de cada paso, incluidas las caídas negativas tras compactar o recortar.

Esta vista no carga texto de prompts, rutas de archivos ni salidas de herramientas. Cuando el entorno de OpenCode o el servidor conectado no admite esta capacidad, **Uso del contexto** la distingue de una sesión vacía.

## Compactar una sesión {#compact-session}

1. Selecciona la conversación deseada.
2. Ejecuta **Compactar sesión** desde la paleta de comandos.
3. Espera el resultado nativo de compactación o inspecciona **La compactación falló** antes de decidir si reintentar.

La compactación cambia el contexto que usa OpenCode para continuar la sesión. Los mensajes anteriores guardados siguen accesibles mediante la búsqueda en todo el historial y la limpieza técnica.

## Eliminar herramientas y razonamiento {#technical-cleanup}

Se conservan las actualizaciones de instrucciones activas y los intercambios que OpenCode necesita para reconstruir el contexto de un resumen conservado. Por eso el historial restante puede superar los 64 MB.

1. Elige la acción de una respuesta o ejecuta **Eliminar herramientas y razonamientos de la sesión** para la sesión seleccionada.
2. Para toda la sesión, **Razonamientos** y **Herramientas** están marcadas por defecto. Puedes desmarcar una o ambas.
3. **Todos los mensajes anteriores a los 64 MB más recientes** está desmarcada por defecto. Si la marcas, primero se eliminan los intercambios antiguos, incluidas preguntas y respuestas. Los 64 MB se calculan sobre los mensajes y partes guardados antes de la limpieza. Se conserva entero el intercambio que cruza el límite. Revisa el número de mensajes y confirma con **Eliminar**.

En el historial restante, incluso antes de la compactación, solo se eliminan las partes completadas seleccionadas. Se conserva el texto final. Los mensajes incompletos, modificados o de más de 16 MB al leerlos OpenCode (adjuntos incluidos) se omiten o se rechazan.

La eliminación es irreversible. Si falla un lote posterior, las eliminaciones anteriores se mantienen.

## Eliminar y depurar sesiones {#delete-scrub}

Eliminar una sesión padre también elimina sus subsesiones descendientes y su historial. Inspecciona la familia de conversaciones antes de confirmar. La limpieza de especialistas de Misiones es distinta: conserva las sesiones que tienen hijos.

1. Prefiere **Eliminar sesión** en una fila específica cuando sepas exactamente qué conversación debe desaparecer.
2. Para un mantenimiento más amplio, ejecuta **Depurar sesiones** y lee la confirmación **Limpieza profunda de sesiones**.

La limpieza automática y **Depurar sesiones** solo eliminan sesiones verificadas como vacías, inactivas y sin subsesiones. Los favoritos y sus antecesores se conservan incluso si están marcados en otra carpeta.

Al eliminar una sesión se cierra su vista previa web. Las vistas previas de otros servidores permanecen abiertas, incluso si dos sesiones tienen el mismo identificador.

Si una conversación desaparece durante la limpieza, encontrarás el texto sin enviar y sus adjuntos en el cuadro de nueva conversación del proyecto. También puedes recuperarlos al volver a abrir el proyecto.

La eliminación borra conversaciones, no commits de Git, y no revierte efectos sobre el sistema de archivos o sistemas externos. Si la limpieza solo tiene éxito parcial, las sesiones ya eliminadas siguen eliminadas. Revisa la lista restante y los errores antes de reintentar. Consulta [Conversaciones](conversations.md) para bifurcaciones/deshacer y [Proyectos](projects.md) para eliminar carpetas temporales o worktrees.
