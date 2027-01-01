# Misiones

Una Misión sirve para un trabajo demasiado grande para una sola conversación. Tú das un objetivo, un agente coordinador lo divide en tareas para otros agentes e informa cuando el trabajo está terminado.

Por ejemplo, una Misión «Añadir modo sin conexión» ejecutó diez tareas, cuatro de ellas en paralelo. Pidió un permiso, para ejecutar `npm run preview`, y añadió una tarea de corrección cuando la revisión encontró un error.

## Crear una Misión {#create}

1. En el panel derecho, abre **Misiones** y elige **Crear misión**.
2. En **Objetivo**, escribe el resultado que quieres y cómo comprobarlo.
3. Activa **Iniciar automáticamente** y elige **Crear**.

Todo lo demás tiene un valor predeterminado. También puedes [ajustar opciones](#mission-instructions) o [ejecutarla según un horario](#daily-schedules).

También puedes pedir a un agente de cualquier conversación del proyecto que cree una Misión. Empieza enseguida, salvo que tenga un horario: pide al agente que no la inicie si quieres revisarla antes. Tiene su propia conversación, o usa la actual si lo pides. Los agentes también pueden listar, cambiar, pausar, reanudar, detener y eliminar las Misiones del proyecto.

## Iniciarla {#automatic-start}

Con **Iniciar automáticamente** desactivado, que es lo predeterminado, la Misión queda como **Preparada**. Revísala, selecciónala y elige **Iniciar**.

Si CodeNomad no puede confirmar una creación, elige **Comprobar estado** antes de volver a intentarlo.

## Seguirla {#tracking}

La lista muestra primero las Misiones más recientes; usa **Filtrar misiones** para encontrar una. Haz clic en una Misión para ver sus tareas. Con ella seleccionada:

- **Resumen** muestra lo conseguido, los obstáculos y el informe final del coordinador.
- **Vista de nodos**, arriba del resumen, muestra la Misión, las tareas, los bucles y las submisiones en un grafo desplazable y ampliable (arrastrar, **Zoom por área** con Mayús+arrastrar, **Ajustar grafo**). La barra superior incluye **Copiar Mermaid** y **Exportar SVG**. Los bucles de varias rondas alternan entre **Plegada** y **Desplegada**; las submisiones se expanden en el mismo grafo o se abren con ruta de navegación. Haz clic en un nodo para ver estado, veredicto, perfil e instrucción exacta en el panel lateral o inferior, editar los próximos pasos (título, instrucción y rol), responder solicitudes pendientes (**Responder**), desbloquear y reanudar con un mensaje, volver a ejecutar pasos completados o fallidos, o enviar una instrucción breve al coordinador; Enter o doble clic abre la página completa de la tarea.
- **Abrir conversación** muestra el coordinador. Ahí puedes escribirle.
- En una tarea, elige **Abrir la conversación de la tarea**.

En la vista de nodos, una tarea en la que se está trabajando aparece como «Asignada». Una «Siguiente» puede empezar, una «En espera» depende de otra tarea y una «Retirada» se ha quitado del plan.

Si la lista no carga, elige **Reintentar**.

## Responderle {#questions}

Una Misión no te hace preguntas sobre la marcha, salvo que su **Objetivo** o sus **Notas** lo pidan. El coordinador decide y al final te cuenta las decisiones importantes.

Sus agentes pueden necesitar aun así un [permiso](permissions.md). Selecciona la Misión o la tarea que espera para abrir la solicitud y respóndela.

Con el **Modo desatendido** activado (en el editor de Misión o programación), un permiso o formulario abierto pausa la Misión a la espera de respuesta sin interrumpir a sus agentes y la reanuda automáticamente al responder (salvo pausa manual). Si solo queda trabajo bloqueado, espera tu decisión en el panel con **Desbloquear y reanudar**.

Una tarea de decisión indica si decidiste tú o el coordinador. Selecciónala para leer el resultado y las pruebas.

## Pausarla o terminarla {#controls-recovery}

Usa los botones sobre la lista:

- **Pausar** deja terminar el trabajo en curso y no empieza nada nuevo. Elige **Reanudar** para continuar.
- **Interrumpir ahora**, en **Más acciones**, detiene al momento las conversaciones en ejecución. Revisa lo que dejen a medias.
- **Detener misión definitivamente** termina la Misión después de que confirmes. Una Misión programada que se detiene durante una ejecución no vuelve a lanzarse.
- **Detener programación definitivamente**, entre dos ejecuciones, termina la programación. La Misión se queda en la lista.

Pausar o detener una Misión también pausa o detiene las submisiones que ha lanzado.

Si una acción no se confirma, elige **Comprobar estado** en lugar de crear otra Misión. Una Misión fallida puede ofrecer **Recuperar la misión interrumpida**.

## Ajustar las opciones {#mission-instructions}

- **Título**: opcional, hasta 60 caracteres. Sin él, la lista muestra la primera frase del objetivo.
- **Notas**: contexto para el coordinador. Pon en el **Objetivo** los límites que todas las tareas deban respetar.
- **Misión principal**: convierte esta en una [submisión](playbooks.md#sub-missions).

Para cambiar una Misión más tarde, elige **Más acciones → Editar la misión seleccionada** y después **Guardar**.

### Elegir un guion {#playbooks}

**Guion** es la forma de trabajar del coordinador: **Misión flexible** de forma predeterminada, **Depuración**, **Exploración**, **Entrega de producto** o **Comparar dos modelos**. Consulta [Guiones](playbooks.md).

A las tareas se les dice que no hagan commit ni push, no abran pull requests ni cambien issues, salvo que el **Objetivo** lo pida. Es una instrucción, no un bloqueo: los [permisos](permissions.md) deciden qué pueden hacer los agentes.

### Elegir agentes y modelos {#agents-models}

Abre **Agentes y modelos** para ajustar el **Agente**, el **Modelo** y el nivel de **Razonamiento** de cada función. Su encabezado muestra la selección activa y, al editar, `actual → siguiente` cuando guardar la actualizará.

- Fija tus valores predeterminados en **Configuración → Misiones**, para **Global** o para un guion. Los campos en **Heredar** siguen al guion y luego a **Global**; elige **Fijar elecciones** para copiar los valores resueltos en esta Misión.
- Al guardar una Misión editada se actualizan las próximas tareas y, si el coordinador usa una conversación propia dedicada, esa conversación se actualiza en inactividad. Una conversación compartida conserva su selección.
- **Comparar dos modelos** necesita dos modelos distintos, y **Modelo A** y **Modelo B** no heredan el modelo global. El juez a ciegas usa el modelo del coordinador, salvo que elijas otro.

### Guardar una configuración {#saved-briefs}

**Guardar configuración** conserva el objetivo, las notas, el guion, los agentes y **Iniciar automáticamente**, pero no el horario. **Elige una configuración** rellena el formulario con una.

Para actualizar una, guárdala con el mismo nombre y elige **Reemplazar**. Se eliminan en **Configuración → Misiones**.

### Limitar la profundidad de subagentes {#profiles}

En **Configuración → Misiones**, **Profundidad de subagentes** fija cuántos niveles de subagentes pueden lanzar los agentes. Se aplica a todas las conversaciones de OpenCode del proyecto, no solo a las Misiones.

Elige **Heredar** o un número hasta 10. La elección se guarda al momento y las conversaciones en ejecución no cambian. Un número permite además que los subagentes General lancen los suyos hasta esa profundidad, aunque otro archivo de configuración lo prohíba. El botón de información muestra la profundidad en vigor y los archivos implicados.

## Ejecutarla según un horario {#daily-schedules}

Una Misión puede ejecutarse una y otra vez, o cuando algo cambia en un proyecto.

1. En el formulario, elige **Horario** en **Lanzar cuando**. De entrada, el horario es todos los días a las 09:00.
2. Cambia el horario, activa **Iniciar automáticamente** y elige **Crear**.

Con **Iniciar automáticamente** activado, la Misión espera a su primera fecha. Desactivado, se crea en pausa.

Ocupa una sola línea en la lista y conserva una sola conversación de coordinador. Selecciónala para ver el próximo lanzamiento, las **Ejecuciones anteriores** (las 20 últimas, con el motivo si alguna falló), **Pausar**, **Reanudar** y **Editar la misión seleccionada**.

El equipo y el servidor CodeNomad tienen que estar en marcha. Consulta [lo que sigue funcionando](#lifetime).

### Elegir cuándo se lanza {#native-scheduling}

Las opciones son **Todos los días**, **Cada N horas**, **Cada N minutos**, **Días de la semana elegidos**, **Un día de cada mes**, **Una vez, en una fecha** y **Avanzado (cron)**.

- Comprueba la **Zona horaria guardada (IANA)**: al principio es la tuya local.
- **Un día de cada mes** se salta los meses que no tienen ese día.
- **Una vez, en una fecha** no se puede combinar con un evento.
- **Añadir un criterio** añade otro horario o evento.

### Lanzar ante un evento {#scheduling-conditions}

En el tipo de un criterio, elige un evento:

- **Cambios en archivos explícitos**: archivos del proyecto, una ruta por línea, hasta 128.
- **Nuevos commits en una rama local** o **Nuevos commits en una rama remota**.
- **Actividad del repositorio**: una pull request (merge request) nueva o fusionada, o una issue nueva, en GitHub, GitLab o Gitea.
- **Nueva pull request de GitHub**, **Nueva issue de GitHub**, **Nueva notificación de GitHub** o **Nueva alerta de Dependabot**.

Si solo hay eventos, se comprueban cada 15 minutos. Un evento colocado después de un horario es su condición («si»): en cada fecha, la Misión solo se lanza si algo ha cambiado. Los criterios del mismo tipo se unen con «o».

La primera comprobación solo registra cómo están las cosas, así que los cambios anteriores no lanzan nada.

Para leer una forja, CodeNomad usa `gh`, `glab` o `tea` en el equipo que ejecuta el servidor. Los repositorios públicos de github.com, gitlab.com, codeberg.org y gitea.com se pueden leer sin ellos. Las notificaciones de GitHub y las alertas de Dependabot necesitan un `gh` con sesión iniciada y acceso a ellas.

### Ejecuciones, esperas y límites {#scheduling-limits}

En **Sesión del coordinador**, **Nueva sesión** da a la Misión su propia conversación. **Sesión existente** usa una del proyecto, que conserva su historial, modelo y permisos. Las Misiones que comparten conversación se turnan.

- Las ejecuciones nunca se solapan. Un lanzamiento que toca mientras la Misión está trabajando o en pausa espera a que termine esa ejecución.
- Los lanzamientos perdidos mientras el servidor estaba parado se ejecutan una sola vez. Las fechas que pasaron mientras la tenías en pausa se saltan, salvo un lanzamiento único.
- Cada lanzamiento vuelve a planificar el trabajo y conserva las tareas que quedaron sin terminar.

Una programación que el formulario no puede mostrar aparece como **Política de programación guardada** y no cambia hasta que la reemplaces.

## Entender las marcas {#status-colours}

La línea de una Misión indica en qué punto está: «En curso», «En pausa», «Preparada», «Esperando ejecución programada», «Interrumpida», «Completada», «Fallida» o «Detenida». Una Misión programada tiene un icono de repetición.

Para quitar la marca de una tarea terminada, selecciónala o elige **Marcar como leído**.

## Leer los informes {#briefings}

**Resumen** muestra los logros registrados, los obstáculos notificados y el informe final. Una Misión programada añade **Ejecuciones anteriores**.

## Cuándo se pausa sola una Misión {#coordinator-goal}

No hay límite de rondas. CodeNomad pausa una Misión cuando interrumpes a su coordinador, o tras cinco turnos sin avances. Después de un turno fallido lo intenta de nuevo 1, 4, 16 y 64 minutos más tarde, y entonces la pausa. Elige **Reanudar** para continuar.

## Darle contexto anterior {#context-flow}

Una Misión nueva no conoce tus otras conversaciones. Pon lo importante en **Objetivo** o en **Notas**.

### Pedir a los agentes que busquen en conversaciones anteriores {#context-search}

Mientras CodeNomad está en ejecución, los agentes pueden buscar en las conversaciones guardadas del proyecto. Pídelo cuando importen las conclusiones anteriores.

## Qué sigue funcionando {#lifetime}

Las Misiones continúan cuando cierras un proyecto o todas las ventanas, mientras el equipo siga encendido. **Configuración → General → Mantener el equipo activo mientras CodeNomad esté en ejecución** evita además que se suspenda entre ejecuciones programadas.

Cuando el servidor CodeNomad se detiene, un agente que ya está trabajando termina su turno. La Misión continúa cuando vuelve el servidor, y lo que pausaste o detuviste sigue así. Para volver a una versión anterior, consulta [Actualizaciones](updates.md).

## Eliminar una Misión {#cleanup}

Selecciónala, elige **Eliminar la misión seleccionada…** y confirma. Esto detiene su trabajo y elimina también sus submisiones. **No volver a preguntar** se salta la pregunta hasta que vuelvas a activar **Confirmar antes de eliminar una misión** en **Configuración → General**.

Sus conversaciones se conservan. Para eliminar las que CodeNomad creó para ella, incluidas las subsesiones, activa **Eliminar una misión también elimina las conversaciones de sus tareas** en **Configuración → Misiones**. Se conserva una conversación que elegiste tú, o que use otra Misión sin terminar.

## Mostrar u ocultar las Misiones {#activation}

En **Personalizar panel derecho**, desactiva **Misiones** y confirma. Esto desactiva las Misiones en el servidor: no se lanza nada y los agentes pierden las herramientas de Misiones. No se borra nada. Actívalas de nuevo para seguir donde estabas.
