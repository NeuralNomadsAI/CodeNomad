# Misiones

Una Misión reúne un objetivo, una conversación del coordinador, tareas y resultados. Abre **Misiones** en el panel derecho.

La pestaña **Misiones** aparece si el espacio de trabajo actual la admite. Si la lista no se carga, elige **Reintentar**.

## Mostrar u ocultar Misiones {#activation}

En **Personalizar panel derecho**, marca **Misiones** para mostrar la pestaña o desmárcala y confirma para ocultarla. El gesto también desactiva las Misiones en el servidor CodeNomad conectado: los agentes pierden las herramientas de Misión y no empieza ninguna ronda ni ejecución programada hasta que vuelvas a marcarla. Las ejecuciones omitidas mientras tanto se realizan entonces una sola vez. No se elimina ni se pausa nada. Si falla el cambio, la pestaña conserva la visibilidad elegida. **Restablecer** solo cambia la disposición.

## Crear una Misión {#create}

Los clientes emparejados usan el mismo formulario y los mismos controles.

Elige **Crear misión** para abrir el formulario. Sustituye al árbol hasta que elijas **Crear** o **Cancelar**. Al confirmarse la creación, se selecciona la misión; si se rechaza, el formulario sigue editable.

Pide a un agente en cualquier conversación del proyecto, incluido un subagente o una ejecución programada, que prepare una Misión separada, puntual o programada. Su conversación permanece igual; por defecto se crea una nueva conversación del coordinador. Mantén disponible el backend de CodeNomad responsable. **Iniciar automáticamente** autoriza el primer inicio de esa nueva Misión; la recuperación lee el resultado original. Los agentes también pueden listar, guardar, pausar, reanudar y eliminar las Misiones programadas del proyecto, incluidas las creadas en el editor. Una acción no confirmada conserva su solicitud original para consultar el estado en modo de solo lectura.

### Configuración {#saved-briefs}

Los agentes pueden consultar todas las Misiones del proyecto, incluidas las tuyas, desde cualquier conversación propia. Las vistas de solo lectura incluyen tareas, resultados, limpieza, ejecuciones programadas y selección de fuentes; consultar nunca inicia ni reintenta trabajo.

También pueden diagnosticar la programación, preparar sus ajustes conservando un OFF explícito y reanudar una edición parcial confirmada con la solicitud original.

En las Missions puntuales, los agentes pueden iniciar, reanudar, pausar suavemente, interrumpir de inmediato, detener, editar, eliminar, recuperar la coordinación tras un fallo o pedir un informe pendiente. Esto incluye las Missions que usted creó, con las mismas comprobaciones de admisión y revisión del panel. La eliminación sigue su preferencia para las sesiones administradas salvo indicación expresa. Las acciones y limpiezas sin confirmar conservan su identidad original; los agentes leen el estado guardado antes de continuar explícitamente una acción parcial confirmada.

**Configuración** carga opcionalmente objetivo, notas, guion y perfiles guardados. Su nombre proporciona el título editable. Revisa los campos.

Los agentes pueden leer, guardar, reemplazar o renombrar, eliminar y reparar configuraciones, incluidas las instrucciones de una Misión existente. También pueden cambiar los perfiles predeterminados globalmente o por guion, restaurar la herencia, restablecer preferencias inválidas y cambiar la preferencia de eliminación de conversaciones de tareas. La biblioteca y estas preferencias se aplican a todos los proyectos del perfil de CodeNomad. La profundidad de subagentes del proyecto admite 1–10 o **Heredar**, incluida la reparación de un bloque de configuración vacío. Cada cambio comprueba el último valor leído y conserva las modificaciones humanas posteriores.

**Guardar configuración**, abajo junto a **Cancelar** y **Crear**, asigna un nombre y guarda una configuración reutilizable. Incluye **Iniciar automáticamente**; la programación se elige aparte. Usa el engranaje de misiones para abrir **Configuración** y elige **Misiones** para ver la biblioteca de configuraciones. Eliminar una configuración conserva las misiones y conversaciones existentes.

Para sustituir una configuración guardada, usa su nombre y elige **Reemplazar**. Si varias tienen ese nombre, carga primero la que quieras sustituir. Un nombre nuevo guarda una copia mientras haya espacio en la biblioteca.

### Objetivo, Título y Notas {#mission-instructions}

