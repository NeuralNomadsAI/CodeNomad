# Preguntas y permisos

Un agente se detiene cuando necesita tu respuesta: una pregunta, un formulario que rellenar o un permiso que aprobar. La solicitud aparece justo encima del campo de mensaje.

## Encontrar una solicitud {#request-dock}

1. Selecciona una conversación marcada como **Requiere entrada** o **Requiere permiso**, o haz clic en las solicitudes pendientes del proyecto.
2. Lee lo que se pide y qué conversación lo pide.
3. Respóndela. Si hay varias, usa **Solicitud anterior** y **Solicitud siguiente**.

Una solicitud de otra conversación aparece plegada: despliégala para responder sin salir de la tuya, o elige **Ver conversación** para ir allí. **Contraer solicitudes** solo la oculta: no responde ni rechaza nada.

## Responder una pregunta o un formulario {#answer-questions-forms}

1. Rellena los campos o elige una opción. Algunas opciones te dejan escribir tu propia respuesta.
2. Elige **Enviar**. **Cancelar** le dice al agente que no vas a responder.

Las preguntas también aparecen en **Directo**, y en Telegram, Discord o Slack si están [conectados](direct.md#chat-apps). Al responder en un sitio se cierra en todos. Una pregunta hecha mientras el servidor CodeNomad estaba desconectado se queda solo en CodeNomad. Algunos formularios tienen **Abrir formulario externo**, que continúa en tu navegador.

### Atajos de teclado y detalles {#question-keys}

- Fuera de un campo de texto, de `1` a `9` elige una opción. Si es una sola pregunta de opción única, además la envía.
- `Shift+Enter` selecciona sin enviar. `Enter` avanza, o envía cuando todo está contestado.
- En tu propia respuesta, `Enter` añade una línea y `Ctrl+Enter` (`Cmd+Enter` en macOS) envía.
- Justo después de aparecer una pregunta, las teclas que envían esperan un momento, para que no respondas sin querer.
- En las opciones múltiples, separa tus propios valores con comas.

## Aprobar o denegar un permiso {#permission-decisions}

No puedes aprobar un permiso desde un hilo de Directo ni desde una aplicación de chat.

1. Lee el comando o la acción y, si se cambia un archivo, el **Diff solicitado**.
2. Elige **Permitir una vez** o **Denegar**. Con **Denegar**, puedes escribir qué hacer en su lugar.

| Opción | Qué hace |
| --- | --- |
| **Permitir una vez** | Aprueba solo esta solicitud. |
| **Permitir siempre** | Aprueba también las solicitudes similares posteriores, tal como las guarda OpenCode. Solo aparece cuando es posible. Lee qué abarca. |
| **Denegar** | Rechaza esta solicitud. No deshace lo que ya se ha hecho. |

Cuando la solicitud tiene el foco, `y` permite una vez, `Shift+A` permite siempre, y `n` o `Esc` deniegan.

Un diff largo tiene varias páginas: antes de poder aprobar, léelo hasta la última o cópialo entero. Si falla una respuesta, espera a que la solicitud se actualice antes de responder de nuevo.

### Tareas programadas y publicaciones {#protected-permission-details}

Algunas solicitudes muestran solo un resumen: las de una tarea programada que se ejecuta sin supervisión y las que publican un artefacto. Elige **Cargar detalles** y comprueba:

- en una tarea programada, su horario y el comando o código exacto con sus herramientas;
- en una publicación, su **Visibilidad** (**Local**, **Privado** o **Público**), título, proveedor y destino.

Puedes aprobar cuando se carguen los detalles y tras llegar a la última página de un comando largo. Si no están disponibles, solo puedes **Denegar**.

## Revisar decisiones anteriores {#permission-receipts}

Busca **Decisiones de permisos** junto a la respuesta correspondiente, o **Decisiones de permisos de la sesión** para las demás. Elige **Cargar más decisiones** mientras aparezca.

Al volver a una conversación, CodeNomad mantiene tu posición de lectura mientras se cargan las decisiones. Si te desplazas, conserva la nueva posición.

Estos registros son solo de lectura. La búsqueda, la copia y la exportación no los incluyen, y al eliminar la conversación se borran. Pueden faltar las decisiones tomadas mientras CodeNomad no estaba en ejecución.

## Decidir cuánto se pregunta {#conversation-mode}

Abre **Estado → Permisos** y elige un modo para la conversación:

- **Autónomo**: sigue las reglas de permisos de OpenCode.
- **Supervisado**: además pregunta antes de que el agente edite archivos o ejecute comandos de shell.

El modo supervisado no es un entorno aislado. Leer archivos, acceder fuera del proyecto y las herramientas MCP conservan sus propias reglas, las reglas de denegación siguen aplicándose y las aprobaciones guardadas con **Permitir siempre** siguen valiendo.

El modo se aplica también en el terminal de OpenCode. Tus archivos de configuración de OpenCode no cambian.

- Los subagentes comparten el modo de su conversación principal. Los que ya están en ejecución conservan sus reglas.
- Una bifurcación tiene su propio modo.
- Si el modo no se confirma, elige **Volver a cargar los permisos**.

Para fijar el modo de las conversaciones nuevas, consulta [Configuración](settings.md#new-conversation-permissions).

## Ver tus reglas de Permitir siempre {#saved-rules}

En **Estado → Permisos**, abre **Reglas de Permitir siempre** para leer lo que has aprobado en el proyecto. La lista no se puede editar ahí. **Volver a cargar las reglas guardadas** la lee de nuevo. Funciona sin una conversación abierta y sigue el worktree de la que tengas.

## Cuando falta una solicitud {#request-recovery}

1. Comprueba que CodeNomad está conectado al mismo servidor y proyecto.
2. Espera: CodeNomad vuelve a pedir a OpenCode las solicitudes pendientes por su cuenta.
3. Si aparece **Puede que falten preguntas pendientes**, reinicia CodeNomad.

Las solicitudes viven en OpenCode: reiniciarlo o recargarlo puede cancelarlas. Consulta [Solución de problemas](troubleshooting.md).
