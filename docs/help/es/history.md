# Historial, búsqueda y limpieza

Encuentra cualquier cosa dicha antes, salta a ella y limpia lo que no necesitas. Ocultar contenido, compactar y eliminar son [tres cosas distintas](#operation-reference).

Para leer el historial y limpiarlo, CodeNomad tiene que ejecutarse en el mismo sistema que OpenCode. Si OpenCode se ejecuta en WSL o en otro equipo, ejecuta CodeNomad también allí.

## Buscar en mensajes anteriores {#full-history-search}

1. Abre **Buscar en el historial del chat** arriba de la conversación, o pulsa Ctrl+F (Cmd+F en macOS).
2. Elige **Toda la sesión** para esta conversación o **Todo el espacio de trabajo** para el proyecto.
3. Escribe al menos tres caracteres y selecciona un resultado.

Activa **Incluir herramientas y razonamiento** para buscar también en ellos. Un resultado de otra conversación abre una vista previa: elige **Abrir en la sesión** para ir allí.

### Detalles y límites {#search-details}

- **Toda la sesión** busca la frase exacta y muestra primero las coincidencias más recientes. **Siguientes resultados** muestra las más antiguas.
- **Todo el espacio de trabajo** ordena por relevancia hasta 40 resultados del proyecto y sus worktrees, usando hasta seis palabras. Mira los 16.384 mensajes más recientes de cada carpeta; **Buscar más atrás** mira los más antiguos.
- Si ves **Iniciar búsqueda nueva**, la búsqueda está desfasada: elígelo.

## Saltar por una conversación larga {#timeline-navigation}

La **Línea de tiempo de mensajes** muestra toda la conversación. Pasa el puntero por un marcador para ver un extracto y haz clic para ir allí. Las flechas van al primer y al último mensaje.

- Los marcadores de herramientas siguen **Contenido de los mensajes**: una herramienta oculta no tiene marcador, salvo que esté esperando un permiso.
- Los marcadores de subagentes usan un icono discreto de robot. Al pasar el cursor sobre un marcador de subagente (cargado o anterior en la conversación) se muestran su instrucción y el resultado final disponible; los de herramientas cargadas muestran detalles y salida.
- Usa el icono de línea de tiempo a la derecha de cada fila de razonamiento, sistema o herramienta en **Contenido de los mensajes** para mostrar u ocultar sus marcadores. Se desactiva mientras la fila está oculta o la línea de tiempo está desactivada en Configuración, conservando tu selección.
- Los mensajes del usuario, las respuestas del asistente, la compactación y las solicitudes pendientes siempre permanecen en la línea de tiempo.
- Un grupo plegado tiene un marcador si alguno de sus miembros está activo; los ajustes con nombre los mantienen todos activos, y cambiar uno pasa a **Personalizado**, que guarda y restaura tus elecciones.
- La línea de tiempo se oculta cuando la conversación es demasiado estrecha.
- Para poner las flechas bajo la línea de tiempo, usa **Colocar las flechas de primer/último mensaje bajo la línea de tiempo** en **Configuración → General**.

## Ocultar, compactar o eliminar {#operation-reference}

| Para | Usa | Qué pasa |
| --- | --- | --- |
| Leer menos | **Contenido de los mensajes** | Oculta o pliega. No se borra nada. |
| Liberar contexto | [**Compactar sesión**](#compact-session) | Hace un resumen para el modelo. Los mensajes antiguos se pueden seguir leyendo. |
| Quitar la salida técnica de una respuesta | **Más acciones → Eliminar herramientas y razonamientos de esta respuesta** | Se borra para siempre. El texto final se queda. |
| Limpiar una conversación entera | [**Eliminar herramientas y razonamientos de la sesión**](#technical-cleanup) | Se borra para siempre. |
| Quitar una conversación | [**Eliminar sesión**](#delete-scrub) | Se borra para siempre. |

**Contenido de los mensajes** se aplica a todas las conversaciones. Elige **Nada**, **Mínimo**, **Equilibrado** o **Todo**, y ajusta después cada fila. **Grupos de herramientas** junta las llamadas a herramientas. Un mensaje o una salida muy largos se recortan en pantalla: **Mostrar todo** o **Mostrar {count} más** muestran el resto.

## Ver cuánto contexto está lleno {#context-usage}

Haz clic en el indicador de contexto, arriba de la conversación, para abrir **Uso del contexto**. **Actualizar** lo lee de nuevo.

- **Ventana**: el tamaño del último prompt y el límite del modelo.
- **Desglose estimado**: qué ocupa el contexto, aproximadamente.
- **Caché y compactación**: qué se leyó de la caché.
- **Pasos recientes**: cómo ha cambiado el tamaño.

Si tu OpenCode no proporciona estas cifras, la ventana lo indica.

## Compactar una conversación {#compact-session}

Abre la paleta de comandos y ejecuta **Compactar sesión**, o escribe `/compact`. El agente continúa a partir de un resumen. Los mensajes anteriores se pueden seguir buscando. Si aparece **La compactación falló**, lee el motivo antes de volver a intentarlo.

## Eliminar herramientas y razonamientos {#technical-cleanup}

Esto reduce una conversación pesada borrando datos para siempre. No se puede deshacer.

1. Ejecuta **Eliminar herramientas y razonamientos de la sesión** desde la paleta de comandos.
2. Deja marcados **Razonamientos** y **Herramientas**, o desmarca uno.
3. Elige **Eliminar**.

**Todos los mensajes anteriores a los 64 MB más recientes** está desactivado de forma predeterminada. Si lo activas, también se borran intercambios más antiguos, incluidos tus prompts. Comprueba el número de mensajes antes de confirmar.

Las respuestas finales se quedan. Los mensajes sin terminar, modificados o muy grandes (más de 16 MB) se omiten. Lo que OpenCode necesita para mantener su resumen se queda, así que pueden quedar más de 64 MB. Si un paso posterior falla, lo que ya se ha borrado sigue borrado.

## Eliminar y limpiar conversaciones {#delete-scrub}

**Eliminar sesión** elimina una conversación y sus subsesiones después de que confirmes. No se puede deshacer. Para solo quitarla de la lista, [archívala](conversations.md#archive).

Para eliminar conversaciones vacías, ejecuta **Depurar sesiones** desde la paleta de comandos. Solo elimina las vacías, inactivas y sin subsesiones, y conserva las favoritas. CodeNomad también lo hace cuando creas una conversación; puedes desactivarlo en [Configuración](settings.md#advanced).

Si se limpia una conversación que tenía texto sin enviar, encontrarás el texto y los archivos en el campo de mensaje de una conversación nueva.

Eliminar conversaciones no deshace commits ni cambios en archivos. Para volver atrás, consulta [deshacer](conversations.md#fork-errors).
