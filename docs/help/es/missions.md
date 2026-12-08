# Misiones

Una Misión reúne un objetivo, una conversación del coordinador, tareas y resultados. Abre **Misiones** en el panel derecho.

Si Misiones no está disponible, **Ajustes de OpenCode** abre la recuperación del servicio para un plugin ausente o con errores. **Diagnóstico del servidor** abre el informe de diagnóstico en Configuración → Info cuando el puente local de Misiones del servidor no está disponible.

## Mostrar u ocultar Misiones {#activation}

En **Personalizar panel derecho**, marca **Misiones** para mostrar la pestaña o desmárcala y confirma para ocultarla. El gesto también escribe `codenomad.missions` o `-codenomad.missions` en la configuración global del servidor OpenCode conectado. Las reglas del proyecto pueden prevalecer. Desactivar no elimina ni pausa nada, pero pueden omitirse ejecuciones programadas. Si falla la escritura, la pestaña conserva la visibilidad elegida. **Restablecer** solo cambia la disposición. **Estado → Plugins** omite el aviso para esa regla global exacta; las demás desactivaciones siguen ofreciendo **Reactivar**.

## Crear una Misión {#create}

Los clientes emparejados usan el mismo formulario y los mismos controles.

**Crear misión** sustituye el árbol por el formulario hasta crear o cancelar. Una creación confirmada selecciona la misión; una creación rechazada deja el formulario editable.

Pide a un agente en cualquier conversación del proyecto, incluido un subagente o una ejecución programada, que prepare una Misión separada, puntual o programada. Su conversación permanece igual; por defecto se crea una nueva conversación del coordinador. Mantén disponible el backend de CodeNomad responsable. **Iniciar automáticamente** autoriza el primer inicio de esa nueva Misión; la recuperación lee el resultado original. Los agentes también pueden listar, guardar, pausar, reanudar y eliminar las Misiones programadas del proyecto, incluidas las creadas en el editor. Una acción no confirmada conserva su solicitud original para consultar el estado en modo de solo lectura.

### Configuración {#saved-briefs}

Los agentes pueden consultar todas las Misiones del proyecto, incluidas las tuyas, desde cualquier conversación propia. Las vistas de solo lectura incluyen tareas, resultados, limpieza, ejecuciones programadas y selección de fuentes; consultar nunca inicia ni reintenta trabajo.

También pueden diagnosticar la programación, preparar sus ajustes conservando un OFF explícito y reanudar una edición parcial confirmada con la solicitud original.

En las Missions puntuales, los agentes pueden iniciar, reanudar, pausar suavemente, interrumpir de inmediato, detener, editar, eliminar, recuperar la coordinación tras un fallo y pedir un informe pendiente o una actualización. Esto incluye las Missions que usted creó, con las mismas comprobaciones de admisión y revisión del panel. La eliminación sigue su preferencia para las sesiones administradas salvo indicación expresa. Las acciones y limpiezas sin confirmar conservan su identidad original; los agentes leen el estado guardado antes de continuar explícitamente una acción parcial confirmada.

**Configuración** carga opcionalmente objetivo, notas, guion, perfiles y sesiones guardados. Su nombre proporciona el título editable. Revisa los campos.

Los agentes pueden leer, guardar, reemplazar o renombrar, eliminar y reparar configuraciones, incluidas las instrucciones de una Misión existente. También pueden cambiar los perfiles y las sesiones predeterminados globalmente o por guion, restaurar la herencia, restablecer preferencias inválidas y cambiar la preferencia de eliminación de conversaciones de tareas. La biblioteca y estas preferencias se aplican a todos los proyectos del perfil de CodeNomad. La profundidad de subagentes del proyecto admite 1–10 o **Heredar**, incluida la reparación de un bloque de configuración vacío. Cada cambio comprueba el último valor leído y conserva las modificaciones humanas posteriores.

**Guardar configuración**, abajo junto a Cancelar y Crear, conserva una configuración reutilizable sin crear ni iniciar una Misión. Programación e inicio automático se eligen aparte. El engranaje abre Preferencias y la biblioteca; eliminar una configuración conserva las misiones y conversaciones.

Para sustituir una configuración guardada, usa su nombre y elige **Reemplazar**. Si varias tienen ese nombre, carga primero la que quieras sustituir. Un nombre nuevo guarda una copia mientras haya espacio en la biblioteca.

### Objetivo, Título y Notas {#mission-instructions}

