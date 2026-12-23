# Preguntas y permisos

Las preguntas nativas, los formularios y las solicitudes de permiso se responden en el panel de interrupciones justo encima del editor de mensajes, no dentro de las tarjetas de herramientas pendientes de la transcripción.

## Buscar la solicitud y comprobar su origen {#request-dock}

1. Selecciona una conversación con **Requiere entrada** / **Requiere permiso** o haz clic en el indicador de solicitudes del proyecto para abrir el panel sin navegar.
2. Lee el tipo de solicitud, el título de la conversación y su procedencia antes de expandirla o responder.
3. Cuando haya varias solicitudes pendientes, usa **Solicitud anterior** / **Solicitud siguiente**. Usa **Ver conversación** solo si quieres navegar a su origen.

| Procedencia | Significado y comportamiento |
| --- | --- |
| Conversación abierta | Su solicitud puede expandirse normalmente |
| Subagente, con padre **De …** | Un descendiente recursivo de la conversación abierta es contexto local; la procedencia del padre permanece visible |
| Otra conversación | Empieza como una vista previa compacta; expándela explícitamente para responder sin salir de la conversación actual |
| Solicitud del proyecto / Solicitud del servicio | Un formulario puede no tener una conversación propietaria; no se muestra un enlace de conversación inventado |

**Contraer solicitudes** oculta el cuerpo; no deniega, cancela ni responde nada. Un editor expandido reduce temporalmente el editor de mensajes a su altura mínima sin cambiar su tamaño guardado ni el borrador. Su contenido se desplaza de forma independiente de las acciones fijas de respuesta.

## Responder preguntas y formularios {#answer-questions-forms}

1. Expande la solicitud deseada y completa sus campos o selecciona las opciones ofrecidas.
2. Cuando un campo de selección permite respuestas personalizadas, aparece un campo adicional para tu propia respuesta. En una pregunta nativa de selección simple se amplía en varias líneas y conserva los saltos de línea y las comas tal como se escriben. En un campo de selección múltiple, separa los valores personalizados con comas. Responde todas las preguntas obligatorias.
3. Elige **Enviar**; usa **Cancelar** para una pregunta o formulario solo cuando quieras esa cancelación nativa.

Las preguntas nativas de los agentes también aparecen en **Directo**, en el hilo de su conversación: completa allí los mismos campos y elige **Enviar**. Responder o cancelar en un lugar cierra la pregunta en ambos. Una pregunta hecha con el servidor de CodeNomad detenido aparece solo en el panel de solicitudes.

Fuera de los campos de texto en una pregunta nativa expandida, `1`–`9` elige una opción: envía de inmediato en una única pregunta de selección simple, alterna opciones en selección múltiple o enfoca el campo personalizado con el número siguiente. `Mayús+Intro` selecciona o alterna sin enviar, e `Intro` avanza o envía cuando todas las preguntas tienen respuesta. En el campo personalizado de una pregunta de selección simple, `Intro` y `Mayús+Intro` insertan un salto de línea, y `Ctrl+Intro` / `Cmd+Intro` envía desde cualquier campo. El envío por teclado se ignora durante 800 ms tras llegar, reemplazarse o reabrirse una pregunta, salvo que interactúes antes en el panel. Los controles con puntero, los permisos y los demás formularios permanecen sin cambios.

El enunciado de una pregunta nativa muestra Markdown sencillo de solo lectura (énfasis, listas, citas, código en línea y bloques de código simples) hasta 10.000 caracteres, con texto seleccionable para copiar como texto sin formato y sin enlaces interactivos, casillas editables ni contenido externo. Los enunciados con enlaces, imágenes, tablas, HTML sin procesar, diagramas o textos más largos se muestran completos como texto sin formato; los demás formularios permanecen en texto sin formato.

Las respuestas parciales y los borradores de rechazo sobreviven a las actualizaciones de la cola y a la navegación entre conversaciones dentro del cliente en ejecución. No son una decisión enviada ni una garantía de recuperación después de borrar los datos del cliente.

Algunos formularios ofrecen **Abrir formulario externo** para un flujo en el navegador. Sigue las instrucciones de la solicitud y vuelve a su estado en lugar de considerar una página abierta como una respuesta correcta. Los formularios arbitrarios de proveedor/autenticación no son necesariamente artefactos de una conversación.