- **Objetivo**: El resultado que buscas y cómo comprobarlo.
- **Título**: Nombre en el árbol. En una misión vacía, se toma de la primera frase del objetivo, hasta 60 caracteres; puedes editarlo.
- **Notas**: Contexto, restricciones o instrucciones adicionales opcionales para los agentes.

### Opciones y guion {#playbooks}

**Guion** elige el método del coordinador; [Guiones](playbooks.md) explica roles y pasos. Opciones: Misión flexible, Depuración, Exploración, Entrega de producto, Comparar dos modelos.

Los permisos nativos siguen vigentes. Commits, pushes, pull requests y cambios en el seguimiento de incidencias requieren pedir expresamente esa acción en el objetivo o las Notas.

### Profundidad de subagentes {#profiles}

**Profundidad de subagentes** afecta a todas las conversaciones OpenCode del proyecto. **Heredar** o 1–10 se guarda inmediatamente. El **ⓘ** muestra profundidad efectiva observada, permisos y archivos de configuración. Si se conoce la profundidad heredada efectiva, el selector muestra **Heredar ({depth})**.

La información de profundidad de subagentes identifica su origen efectivo en **Archivo de configuración de OpenCode:**.

Guardar una profundidad de proyecto también permite que los subagentes deleguen dentro de ese límite, prevaleciendo sobre restricciones compatibles de General en otros archivos. **Heredar** quita la regla añadida. Guardar no recarga OpenCode ni cambia conversaciones en curso.

### Agentes y modelos {#agents-models}

Despliega **Agentes y modelos** para editar una fila de **Agente** / **Modelo** / **Razonamiento** por rol. El resumen mantiene visibles las opciones elegidas al plegar la sección. La creación parte de los valores por defecto de **Configuración → Misiones**; los cambios en el formulario se aplican a esta misión.

Establece valores por defecto para **Todas las misiones** o un guion concreto. Cada cambio se guarda de inmediato. Las listas de modelos siguen los ajustes de visibilidad y favoritos del selector de conversación; un modelo guardado fuera de la lista sigue seleccionado.

**Comparar dos modelos** requiere A y B distintos; cambiar solo Razonamiento no basta. El juez usa el modelo del coordinador salvo otra selección. Usar A o B como juez puede sesgar la comparación.