- **Objetivo**: El resultado que buscas y cómo comprobarlo.
- **Título**: Nombre en el árbol. En una misión vacía, se toma de la primera frase del objetivo, hasta 60 caracteres; puedes editarlo.
- **Notas**: Contexto, restricciones o instrucciones adicionales opcionales para los agentes.

### Opciones y guion {#playbooks}

**Guion** elige el método del coordinador; [Guiones](playbooks.md) explica roles y pasos. Opciones: Misión flexible, Depuración, Exploración, Entrega de producto, Comparar dos modelos.

Los permisos nativos siguen vigentes. Commits, pushes, pull requests y cambios en el seguimiento de incidencias requieren pedir expresamente esa acción en el objetivo o las Notas.

### Delegación y profundidad {#profiles}

En **Sesiones de tareas**, elige **Subagentes nativos** bajo el coordinador o **Sesiones independientes**. Ambas opciones respetan los permisos y límites de anidación de OpenCode.

**Profundidad de subagentes** afecta a todas las conversaciones OpenCode del proyecto. **Heredar** o 1–10 se guarda inmediatamente. El **ⓘ** muestra profundidad efectiva observada, permisos y archivos de configuración. Si se conoce la profundidad heredada efectiva, el selector muestra **Heredar ({depth})**.

La información de profundidad de subagentes identifica su origen efectivo en **Archivo de configuración de OpenCode:**.

Guardar una profundidad de proyecto también permite que los subagentes deleguen dentro de ese límite, prevaleciendo sobre restricciones compatibles de General en otros archivos. **Heredar** quita la regla añadida. Guardar no recarga OpenCode ni cambia conversaciones en curso.

### Agentes y modelos {#agents-models}

Despliega **Agentes y modelos** para editar Agente / Modelo / Razonamiento por rol. El resumen conserva las selecciones al plegar. Se parte de los valores de Preferencias; los cambios aquí son para esta Misión.

El engranaje abre los valores de todas las misiones o de un guion. Preferencias guarda cada cambio inmediatamente. Las listas siguen visibilidad y favoritos del selector de conversación; un modelo guardado fuera de la lista sigue seleccionado.

**Comparar dos modelos** requiere A y B distintos; cambiar solo Razonamiento no basta. El juez usa el modelo del coordinador salvo otra selección. Usar A o B como juez puede sesgar la comparación.

La programación basada en calendario requiere agente y modelo explícitos para el coordinador y cada rol del guion.

### Iniciar automáticamente {#automatic-start}

**Iniciar automáticamente** está fuera de Programación y desactivado por defecto. Desactivado crea una Misión en pausa para iniciarla después desde ▶. Activado solicita el inicio tras confirmar la creación, con las comprobaciones habituales y la preparación automática de la programación.

### Mantener activo al coordinador con /goal {#coordinator-goal}

**Mantener activo al coordinador con /goal** está disponible para Misiones puntuales y desactivado por defecto. Activado, al iniciar la Misión se activa `/goal` de OpenCode en el coordinador; pausar y reanudar la Misión pausan y reanudan ese objetivo, y finalizar o detener lo elimina. Si OpenCode se reinicia durante la ejecución, Misiones reanuda automáticamente el objetivo pausado por el reinicio (incluso con CodeNomad cerrado si las automatizaciones de OpenCode están activas), manteniendo intactas las pausas manuales, por bloqueo o por límite de rondas. El estado en vivo y los controles aparecen en el resumen de la Misión.

## Programación {#daily-schedules}

Una Misión con un horario repetido o un evento sigue siendo una sola fila de la lista: cada lanzamiento sustituye al anterior en la misma conversación de coordinación y espera mientras el anterior siga activo. Su detalle muestra **Lanzar cuando**, **Estado deseado**, la próxima activación o comprobación, **Pasadas iniciadas** y **Ejecuciones anteriores** (fecha y resultado de hasta 20 lanzamientos anteriores). Con **Iniciar automáticamente** desactivado, se crea en pausa. **Editar la misión seleccionada** vuelve a abrir el formulario de creación, y el siguiente lanzamiento usa lo que guarde. **Eliminar la misión seleccionada…** quita primero su programación. ⏸ de la barra de herramientas la pausa por completo, el lanzamiento en curso y su programación, y ▶ reanuda ambos. ■ detiene el lanzamiento en curso; cuando ya no se ejecuta nada, detiene definitivamente la programación y deja la Misión en la lista.