Las herramientas nativas de preguntas completadas muestran en el historial la pregunta, la respuesta seleccionada, las descripciones de las opciones y el texto personalizado literal. **Otras opciones** mantiene disponibles las alternativas no seleccionadas. Estos resultados completados son distintos del panel activo.

## Aprobar o denegar un permiso {#permission-decisions}

1. Lee la operación solicitada, los recursos y cualquier **Diff solicitado**. Comprueba qué conversación recibirá la decisión.
2. Opcionalmente, introduce comentarios explicando una denegación o una alternativa más segura.
3. Elige **Permitir una vez** o **Denegar**. **Permitir siempre** aparece si la solicitud permite guardar la aprobación.

| Opción | Efecto nativo | Límite de seguridad |
| --- | --- | --- |
| Permitir una vez | Aprueba esta solicitud de permiso | No es una aprobación general de futuras operaciones no relacionadas |
| Permitir siempre | Envía la opción nativa de aprobación persistente para solicitudes coincidentes en su contexto de sesión aplicable | No es un interruptor de confianza de todo CodeNomad ni del sistema operativo; revisa el recurso/patrón autorizado |
| Denegar | Rechaza la solicitud, con comentarios opcionales | No deshace el trabajo realizado antes de esta solicitud |

La aprobación puede permitir que la herramienta se ejecute de inmediato. Los límites de lectura o de diferencias y las comprobaciones de identidad del origen pueden impedir la aprobación si no se puede validar el contenido solicitado. Actualiza y revisa la solicitud real antes de aprobarla.

Si otro cliente resuelve una solicitud, puede desaparecer de aquí. Tras un tiempo de espera agotado o un fallo al responder, espera a que el panel actualice la solicitud pendiente antes de decidir si respondes de nuevo.

### Consultar detalles de automatizaciones y publicaciones protegidas {#protected-permission-details}

Las solicitudes protegidas de automatizaciones programadas sin supervisión y publicaciones de artefactos muestran solo su resumen (operación, recursos y cualquier **Alcance de Permitir siempre**) hasta que pides consultarlas. Despliega el panel y elige **Cargar detalles** (o **Reintentar** tras un error de carga) para obtener los detalles completos bajo demanda. Plegar el panel, cambiar de solicitud, actualizar, perder la conexión o denegar borra los detalles cargados.

- **Automatizaciones sin supervisión**: muestran el indicador **Ejecución programada sin supervisión**, el nombre de **Automatización**, el **Disparador** (`at`, `every` o `cron`, con su zona horaria si está definida) y el **Comando shell** exacto o el **Código** exacto junto con todas las **Herramientas** declaradas. Los comandos o códigos largos se dividen en páginas (**Página anterior** / **Página siguiente**) con su propia acción **Copiar comando** / **Copiar código**, independiente de cualquier **Diff solicitado**. Pulsa `Tab` para enfocar el comando, el código, una lista larga de herramientas o el diff, y usa las teclas de flecha o `Page Up`/`Page Down` para desplazar la página mostrada.
- **Publicaciones de artefactos**: muestran **Visibilidad** (**Local**, **Privado** o **Público**), **Título**, **Proveedor** y **Destino**.

Esta consulta es de solo lectura. **Permitir una vez** y **Permitir siempre** permanecen desactivados en las solicitudes protegidas de automatización y publicación incluso después de cargar todos los detalles (y siempre que los detalles no estén disponibles). **Denegar**, con comentarios opcionales, sigue disponible.

## Leer los comprobantes de permisos {#permission-receipts}

1. Busca **Decisiones de permisos** junto al contenido asociado de la transcripción, incluso cuando las tarjetas nativas de herramientas estén ocultas.
2. Para decisiones sin mensaje de origen, abre **Decisiones de permisos de la sesión**.
3. Sigue eligiendo **Cargar más decisiones** mientras aparezca el botón, aunque una página no añada comprobantes. Si falla la lectura, elige **Reintentar**.

Los comprobantes registran las solicitudes y recursos conocidos, la decisión confirmada y el motivo y origen disponibles. **Decisión en CodeNomad** y **Decisión automática** identifican las respuestas atribuidas a esos orígenes. **Decisión nativa** registra una respuesta de permiso observada en OpenCode.

