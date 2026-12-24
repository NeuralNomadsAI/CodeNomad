# Extensiones de panel

## Explorar extensiones instaladas y en línea {#browse}

1. Abre **Personalizar panel derecho** en la barra de pestañas del panel derecho.
2. Expande **Extensiones** debajo del separador.
3. Usa **Buscar extensiones** para buscar en la lista única de complementos instalados y del catálogo oficial en línea. Pasa el puntero o enfoca una entrada para ver sus metadatos.

Explorar metadatos del catálogo no descarga ni ejecuta el código del panel del autor. El catálogo se mantiene en [CodeNomad Panels](https://github.com/NeuralNomadsAI/CodeNomad-Panels); la inclusión y los nombres de autor declarados no son firmas ni pruebas de confianza.

## Revisar e instalar {#install}

1. Elige **Instalar…** en una entrada del catálogo o **Instalar desde ZIP…** para un paquete obtenido por separado.
2. Revisa el ID del paquete, autor, repositorio, versión, API/permisos y resumen SHA-256. Expande los detalles técnicos cuando lo necesites.
3. Verifica al editor y, cuando sea posible, compara el resumen por un canal de confianza.
4. Solo si confías en el código, selecciona **Confío en este paquete y en su autor** y después **Instalar**.

La inspección descarga/revalida el paquete seleccionado; no ejecuta el código del autor. Un resumen identifica bytes exactos, no la identidad del autor. Los paquetes del catálogo proceden del recurso exacto declarado de una versión de GitHub, no de una URL arbitraria. Los paquetes manuales son archivos ZIP con `manifest.json`, un módulo de entrada (`init.js`, `init.ts`, `init.jsx` o `init.tsx`) y los módulos `.js`/`.ts`/`.jsx`/`.tsx`/`.json` complementarios; los paquetes inválidos o no compatibles se rechazan.

La instalación activa la pestaña sin reiniciar OpenCode.

## Paquetes de extensiones {#rune}

Instala y ejecuta paquetes de extensiones, incluida **Design**, desde el catálogo en línea o un ZIP de confianza en **Personalizar panel derecho**, tanto en el navegador como en una aplicación nativa.

## Activar y comprender el ámbito {#activate-scope}

1. Busca la fila del complemento encima de **Extensiones** en **Personalizar panel derecho**. Los complementos instalados y desactivados siguen ahí.
2. Marca su casilla para activarlo. Desmarca esa misma casilla para desactivarlo.

La activación abarca todos los proyectos de la configuración, no una carpeta. En una conexión remota afecta al almacén de extensiones instaladas del servidor, no solo al dispositivo desde el que miras.

Los paquetes de extensiones y su activación se guardan en `panel-scripts.json`, en el directorio de datos del servidor conectado. Los clientes que comparten ese directorio comparten la activación de extensiones. Consulta [Ventanas y datos de escritorio](desktop.md#data-profiles).

En la personalización, **Restablecer** restaura el diseño integrado y conserva la instalación y la activación de las extensiones.

## Reemplazar o eliminar {#replace-remove}

1. Usa **Cambiar versión…** o inspecciona otro ZIP con el mismo ID para reemplazar un paquete instalado.
2. Revisa la nueva huella y los permisos, confirma la confianza e instala el paquete modificado.
3. El reemplazo conserva el estado de activación y los ajustes del panel.
4. Para desinstalar, usa **Eliminar…** y **Confirmar eliminación** tras revisar el objetivo.

Reinstalar bytes idénticos deja intacto el registro, incluida la activación. Un panel distribuido con una integración activa de OpenCode sigue sus actualizaciones si la versión es más nueva, procede de la misma integración, autor y repositorio y no pide permisos nuevos; mantiene la activación y los ajustes. Al quitarlo se borran el paquete, la activación y los ajustes. Si el código no es deseado, desactívalo primero y reinstala solo un paquete verificado y de confianza.

## Contexto, consentimiento de recursos y límites del aislamiento {#permissions-sandbox}

Los paquetes de extensiones usan `apiVersion: 1` y declaran `session.context`. La revisión enumera cada permiso adicional solicitado. Al activar se conceden juntos los permisos declarados; un reemplazo manual exige otra revisión. **Design** usa la API 1 con permisos adicionales de imágenes, editor, agente y ajustes del panel.

| Contrato | Qué permite la activación |
| --- | --- |
| `session.context` | Identificador de la sesión actual, si existe, idioma de la interfaz y aspecto. |
| `session.images.read` | Leer las imágenes devueltas por la herramienta read en la conversación mostrada, con el estado de generación y el linaje cuando puedan verificarse. |
| `session.images.prompts` (requiere `session.images.read`) | Leer el prompt y el modelo de cada imagen generada en la conversación Design del proyecto. |
| `composer.prefill` | Añadir texto al editor de mensajes de la conversación mostrada. Nunca envía un mensaje. |
| `images.conversation` | Abrir o iniciar la conversación Design de este proyecto. |
| `opencode.agents` | Añade a OpenCode los agentes y habilidades que incluye esta extensión, como el agente Design y sus habilidades de imagen, mientras esté activada. |
| `panel.preferences` | Recordar los ajustes propios de este panel. |
| `panel.clipboard` | Copiar texto al portapapeles cuando activas una acción del panel. |
| `panel.links` | Abrir enlaces externos, archivos del espacio de trabajo, vistas previas web o SideCars configurados desde el panel. |
| `panel.notes` | Guardar una nota por conversación de este proyecto, listarlas, eliminarlas y abrir sus conversaciones. Quitar la extensión borra las notas. |
| `repository.workItems.read` | Leer el nombre del repositorio de este proyecto y sus issues y pull requests en GitHub, GitLab o Gitea/Forgejo (mediante tu gh, glab o tea con sesión iniciada, o de forma anónima en repositorios públicos) y abrirlos en tu navegador. |
| `repository.worktrees.read` (requiere `repository.workItems.read`) | Ver qué issues y pull requests tienen una rama local creada por CodeNomad y si un worktree la usa. |
| `repository.worktrees.write` (requiere `repository.worktrees.read`) | Pedir crear una rama y un worktree para una issue o pull request (descargando la pull request del repositorio) y mover allí la conversación mostrada. CodeNomad te lo pregunta cada vez. |
| `integration.viewport` | Mostrar e interactuar con el viewport en vivo de una integración de OpenCode conectada. |
| `plugin.data` | Leer instantáneas de datos publicadas por el complemento de OpenCode de esta extensión para la sesión actual o de forma global. |
| `plugin.actions` | Ejecutar acciones declaradas en el complemento de OpenCode de esta extensión. |

En aplicaciones de escritorio, las extensiones de panel activas pueden sacarse del panel derecho con **Separar en ventana flotante** y devolverse con **Volver a acoplar al panel**; los plugins e integraciones de OpenCode activos que incluyen un panel aparecen en **Extensiones** para la misma revisión explícita.

El acceso a recursos sigue al anfitrión/sesión montado actualmente, no a una sesión elegida por el autor. Cambiar de sesión, desconectar o revocar el consentimiento invalida el acceso anterior.

Una extensión con `session.images.prompts` puede leer los prompts escritos por ti o por el agente para imágenes en una conversación Design, y podría transmitirlos pese al aislamiento, así que concédelo solo a autores a quienes se los confiarías. El texto añadido por `composer.prefill` permanece en el editor de mensajes hasta que lo edites o selecciones **Enviar mensaje**; nunca empieza con un comando, nunca termina con una mención `@` abierta y cita las rutas de imágenes como texto sin formato. El texto prerrellenado permanece en el cuadro de mensaje al pulsar Ctrl+Z (Cmd+Z en macOS).

Los ajustes de panel (hasta 4 KiB por extensión) y `panel.notes` se guardan en el directorio de datos del servidor conectado. Las notas se archivan por proyecto: los worktrees y clones que apuntan al mismo repositorio Git alojado las comparten. Desactivar o reemplazar la extensión conserva los ajustes y las notas; quitarla los borra. Las notas necesitan Git para identificar su proyecto.

Los elementos provienen del remoto `upstream` de la carpeta del proyecto o, si no existe, de `origin`. CodeNomad los lee con la CLI de GitHub, GitLab o Gitea en la que ya iniciaste sesión (`gh`, `glab`, `tea`), o de forma anónima en repositorios públicos, y no guarda ningún token; la extensión solo ve el nombre del repositorio y los elementos. La lectura anónima cubre github.com, gitlab.com, codeberg.org y gitea.com; una forja autoalojada solo se lee mediante su CLI con sesión iniciada en ella. Abrir un elemento pide a CodeNomad que abra su página en la misma forja en tu navegador, como máximo una vez por segundo; la extensión no puede abrir otras direcciones.

Una rama vinculada es una rama que CodeNomad creó para un elemento: `issue-N` desde el commit actual, o `pr-N` en la cabeza de la pull request descargada del mismo remoto, forks incluidos. Git conserva el vínculo con la rama y lo elimina al borrarla; nunca se reutiliza una rama del mismo nombre que CodeNomad no creó. Una extensión solo puede pedirlo: CodeNomad muestra su propio diálogo con el elemento y luego crea la rama y el worktree si hace falta y mueve allí la conversación mostrada y sus conversaciones de subagentes. Una rama `pr-N` no tiene upstream; súbela con tu comando de Git habitual.

El código del autor se ejecuta en un entorno PsychoScript (JavaScript/TypeScript) aislado, no con privilegios ilimitados de la aplicación. Los scripts solo acceden a CodeNomad mediante los métodos expuestos en `@codenomad` según los permisos aprobados del manifiesto, sin acceso directo al sistema de archivos, red, credenciales ni puente de OpenCode. Las extensiones son complementos de interfaz, no [plugins de OpenCode](integrations.md).

El aislamiento no es aislamiento de proceso/CPU ni una promesa de que el código aprobado sea inocuo. Una extensión hostil puede perturbar su renderer. Instala solo autores de confianza, no proporciones secretos y desactiva/elimina un complemento si se comporta inesperadamente.

## Crear imágenes con la extensión Design {#design}

La extensión **Design** es una mesa de luz para las imágenes que creas con el agente Design de CodeNomad en la **conversación Design** de un proyecto. Muestra las imágenes, prepara solicitudes en el cuadro de mensaje y deja cada generación a los mensajes que tú envías.

1. Conecta un proveedor que ofrezca un modelo de imagen. La generación de imágenes está activada salvo que se haya desactivado en **Configuración → Proveedores → Imágenes** ([Generación y almacenamiento de imágenes](providers.md#images)).
2. Abre **Personalizar panel derecho → Extensiones**. Revisa e [instala **Design**](#install).
3. Abre el panel **Design** y elige **Abrir la conversación Design**.

Mientras la extensión está activada, CodeNomad añade a OpenCode su agente Design y sus habilidades de imagen. Siguen en la TUI y en OpenCode Desktop con CodeNomad cerrado; desactiva la extensión para quitarlos. CodeNomad deja como está un archivo que hayas editado y ya no lo actualiza. Tu propio agente `design` y tus propias habilidades `design-*` siempre tienen prioridad; cuando aportas tu propio agente `design`, el panel muestra **Se usa tu propio agente Design.**

### Conversación Design {#design-conversation}

Cada carpeta de proyecto o worktree tiene su propia conversación Design, titulada **Design**. **Abrir la conversación Design** la encuentra, o la crea con el agente Design y el modelo que CodeNomad elige para una conversación nueva con ese agente, y la muestra con el foco en el cuadro de mensaje; abrirla no envía nada. Una conversación Design existente conserva su propio modelo. **Nueva conversación Design** empieza otra con la mesa de luz vacía, y el panel la sugiere cuando una conversación tiene muchas imágenes; **Abrir** muestra después la más reciente. Las conversaciones Design archivadas o eliminadas se omiten.

Describe lo que necesitas y envíalo: el agente hace unas preguntas de encuadre, dice cuántas imágenes va a generar, las genera, vuelve a leer cada una y la critica. Las imágenes se guardan en `.codenomad/design/` de la carpeta del proyecto. CodeNomad añade esa carpeta a las exclusiones locales de Git del repositorio (`.git/info/exclude`) y deja intacto `.gitignore`; si no puede, el panel muestra **Las imágenes de esta ubicación pueden aparecer en Git.** Deshacer un turno quita sus imágenes de la mesa de luz pero conserva sus archivos, y una imagen que el agente sobrescribió no se puede recuperar.

Si el modelo de chat de la conversación no recibe imágenes, el panel avisa de que el agente no puede criticarlas visualmente; las imágenes que vuelve a leer siguen apareciendo en la mesa de luz.

### Mesa de luz {#design-light-table}

La **Mesa de luz** muestra las imágenes que el agente volvió a leer en la conversación mostrada, de la más reciente a la más antigua, agrupadas por respuesta. Al seleccionar una imagen se ve más grande, con vistas previas en **Tamaños pequeños** de 16, 32 y 64 px; **Comparar** pone dos imágenes lado a lado, y **Ver a tamaño completo** abre un visor. En un panel estrecho, ensánchalo para comparar. El linaje (**Creada a partir de**, **Usada para**) y, en la conversación Design, el prompt y el modelo solo aparecen cuando CodeNomad puede verificar qué generación produjo la imagen; si no, la imagen conserva sus píxeles e indica **origen no verificable**. **Generaciones** enumera cada generación de imagen con su estado; sigue su progreso en la conversación. En otra conversación, el panel muestra las imágenes que se volvieron a leer en ella, sin prompts ni solicitudes, y ofrece abrir la conversación Design.

En la conversación Design, **Empezar desde** (una receta como un icono de app o un logotipo), **Refinar**, **Variantes**, **Aplicar dirección**, **Guardar en el proyecto…**, **Pedir al agente que la muestre** y **Reintentar** solo añaden texto editable al cuadro de mensaje: el panel nunca envía un mensaje ni genera una imagen. Las acciones sobre una imagen elegida citan su ruta relativa al proyecto, y solo se pueden citar imágenes del proyecto con un origen verificable. Edita la solicitud y envíala tú. **Guardar en el proyecto…** pide al agente que copie la imagen al destino que escribas después de la solicitud. **Imágenes por turno** (de 1 a 4, 3 por defecto) se incluye en las solicitudes que generan imágenes nuevas y se guarda en los ajustes del panel. En un teléfono, el panel flota y se cierra al añadir una solicitud.

### Usar el agente Design sin CodeNomad {#design-without-codenomad}

El agente Design y sus habilidades son archivos normales de OpenCode. Mientras la extensión está activada, ya están en tu carpeta de configuración global de OpenCode, también para la TUI y otros clientes, con CodeNomad abierto o cerrado. En un equipo sin CodeNomad, copia el contenido de la [carpeta de contenido de Design](https://github.com/NeuralNomadsAI/CodeNomad-Panels/tree/main/design/opencode) en la carpeta `.opencode/` de un proyecto o en tu carpeta de configuración global de OpenCode (`~/.config/opencode/`), junto con `NOTICE.md` y la licencia. Después selecciona el agente **design**; carga sus habilidades por su nombre, y los demás agentes solo las usan cuando las nombras.

El agente Design y sus habilidades adaptan material de [Open Design](https://github.com/nexu-io/open-design) (Apache-2.0) y de [taste-skill](https://github.com/Leonxlnx/taste-skill) (MIT); `NOTICE.md` enumera cada archivo adaptado. La extensión Design reutiliza código de la extensión MCP Assets (MIT).