### Criterios {#native-scheduling}

El botón **i** abre la [ayuda de programación](missions.md#native-scheduling).

El primer criterio es **Una vez, ahora**. **Añadir un criterio** agrega otro. Elige su tipo, elimina con × o reordena por el asa; Alt+Arriba/Abajo mueve el asa enfocada.

Puedes elegir una vez ahora, cada N horas, a diario, días de la semana, día del mes y **Avanzado (cron)**. Se usa la zona guardada. **Avanzado (cron)** siempre muestra **Zona horaria guardada (IANA)**. Se omiten los meses que carecen del día elegido.

**Una vez, ahora** fija su instante al iniciar y ofrece una sola oportunidad, que una condición puede consumir sin lanzar. Se necesitan OpenCode y el equipo de ejecución disponibles.

Al iniciar o reanudar, la programación se prepara automáticamente en la configuración OpenCode del proyecto.

### Eventos y combinaciones {#scheduling-conditions}

Elige **Actividad del repositorio → Evento** y los filtros opcionales en la misma tarjeta. Los commits de Git comparten este menú con los eventos del repositorio GitHub, GitLab o Gitea detectado automáticamente, como en Contribute (`upstream`, luego `origin`). Los tres admiten nuevas PR/MR, PR/MR fusionadas y nuevas issues, con **Autor (opcional)**, incluido `dependabot[bot]`. Elegir un evento fija su repositorio; los criterios guardados conservan su destino.

Las comprobaciones usan `gh`, `glab` o `tea` en el host OpenCode, incluso con CodeNomad cerrado; los repositorios públicos permiten acceso anónimo. Las forjas autohospedadas requieren una CLI conectada a ese host. **github.com** ofrece además notificaciones y alertas Dependabot mediante `gh` conectado, con acceso a [notificaciones](https://docs.github.com/en/rest/activity/notifications) o [lectura de alertas](https://docs.github.com/en/rest/dependabot/alerts). Las notificaciones conservan su estado de lectura; las alertas incluyen las corregidas o descartadas. Las notificaciones guardadas con **Repositorio de GitHub (opcional)** vacío cubren la cuenta. El primer inicio fija la referencia.

Los eventos siguen commits locales o archivos explícitos del proyecto. Elige la fuente dentro del criterio. La búsqueda ignora mayúsculas y minúsculas, también en letras acentuadas. Durante una búsqueda, usa **Cargar más fuentes** en el selector para continuar, aunque la página ya tenga coincidencias. Cambiar el tipo de criterio borra su fuente.

- **o**: Combina horarios adyacentes o eventos adyacentes.
- **si**: Convierte en condiciones los eventos tras los horarios. A la hora programada, uno debe haber cambiado desde la última ejecución correcta.

Los eventos iniciales se comprueban cada 15 minutos. El primer inicio fija la referencia; el éxito la avanza y el fallo la conserva. Las pasadas no se solapan.

### Contadores e historial {#scheduling-limits}

En **Sesión del coordinador**, el valor predeterminado es **Nueva sesión**. Cada lanzamiento de una misión programada reutiliza la misma conversación. Selecciona **Sesión existente** para usar una conversación principal apta. Cada lanzamiento usa el perfil del coordinador y conserva el historial y los permisos. Los controles de misión también afectan al trabajo que ya esté en marcha en esa conversación.

Puedes pedir a un agente que prepare la programación con su conversación raíz actual. Los pases esperan a que la conversación esté inactiva.

Una política guardada que el editor no puede representar se conserva en **Política de programación guardada** hasta que la reemplaces explícitamente. Revisa las condiciones de finalización y los límites antes de editar.

En **Conversaciones seguidas**, usa **Añadir conversación** y elige una conversación, para una Misión inmediata. Antes de iniciar, cambia una selección o quítala con ×.

Elige **Nuevos commits en una rama local** para seguir una referencia Git local o **Nuevos commits en una rama remota** e introduce el nombre de la rama (por ejemplo, `dev`). La comprobación consulta directamente el repositorio detectado, sin un fetch local. Varios commits entre comprobaciones generan un solo pase.

## Árbol y resultados {#tracking}

El chevrón despliega tareas; hacer clic selecciona Misión o tarea. Sus acciones quedan en la cabecera. Sin tareas no hay chevrón. El filtro busca en las entradas cargadas. Las Misiones únicas y recurrentes comparten una lista, con la actividad más reciente primero; una ejecución programada en curso va arriba.

El ojo alterna el resumen central y sigue la selección. **Abrir conversación** lleva al coordinador o tarea. El menú ⋯ contiene las acciones disponibles de actualización, interrupción, configuración y edición.

La selección, las secciones expandidas y el lector pertenecen a cada pestaña de proyecto y se restauran con ella. Las pestañas duplicadas pueden leer informes distintos o mantener un informe en una y la conversación, un archivo o una vista previa web en otra. Abrir o cerrar un lector cambia solo esa pestaña; el trabajo de las Misiones y las confirmaciones de lectura de resultados terminados siguen compartidos dentro de la ventana.

Más entradas y tareas se cargan automáticamente al acercarse al final. Si falla la carga de tareas, usa **Intentar de nuevo** para continuar.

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

El coordinador debe resolver lo posible y preguntar solo decisiones, consentimiento o credenciales pendientes. Contesta en el panel de interrupciones. Exploración distingue decisiones del coordinador de tus respuestas; sesiones independientes guardan decisiones en Notas. Véase [Guiones](playbooks.md).

### Informes de progreso {#briefings}

Se pide al coordinador que publique su evaluación en los hitos clave. Para solicitar otro informe, elige **Pedir una actualización** en **Más acciones** y léelo en **Resumen**.

## Contexto y resultados {#context-flow}

Misiones y pasadas nuevas tienen planes propios. Lleva resultados útiles a Objetivo o Notas.

### Buscar conversaciones anteriores {#context-search}

Con CodeNomad funcionando, los agentes pueden buscar conversaciones guardadas del proyecto. Pídelo cuando importen conclusiones previas; no se hereda automáticamente el contexto completo.

## Cierre y reinicios {#lifetime}

Cerrar CodeNomad no detiene trabajo nativo. Las programaciones nativas activadas funcionan con servicio/equipo disponibles; calendarios sanos se reanudan tras reiniciar el servicio. Pausas, paradas e incertidumbres conservan sus bloqueos.

Algunas acciones de coordinación y recuperación necesitan el servidor CodeNomad.

Una Misión puntual en curso sigue asignando sus tareas y entregando sus informes aunque ninguna ventana de CodeNomad tenga el proyecto abierto. Las variables de entorno y los ajustes de permisos cambiados en CodeNomad vuelven a aplicarse a esas conversaciones cuando el proyecto está abierto.

## Pausa, parada y acciones no confirmadas {#controls-recovery}

Pausa puntual deja acabar los pasos actuales sin empezar otros; **Interrumpir ahora** solicita interrupción inmediata. Parar es terminal y requiere confirmación. La pausa de programación cierra futuros inicios y pide interrumpir la pasada actual. Los efectos de herramientas pueden continuar.

Conserva la solicitud original no confirmada: mientras la vista de una programación nativa o el editor estén abiertos, CodeNomad la vuelve a leer automáticamente hasta resolverla y reintenta por sí solo únicamente una preparación parcial exactamente registrada. Usa **Comprobar estado** para controles de Misiones puntuales, y **Actualizar mapa de misión** para una creación puntual ordinaria cuando se ofrezcan; no crees una acción sustitutiva.

Una misión puntual interrumpida o fallida puede ofrecer **Recuperar la misión interrumpida**. En tareas aptas, puedes recuperar un informe pendiente.

## Editar, eliminar y limpiar conversaciones {#cleanup}

La limpieza de conversaciones de tareas es una opción de Misiones puntuales. Eliminar programaciones nativas conserva sus conversaciones.

La edición en ⋯ abre el mismo formulario. Antes del primer inicio se editan campos desbloqueados; después, instrucciones y Notas cuando esté permitido. Los campos bloqueados explican el motivo.

Detén el trabajo antes de eliminarlo. La Misión puntual se elimina tras una confirmación; **No volver a preguntar** la omite hasta que reactives **Confirmar antes de eliminar una misión** en **Configuración → General**. Eliminar programación cierra primero futuros inicios.

Para eliminar también las conversaciones de tareas aptas, activa **Eliminar una misión también elimina las conversaciones de sus tareas** en las preferencias de Misiones. Se conservan las conversaciones de coordinación, reutilizadas, compartidas o cuya propiedad no puede confirmarse. **Limpieza de conversaciones** muestra la limpieza pendiente y los reintentos. Eliminar una configuración conserva las Misiones.
