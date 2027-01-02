# Proyectos y worktrees

- Un proyecto es una carpeta que has abierto en una pestaña de CodeNomad. Sus conversaciones leen y cambian los archivos de esa carpeta.
- Un worktree es una segunda copia de los archivos de un repositorio Git, en su propia carpeta y en su propia rama. Las conversaciones en worktrees distintos pueden trabajar a la vez sin tocar los archivos de las otras.

## Abrir un proyecto {#open-project}

En una pestaña vacía, haz una de estas cosas:

- En **Explorar**, elige el equipo, selecciona una carpeta y elige **Abrir**.
- Elige un proyecto en **Pestañas recientes**.
- Elige **Clonar repo Git** para copiar uno desde una dirección Git.
- Elige **Pestaña temporal** para [probar algo sin una carpeta](#temporary-workspaces).

Para abrir una pestaña vacía, elige **+** o pulsa Ctrl+N (Cmd+N en macOS).

Cuando eliges un servidor en **Explorar**, ves sus carpetas, no las de tu dispositivo. Consulta [Abrir un proyecto remoto en una pestaña](remote-access.md#remote-project-tabs). **Clonar repo Git** y **Pestaña temporal** actúan entonces también en ese servidor.

### Encontrar una conversación trasladada {#moved-conversation}

Si un agente mueve la conversación a un proyecto abierto o a uno de sus worktrees, elige **Abrir conversación** para continuar en la pestaña de ese proyecto. Si aparece **Buscar una carpeta**, abre la propia carpeta de destino y selecciona la conversación. El borrador y sus archivos adjuntos se quedan en la pestaña de origen.

### Clonar un repositorio {#clone-repository}

Introduce la **URL del repositorio**, comprueba la **Carpeta de destino** que propone CodeNomad y elige **Clonar**.

La casilla **Eliminar primero la carpeta de destino si ya existe.** borra todo lo que haya en esa carpeta. Déjala sin marcar si no estás seguro.

### Detalles sobre las pestañas recientes {#recent-details}

- **Buscar pestañas recientes** filtra por nombre o ruta. La lista conserva las últimas 200.
- **Pestañas recientes** actualiza la hora de un proyecto cuando lo abres, cambias a una conversación, creas una nueva o envías un mensaje en él.
- En un proyecto ya abierto, haz clic en su fila para abrir una segunda pestaña, o elige **Abrir** para ir a la primera.
- **Abierto en otra ventana** significa que el proyecto también está abierto fuera de esta ventana.
- **Acciones del proyecto** ofrece **Renombrar workspace** y **Eliminar de recientes**. Quitarlo no borra ningún archivo ni conversación.

## Usar el lanzador de pestañas nuevas {#new-instance-launcher}

Para abrir un proyecto reciente o un SideCar sin salir de tu pestaña, haz clic derecho o mantén pulsado **+**, o haz clic en la flechita de su esquina. Con el teclado, pon el foco en **+** y pulsa Alt+Abajo. Escribe para filtrar, usa las flechas y después Intro. Esc cierra el lanzador. En una pestaña de un servidor guardado, muestra los proyectos y SideCars de ese servidor y los abre allí.

## Da a cada conversación su propio worktree {#select-create-worktree}

Hazlo antes de dejar que dos agentes cambien el mismo repositorio.

1. Elige **Nueva sesión**.
2. Cerca del campo de mensaje, abre el selector de worktree. **Espacio de trabajo** es tu carpeta original.
3. Elige **+ Crear worktree**, escribe un **Nombre** y pulsa **Crear y usar worktree**.
4. Envía tu petición. Repítelo para cada tarea que se ejecute en paralelo.

Para usar un worktree existente, elígelo en la misma lista.

### Detalles y límites {#worktree-details}

- El nombre es también el de la rama. Una rama nueva parte del último commit del worktree actual de la conversación, así que el repositorio necesita al menos un commit. Una rama existente se usa tal como está, salvo que ya esté en uso (checked out) en otro sitio.
- Los cambios sin commit se quedan donde están; el worktree nuevo no los recibe.
- Los worktrees nuevos se crean en `.codenomad/worktrees` dentro del repositorio.
- Una conversación se mueve junto con sus subsesiones, y solo mientras ninguna esté trabajando.
- Si tu proyecto es una carpeta dentro de un repositorio, Git debe seguir esa carpeta antes de que puedas crear un worktree.
- **Worktree para consultar** en [Archivos](files.md#browse-workspace) solo cambia lo que lees, no dónde trabaja una conversación.

## Eliminar un worktree {#remove-worktree}

1. En el selector de worktree, elige **Eliminar worktree** en su fila.
2. Deja **Forzar eliminación (descartar cambios locales)** sin marcar, salvo que aceptes perderlos.
3. Confirma.

La carpeta se borra, incluidos los archivos que Git ignora, como `.env`, y no se puede deshacer. Sus conversaciones vuelven a **Espacio de trabajo**.

La eliminación se rechaza mientras el worktree tenga cambios sin commit (salvo que la fuerces), tenga una conversación trabajando o un terminal en ejecución, o esté abierto en otra pestaña. Si un programa sigue usando la carpeta, cierra editores, terminales y observadores de archivos, y vuelve a intentarlo. **Copiar saneado** copia el error para compartirlo; léelo antes.

## Cerrar una pestaña de proyecto {#close-stop}

Elige el botón de cerrar de la pestaña, o pulsa Ctrl+W (Cmd+W en macOS). Tus conversaciones siguen en ejecución y tus archivos se quedan. Vuelve a abrir la carpeta para encontrarlos. Para detener un agente, usa **Detener sesión** en su conversación.

El texto y los adjuntos sin enviar vuelven cuando reabres la carpeta en la misma ventana, en los últimos 16 proyectos cerrados.

## Restaurar pestañas remotas {#restore-remote-tabs}

Con **Restaurar el estado anterior** activado, las pestañas de otros servidores vuelven con tus borradores.

- Si un servidor no responde, su pestaña espera. Elige **Reintentar** cuando vuelva.
- Si el emparejamiento ha caducado, pega un enlace reciente en **Nuevo enlace de emparejamiento** y elige **Conectar**.
- **Servidor no encontrado** significa que el servidor guardado ya no está.

Antes de volver a enviar algo, revisa la conversación: puede que llegara la primera vez.

## Pestañas temporales {#temporary-workspaces}

Elige **Pestaña temporal** para trabajar en una carpeta vacía que crea CodeNomad, sin Git. Al cerrarla, elige:

| Opción | Qué pasa |
| --- | --- |
| **Conservar** | La carpeta y las conversaciones se quedan, y el proyecto pasa a **Pestañas recientes**. |
| **Descartar** | Sus conversaciones, archivos y borradores se eliminan. No se puede deshacer. |
| **Cancelar** | La pestaña sigue abierta. |

Una pestaña temporal que nunca usaste se descarta sin preguntar. **Conservar como proyecto**, en el menú de la pestaña, la conserva en cualquier momento. **Descartar** se rechaza mientras una conversación esté trabajando o la carpeta esté abierta en otro sitio.

## Inicializar Git o trabajar sin él {#initialize-git}

Sin Git, o en una carpeta que no es un repositorio, puedes seguir hablando con los agentes y leer y editar archivos. Los worktrees, los cambios y los commits necesitan las dos cosas: consulta [Inicializar Git](files.md#initialize-git).