Los comprobantes son anotaciones de solo lectura de CodeNomad, no mensajes nativos ni editores de reglas de permisos. Se excluyen de la búsqueda nativa en todo el historial, la copia de mensajes y la exportación. No pueden reconstruir decisiones perdidas mientras CodeNomad estaba sin conexión, y un resultado de herramienta correcto no sustituye un comprobante ausente. La eliminación de una sesión borra sus comprobantes.

## Modo de permisos de la conversación {#conversation-mode}

Selecciona una conversación, abre **Estado → Permisos** y haz clic en un modo. La sección plegada muestra el último modo conocido.

- **Autónomo** — Aplica las reglas de permisos de OpenCode.
- **Supervisado** — Pide confirmación antes de que el agente modifique archivos o ejecute comandos de shell. Para esas acciones, las prohibiciones globales, del proyecto y de la conversación siguen vigentes, y las reglas que las permiten pasan a requerir confirmación. Las aprobaciones de **Permitir siempre** guardadas por OpenCode siguen vigentes para las solicitudes que coincidan.

Ambos modos usan las reglas de sesión de OpenCode, también en su interfaz de terminal si abres la misma conversación en el mismo servicio. Volver a **Autónomo** solo quita las reglas añadidas para la supervisión. Los archivos de configuración de OpenCode no cambian. CodeNomad no aprueba solicitudes automáticamente en ninguno de los dos modos.

En el modo **Supervisado**, las lecturas, el acceso fuera del proyecto y las herramientas MCP conservan sus propias reglas. Las solicitudes abiertas mantienen las reglas con las que se crearon.

En un subagente, **Permisos** muestra y cambia el modo de la conversación raíz. Los subagentes existentes conservan sus reglas al cambiar el modo. Si un subagente inicia otro, el nuevo copia las reglas de su padre inmediato.

Una bifurcación copia las reglas de su conversación de origen y tiene su propio modo. Si CodeNomad no puede verificar qué reglas quitar, la bifurcación las conserva y puedes seguir enviando mensajes.

Si el modo está sin confirmar, selecciona **Volver a cargar los permisos**. Para elegir el modo inicial, consulta [Permisos autónomos para conversaciones nuevas](settings.md#new-conversation-permissions).

## Consultar las reglas de Permitir siempre guardadas {#saved-rules}

Abre **Estado → Permisos** y despliega **Reglas de Permitir siempre** para consultar en modo de solo lectura las aprobaciones **Permitir siempre** guardadas del proyecto. Esta vista funciona en cualquier proyecto abierto, incluso sin ninguna conversación seleccionada.

- La lista solo se carga al desplegar **Reglas de Permitir siempre**. Plegarla cancela cualquier lectura en curso. Usa **Volver a cargar las reglas guardadas** (o **Reintentar** tras un error) para actualizarla.
- Cuando una conversación está en un worktree vinculado, CodeNomad lee las reglas guardadas de ese worktree exacto en lugar de recurrir al checkout principal.
- **No hay reglas guardadas para este proyecto.** solo aparece tras una respuesta vacía confirmada. El acceso denegado, los fallos de autenticación, la falta de compatibilidad del servidor, un proyecto cerrado, una lista demasiado grande y los errores de lectura muestran estados distintos y borran cualquier regla mostrada antes.

## Recuperar solicitudes ausentes u obsoletas {#request-recovery}

1. Comprueba el indicador de conexión y reconecta al mismo backend/proyecto.
2. Deja que la recuperación reconcilie las solicitudes nativas pendientes; las solicitudes conocidas y los borradores se conservan si la cobertura es incompleta.

Los fallos temporales de recuperación se reintentan en segundo plano sin crear notificaciones. Si el plugin integrado de OpenCode no puede listar las solicitudes en espera, aparece un único aviso por backend en la pestaña del navegador hasta que la recuperación se complete.

Una respuesta incompleta no es una cola vacía autoritativa, y un aviso de plugin no disponible no autoriza a repetir un mensaje, una respuesta o una aprobación. Recargar la configuración puede cancelar formularios/permisos nativos; no lo uses como botón habitual para actualizar solicitudes. Consulta [Solución de problemas](troubleshooting.md) y [configuración de OpenCode](opencode.md).