[Programar una misión](missions.md#native-scheduling) requiere elegir explícitamente un agente y un modelo para el coordinador y cada rol del guion.

### Iniciar automáticamente {#automatic-start}

**Iniciar automáticamente** está fuera de Programación y desactivado por defecto. Desactivado crea una Misión en pausa para iniciarla después desde ▶. Activado solicita el inicio tras confirmar la creación, con las comprobaciones habituales y la preparación automática de la programación.

Si el inicio automático de una Misión de una sola ejecución no se confirma, usa **Comprobar estado** en la Misión creada antes de reintentar.

### Autonomía del coordinador {#coordinator-goal}

Las misiones continúan sin límite de rondas mientras avanzan las tareas. El coordinador espera los informes de las submisiones y se pausa tras cinco rondas sin progreso. Usa los controles de la misión para reanudarla. Una misión a la que solo le quedan submisiones programadas sigue activa sin nuevas rondas.

## Programación {#daily-schedules}

Una Misión con un horario repetido o un evento sigue siendo una sola fila de la lista: cada lanzamiento sustituye al anterior en la misma conversación de coordinación y espera mientras el anterior siga activo. Su detalle muestra **Lanzar cuando**, **Estado deseado**, la próxima activación o comprobación, **Pasadas iniciadas** y **Ejecuciones anteriores** (fecha y resultado de hasta 20 lanzamientos anteriores, con el motivo debajo de las ejecuciones fallidas cuando está registrado). Con **Iniciar automáticamente** desactivado, se crea en pausa. **Editar la misión seleccionada** abre un editor en el panel; el próximo lanzamiento usa los cambios guardados. **Eliminar la misión seleccionada…** quita primero su programación. Usa los [controles de la barra de herramientas](#controls-recovery) para pausar, reanudar o detener la misión.

### Criterios {#native-scheduling}

En el formulario de creación, elige **Horario** en **Lanzar cuando**. El primer criterio es **Horario**, que comienza en **Todos los días** a las `09:00` (`0 9 * * *` en **Expresión cron**).

Elige un atajo de repetición (**Todos los días**, **Cada N horas**, **Cada N minutos**, **Días de la semana elegidos** o **Un día de cada mes**) para rellenar **Expresión cron**, o edita **Expresión cron** directamente (**Avanzado (cron)**). **Un día de cada mes** omite los meses que no tienen el día elegido. **Zona horaria guardada (IANA)** siempre aparece para un horario y parte de la zona local detectada, o `UTC` si no se detecta. **Una vez, en una fecha** lanza la misión una sola vez, en la **Fecha** y la hora indicadas, en la zona horaria del horario; no se puede combinar con una condición de evento.

**Añadir un criterio** añade otra fila de horario. Usa el selector de tipo de una fila para elegir entre **Horario** y criterios de evento; al cambiar de tipo se restablecen sus campos. Usa ↑ y ↓ para reordenar las filas y la papelera para quitar una. Conserva al menos un criterio.

La programación funciona mientras el servidor CodeNomad esté en marcha y OpenCode disponible.

### Eventos y combinaciones {#scheduling-conditions}

En **Actividad del repositorio**, pulsa el botón de proveedor para recorrer GitHub, GitLab y Gitea, y el de evento para recorrer las solicitudes de cambio abiertas o fusionadas y las incidencias nuevas. Introduce el nombre del servidor en **Git** y `owner/repository` en **Repositorio**. **Autor (opcional)** admite nombres como `dependabot[bot]`.

Las comprobaciones usan `gh`, `glab` o `tea` en el equipo donde funciona el servidor CodeNomad, incluso con todas las ventanas cerradas. Los repositorios públicos admiten acceso anónimo; para servicios autoalojados, inicia sesión en ese host con la CLI. Hay criterios de GitHub separados para solicitudes de cambios nuevas, incidencias, notificaciones y alertas de Dependabot. Las notificaciones y alertas usan `gh` con sesión iniciada y [acceso a notificaciones](https://docs.github.com/en/rest/activity/notifications) o [lectura de alertas](https://docs.github.com/en/rest/dependabot/alerts). Se conserva el estado de lectura; se incluyen las alertas resueltas o descartadas. Deja **Repositorio de GitHub (opcional)** vacío para seguir todas las notificaciones de la cuenta.

En **Nuevos commits en una rama local**, escribe el directorio del repositorio local en **Repositorio** y el nombre de la rama en **Rama**. En **Nuevos commits en una rama remota**, recorre los proveedores con el botón y completa **Git**, **Repositorio** (`owner/repository`) y **Rama**. En **Cambios en archivos explícitos**, introduce una sola ruta relativa al proyecto en **Rutas relativas de archivos (una por línea)**. El campo admite una sola línea y elimina los saltos de línea al pegar. Añade un criterio distinto por archivo.

- **o**: Combina horarios adyacentes o eventos adyacentes.
- **si**: Convierte en condiciones los eventos tras los horarios. A la hora programada, uno debe haber cambiado desde el punto de control guardado de ese horario.

Las programaciones solo de eventos creadas en el formulario comprueban los eventos iniciales cada 15 minutos (las programaciones guardadas pueden usar otra cadencia). La primera comprobación programada establece la referencia, por lo que los cambios anteriores pasan a formar parte de ella sin lanzar una ejecución; el punto de control avanza cuando se activa un lanzamiento, de modo que un lanzamiento fallido no vuelve a dispararse por el mismo evento. Las pasadas no se solapan.

### Contadores e historial {#scheduling-limits}

En **Sesión del coordinador**, el valor predeterminado es **Nueva sesión**. Cada lanzamiento de una misión programada reutiliza la misma conversación. Selecciona **Sesión existente** para elegir una conversación principal apta de la copia de trabajo abierta; la misión usa la Location de esa conversación. Cada lanzamiento usa el perfil del coordinador y conserva el historial y los permisos. Los controles de misión también afectan al trabajo que ya esté en marcha en esa conversación. Varias misiones pueden usar la misma conversación: trabajan en ella de una en una. Si llega la hora de un lanzamiento mientras el anterior sigue trabajando o está en pausa, espera a que termine.

Puedes pedir a un agente que prepare la programación con su conversación raíz actual. Los pases esperan a que la conversación esté inactiva.

Una política guardada que el editor no puede representar se conserva en **Política de programación guardada** hasta que la reemplaces explícitamente. Una misión guardada que tenía una fecha de fin, un límite de lanzamientos o un presupuesto de tokens vuelve en pausa, y sus notas indican qué límites ya no se aplican.

Para una misión inmediata, elige **Añadir conversación** en **Conversaciones seguidas** y selecciona una conversación. Antes de elegir **Iniciar**, cambia la selección o quítala con ×.

La comprobación de una rama remota lee directamente el repositorio que indicaste, sin hacer un fetch local. Varios commits entre comprobaciones producen una sola ejecución.

## Árbol y resultados {#tracking}

El chevrón despliega o contrae las tareas de una misión. Haz clic en una fila para seleccionar la misión o la tarea; las acciones de la selección quedan en el encabezado. Una misión sin tareas no tiene chevrón. **Filtrar misiones** filtra las misiones a medida que se cargan, con las más recientes primero.

El icono del ojo muestra u oculta **Resumen** en el lector central y sigue tu selección mientras está activo. Selecciona la misión y elige **Abrir conversación** para ir al coordinador, o selecciona una tarea y elige **Abrir la conversación de la tarea** si está disponible. El modo conversación también sigue la selección. Cada modo desactiva el otro. Vuelve a pulsar el botón activo para dejar de seguir la selección. **Más acciones** (⋯) contiene los comandos disponibles de interrupción, guardado de configuración y edición.

En la parte superior del lector, **Vista de nodos** muestra la misión como un grafo: un nodo por tarea, con una flecha de cada tarea a las que dependen de ella. Las tareas sin relación con ninguna otra aparecen al final. Los nodos aparecen y cambian de estado mientras avanza la misión. Haz clic en un nodo para leer su tarea, o en el de una submisión para ver su propio grafo. Desde una tarea, **Vista de nodos** te devuelve al grafo. Esta vista no modifica nada en la misión.

La selección, las secciones expandidas y el lector pertenecen a cada pestaña de proyecto y se restauran con ella. Las pestañas duplicadas pueden leer informes distintos o mantener un informe en una y la conversación, un archivo o una vista previa web en otra. Abrir o cerrar un lector cambia solo esa pestaña; el trabajo de las Misiones y las confirmaciones de lectura de resultados terminados siguen compartidos dentro de la ventana.

Las misiones y las tareas de la misión seleccionada se cargan automáticamente. Si falla la actualización, la última lista sigue visible. Elige **Reintentar** para actualizarla.

### Colores y estados {#status-colours}

La bandera muestra el estado de la misión; el chevrón indica si sus tareas requieren atención. Las entradas recurrentes tienen un icono de repetición.

| Color y forma | Significado |
| --- | --- |
| Rojo | Una pregunta o permiso necesita tu respuesta. Selecciona la misión o tarea para abrir el panel de solicitudes. |
| Amarillo | Se ha observado trabajo nativo en curso. |
| Símbolo de pausa naranja | En pausa hasta que reanudes. |
| Triángulo de advertencia naranja | Interrumpido, con una acción para continuar. |
| Verde | Una misión, tarea o ejecución programada correcta está pendiente de revisión en esta ventana. |
| Reloj de arena de acento | **Esperando ejecución programada**: la próxima activación está confirmada. El color sigue la paleta. |
| Solo el icono de acento | Misión preparada o tarea sin iniciar. |
| Neutro | Resultado revisado o programación detenida. Consulta el texto de estado. |

Seleccionar o pulsar/barrer iconos verdes confirma resultados; el menú del chevrón ofrece **Marcar como leído**. Para **Ejecución correcta por revisar**, selecciona explícitamente la fila recurrente en la ventana activa o usa **Marcar como leído**. El icono vuelve a espera si la programación sigue activa; en caso contrario, a neutro. Los resultados nuevos que llegan a una fila ya seleccionada permanecen sin leer.

Las tareas retiradas conservan historial.

### Preguntas y decisiones {#questions}

Se pide al coordinador que resuelva las preguntas por sí mismo y anote sus elecciones. Puede preguntarte una vez antes de la primera tarea de una misión única y, después, solo si tu objetivo o tus **Notas** lo piden. Responde en el panel de interrupciones. Selecciona una tarea de decisión para ver el resultado y **Resumen**, además de **Siguientes pasos recomendados** y **Pruebas** si se incluyen. Una tarea terminada sin informe actual muestra **Hecha** y, si está disponible, **Nota del coordinador**. Consulta los [Guiones](playbooks.md).

### Progreso y resumen {#briefings}

Abre **Resumen** en el lector central para consultar los logros registrados, los obstáculos informados y el resumen final del coordinador, o elige **Abrir conversación** para escribir directamente al coordinador.

## Contexto y resultados {#context-flow}

Misiones y pasadas nuevas tienen planes propios. Lleva resultados útiles a Objetivo o Notas.

### Buscar conversaciones anteriores {#context-search}

Con CodeNomad funcionando, los agentes pueden buscar conversaciones guardadas del proyecto. Pídelo cuando importen conclusiones previas; no se hereda automáticamente el contexto completo.

## Cierre y reinicios {#lifetime}

Cerrar un proyecto o todas las ventanas no detiene las misiones: el servidor CodeNomad continúa sus rondas y su calendario. Si se detiene el propio servidor, un agente que ya está trabajando termina su ronda y las misiones siguen cuando el servidor vuelve; las ejecuciones programadas omitidas mientras tanto se realizan una sola vez. Lo que pausaste o detuviste sigue así.

Si vuelve a una versión de CodeNomad anterior a las misiones en el servidor, regresan tal como estaban al actualizar, normalmente en pausa: compruébelas y reanude las que deban continuar.

Una Misión puntual en curso sigue asignando sus tareas y entregando sus informes aunque ninguna ventana de CodeNomad tenga el proyecto abierto. Las variables de entorno y los ajustes de permisos cambiados en CodeNomad vuelven a aplicarse a esas conversaciones cuando el proyecto está abierto.

## Pausa, parada y acciones no confirmadas {#controls-recovery}

⏸ **Pausar** permite que las conversaciones activas terminen los pasos en curso. Los nuevos pasos y los lanzamientos programados esperan hasta que elijas ▶ **Reanudar**. **Interrumpir ahora** solicita una interrupción inmediata. Los efectos de las herramientas pueden continuar tras una interrupción; revisa los resultados parciales.

Tras la confirmación, ■ **Detener misión definitivamente** finaliza la ejecución en curso y marca la misión como **Detenida**. Durante una ejecución programada, también elimina las programaciones activas y cancela los próximos lanzamientos.

Entre ejecuciones, ■ **Detener programación definitivamente** pide confirmación y luego elimina la programación. La misión permanece en la lista.

Conserva la solicitud original no confirmada: mientras la vista de una programación nativa o el editor estén abiertos, CodeNomad la vuelve a leer automáticamente hasta resolverla y reintenta por sí solo únicamente una preparación parcial exactamente registrada. Usa **Comprobar estado** para controles de Misiones puntuales, y **Actualizar mapa de misión** para una creación puntual ordinaria cuando se ofrezcan; no crees una acción sustitutiva.

Una misión puntual interrumpida o fallida puede ofrecer **Recuperar la misión interrumpida**. En tareas aptas, puedes recuperar un informe pendiente.

## Editar, eliminar y limpiar conversaciones {#cleanup}

La limpieza de conversaciones de tareas es una opción de Misiones puntuales. Eliminar programaciones nativas conserva sus conversaciones.

Elige **Más acciones → Editar la misión seleccionada**. El formulario de creación muestra el título, objetivo, notas, misión superior, playbook, agentes, modelos y niveles de razonamiento. Puedes añadir, cambiar o quitar la programación y ajustar el inicio automático entre ejecuciones. Al guardar se actualiza la misma misión y se conserva la conversación del coordinador.

Detén el trabajo antes de eliminarlo. La Misión puntual se elimina tras una confirmación; **No volver a preguntar** la omite hasta que reactives **Confirmar antes de eliminar una misión** en **Configuración → General**. Eliminar programación cierra primero futuros inicios.

Para eliminar también las conversaciones de tareas que cumplan los requisitos, activa **Eliminar una misión también elimina las conversaciones de sus tareas** en **Configuración → Misiones**. Se conservan las conversaciones de coordinadores, las reutilizadas o compartidas y aquellas cuya propiedad no se puede determinar. **Limpieza de conversaciones** muestra la limpieza pendiente y las opciones de reintento. Eliminar una configuración guardada conserva la misión.
