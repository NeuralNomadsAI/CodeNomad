# Qué es CodeNomad

CodeNomad es una aplicación para usar agentes de programación: los ves todos, de todos los proyectos, en tu equipo o desde el teléfono. [OpenCode](https://opencode.ai/v2/docs/) ejecuta los agentes y CodeNomad te da el lugar para trabajar con ellos.

## CodeNomad y OpenCode {#codenomad-and-opencode}

| | Qué hace |
| --- | --- |
| **OpenCode** | Ejecuta los agentes: habla con el modelo, lee y cambia archivos, ejecuta comandos y guarda las conversaciones y los inicios de sesión de los proveedores. |
| **Servidor CodeNomad** | Conecta la aplicación con OpenCode. También ejecuta las Misiones, permite el acceso desde tu teléfono y enlaza tus aplicaciones de chat. La aplicación de escritorio lo incluye. |
| **Aplicación CodeNomad** | Lo que ves, en el escritorio, en un navegador o en un teléfono. |

Como OpenCode guarda las conversaciones, encuentras las mismas en CodeNomad y en tu terminal. Los archivos de tus proyectos se quedan en el equipo que ejecuta el servidor CodeNomad. El proveedor de modelos que elijas recibe lo que el agente le envía, igual que con OpenCode solo. Una aplicación de chat o un proveedor de voz que conectes recibe lo que pasa por él.

## Cuatro palabras que conviene conocer {#four-words}

{{concept-map}}

### Proyecto {#project}

Una carpeta que has abierto en una pestaña de CodeNomad. Puedes tener varias abiertas, incluso de otros equipos. Consulta [Proyectos](projects.md).

### Conversación {#conversation}

Donde pides algo a un agente y sigues su trabajo. Tiene su propio agente, modelo y borrador, y trabaja en una carpeta. La aplicación también la llama sesión. Cuando el agente pasa parte del trabajo a otro agente, este recibe una subsesión, que aparece bajo la conversación. Consulta [Conversaciones](conversations.md).

### Worktree {#worktree}

Una segunda copia de los archivos de un repositorio Git, en su propia carpeta y en su propia rama. Da uno a cada conversación y dos agentes podrán cambiar el mismo proyecto sin estorbarse. Después revisas y fusionas como siempre. Consulta [Da a cada conversación su propio worktree](projects.md#select-create-worktree).

### Misión {#mission}

Un objetivo que necesita más de un agente. Un coordinador lo divide en tareas, las reparte e informa del resultado. Una Misión puede empezar ahora, según un horario o cuando algo cambia. Consulta [Misiones](missions.md).

## ¿Cuál necesito? {#choose}

| Quieres | Usa |
| --- | --- |
| Hacer una pregunta o cambiar una cosa | Una conversación |
| Hacer dos tareas a la vez en el mismo repositorio | Dos conversaciones, cada una en su worktree |
| Encargar un objetivo y volver a por el resultado | Una Misión |
| Que te avisen solo cuando haga falta | [Directo](direct.md), o [tu teléfono](remote-control.md) |

¿Listo? [Consigue tu primera respuesta](index.md#read-this-first).
