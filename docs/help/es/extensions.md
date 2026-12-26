# Extensiones de panel

Una extensión añade una pestaña al panel derecho de CodeNomad, mientras que una [integración](integrations.md) da herramientas nuevas a los agentes de OpenCode.

## Encontrar una extensión {#browse}

Abre **Personalizar panel derecho**, despliega **Extensiones** y usa **Buscar extensiones**. La lista contiene tus extensiones instaladas y el [catálogo en línea](https://github.com/NeuralNomadsAI/CodeNomad-Panels).

## Instalar una {#install}

1. Elige **Instalar…** en una entrada del catálogo, o **Instalar desde ZIP…** para un paquete que hayas conseguido en otro sitio.
2. Comprueba el autor, el repositorio y los permisos.
3. Marca **Confío en este paquete y en su autor** y pulsa **Instalar**.

Una extensión nueva se activa para todos los proyectos.

Una extensión ejecuta código de otra persona, y ni su presencia en la lista ni el nombre del autor demuestran quién lo escribió. Cuando puedas, compara su SHA-256 con uno publicado por una fuente en la que confíes.

## Escritorio y web {#rune}

Las extensiones funcionan en la aplicación de escritorio y en el cliente web. En la aplicación de escritorio, **Separar en ventana flotante** saca una del panel derecho y **Volver a acoplar al panel** la devuelve.

## Activar o desactivar una {#activate-scope}

Usa la casilla de la extensión en **Personalizar panel derecho**. Se aplica a todos los proyectos del servidor al que estás conectado, no solo a tu dispositivo. **Restablecer** recupera la disposición y deja las extensiones como están.

## Actualizar o quitar {#replace-remove}

- **Cambiar versión…**, o un ZIP con el mismo ID, sustituye la extensión tras una nueva revisión. Sus ajustes se conservan.
- **Eliminar…** y después **Confirmar eliminación** borran la extensión con sus ajustes y sus notas.

Un panel que viene con una integración o un plugin de OpenCode se actualiza automáticamente cuando la versión más nueva tiene el mismo autor y repositorio y no pide permisos nuevos. Si una extensión se comporta de forma inesperada, desactívala primero.

## Qué puede hacer una extensión {#permissions-sandbox}

Una extensión se ejecuta en un entorno aislado sin acceso directo a tus archivos, tu red, tus credenciales ni OpenCode. Solo recibe lo que muestra la revisión, todo a la vez mientras está activada. Los agentes y las skills que añade son otra cosa: van a la configuración global de OpenCode y trabajan fuera del entorno aislado, también en las aplicaciones de OpenCode.

El aislamiento no es una garantía: una extensión hostil puede igualmente alterar la aplicación, así que nunca le des secretos. Una que pueda leer los prompts de imágenes podría transmitirlos.

Añadir texto al cuadro de mensaje nunca lo envía.

### Issues, pull requests y notas {#work-items}

- Las issues y pull requests vienen del remoto `upstream` del proyecto, o si no de `origin`, leídas con tu `gh`, `glab` o `tea` con sesión iniciada. Los repositorios públicos de github.com, gitlab.com, codeberg.org y gitea.com se pueden leer sin ellos. CodeNomad no guarda ningún token.
- Cuando una extensión pide un worktree, CodeNomad te pregunta primero y después mueve allí la conversación y sus subagentes. Una rama `pr-N` no tiene upstream: haz push con tu comando Git habitual.
- Las notas se guardan en el servidor, por proyecto, y necesitan Git. Los clones y worktrees del mismo repositorio las comparten.

## Crear imágenes con la extensión Design {#design}

**Design** es una extensión para crear imágenes con un agente y revisarlas una al lado de otra.

1. [Conecta un proveedor](providers.md#images) que ofrezca un modelo de imagen.
2. [Instala **Design**](#install), abre su pestaña y elige **Abrir la conversación Design**.
3. Describe lo que necesitas y envíalo. El agente hace algunas preguntas, dice cuántas imágenes va a hacer, y después las crea y las revisa.

Las imágenes se guardan en `.codenomad/design/` dentro de la carpeta del proyecto. CodeNomad las excluye de Git; para hacer commit de una, usa `git add -f`.

Deshacer un turno o sobrescribir una imagen puede hacer que pierdas archivos: copia en otro sitio los que quieras conservar.

### Conversación Design {#design-conversation}

Cada carpeta de proyecto o worktree tiene la suya. Abrirla no envía nada. **Nueva conversación Design** empieza de cero con una mesa de luz vacía. Usa un modelo que acepte imágenes, para que el agente pueda ver lo que ha creado.

### Mesa de luz {#design-light-table}

La **Mesa de luz** muestra las imágenes de la conversación visible, las más recientes primero. Selecciona una para verla más grande y en tamaños pequeños, o usa **Comparar** para ver dos una al lado de otra.

**Empezar desde**, **Refinar**, **Variantes**, **Guardar en el proyecto…** y las demás acciones solo escriben una petición en el cuadro de mensaje. No se genera nada hasta que la envíes. **Imágenes por turno** va de 1 a 4; el valor predeterminado es 3.

### Usarlo sin CodeNomad {#design-without-codenomad}

Mientras Design está activada, su agente y sus skills son archivos normales en la configuración global de OpenCode, así que el terminal y la aplicación de escritorio de OpenCode también los tienen, incluso con CodeNomad cerrado. Desactiva Design para quitarlos. CodeNomad conserva un archivo que hayas editado y deja de actualizarlo, y tu propio agente `design` o tus skills `design-*` tienen prioridad.

En un equipo sin CodeNomad, copia la [carpeta de contenido de Design](https://github.com/NeuralNomadsAI/CodeNomad-Panels/tree/main/design/opencode), con su `NOTICE.md` y su licencia, a la carpeta `.opencode/` de un proyecto o a `~/.config/opencode/`, y elige el agente **design**.

El agente y las skills adaptan [Open Design](https://github.com/nexu-io/open-design) (Apache-2.0) y [taste-skill](https://github.com/Leonxlnx/taste-skill) (MIT). La extensión reutiliza código de la extensión MCP Assets (MIT).
