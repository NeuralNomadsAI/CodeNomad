# Archivos y Git

Lee y edita los archivos de tu proyecto, revisa lo que cambiaron los agentes y haz commit. Abre **Archivos** en el panel derecho: **Espacio de trabajo** muestra los archivos, **Cambios** lo que aún no tiene commit y **Commits** el historial.

## Explorar archivos {#browse-workspace}

1. Elige **Espacio de trabajo** y abre carpetas.
2. Pulsa el botón del ojo de un archivo para leerlo junto a la conversación. Púlsalo de nuevo para cerrarlo.

Para leer otro worktree, selecciónalo en **Worktree para consultar**. La conversación se queda donde está.

Los archivos y las carpetas tienen acciones como **Copiar ruta**. En la aplicación de escritorio, si el proyecto está en este equipo, también puedes abrirlos con tu sistema.

Un archivo de un proyecto que está en otro equipo tiene **Abrir una copia**, o **Descargar una copia** en un navegador. La aplicación de escritorio la guarda en **Descargas/CodeNomad**, el teléfono abre su menú de compartir y los cambios en la copia no afectan al original.

### Detalles de la lista de archivos {#file-list-details}

- Los cambios hechos en disco aparecen solos en las carpetas abiertas, como mucho cada cinco segundos. **Actualizar** comprueba al momento.
- Los archivos ignorados por Git se muestran. Para ocultarlos, activa **Configuración → Avanzado → Respetar archivos .gitignore**.

## Buscar texto en los archivos {#search-file-contents}

En **Espacio de trabajo**, escribe en **Buscar en archivos…** y pulsa Intro. Elige un resultado para abrir el archivo en esa línea. **Volver a archivos** conserva los resultados, que **Mostrar resultados** recupera.

La búsqueda admite una línea de texto exacto, de hasta 512 bytes, con **Coincidir mayúsculas y minúsculas** si quieres. Devuelve hasta 100 líneas coincidentes y te avisa cuando los resultados están recortados.

## Editar y guardar {#edit-save}

1. Abre un archivo de texto. En Markdown, HTML o Mermaid (`.mmd`), elige **Mostrar fuente**.
2. Edita y elige **Guardar**, o pulsa Ctrl+S (Cmd+S en macOS). Consulta [atajos](shortcuts.md) para cambiarlo.

Si mientras tanto el archivo cambió en disco, CodeNomad pregunta antes de sobrescribirlo. Elige **Cancelar** para conservar tu borrador y dejar el archivo como está. Guardar no prepara cambios ni hace commit.

### Detalles sobre los borradores {#file-drafts}

- En la aplicación de escritorio, **Ventana flotante** te permite leer o editar mientras chateas. **Acoplar en la conversación** devuelve el archivo.
- Con **Restaurar el estado anterior** activado, los borradores sin guardar vuelven tras un reinicio, hasta 32 archivos y 256 KiB en total.
- Si no se puede conservar un borrador al cerrar una ventana, una ventana aparte te permite guardarlo con **Copiar**.
- **Actualizar** pregunta antes de descartar un borrador.

## Vista previa de otros archivos y diffs {#preview-limits}

| Archivo | Qué ves |
| --- | --- |
| Markdown | Una página con formato. Puedes [elegir dónde abrir los enlaces](browser-sidecars.md#links) como en una conversación. |
| HTML | En el escritorio y en un navegador, una página mostrada sin conexión: no carga ningún otro archivo y sus enlaces no salen de ella. |
| Mermaid | Un diagrama, con los [mismos límites que en las respuestas](conversations.md#mermaid). |
| Imagen | **+** y **-** hacen zoom, arrastra para moverla y **Ajustar a la ventana** la restablece. |
| Vídeo | Abre el archivo desde una respuesta o desde la lista de archivos. Pulsa **Reproducir**, arrastra el cursor o silencia el sonido. Los formatos compatibles dependen del dispositivo. |
| Otro archivo binario | Sin vista previa. |

Los vídeos se cargan durante la reproducción, incluso desde otro equipo. Si se corta la conexión y el vídeo no ha cambiado, se vuelve a abrir en pausa en el mismo punto. El límite para las demás vistas previas es de 5 MiB.

Si falla la reproducción, elige **Actualizar** o, para un archivo local, **Abrir con la aplicación predeterminada**. La aplicación de Linux usa GStreamer. Para reproducir MP4 con H.264 y AAC en Ubuntu, instala `gstreamer1.0-plugins-base`, `gstreamer1.0-plugins-good` y `gstreamer1.0-libav`.

## Revisar y hacer commit de los cambios {#stage-commit}

**Cambios** y **Commits** necesitan una conversación abierta.

1. Elige **Cambios** y pulsa el botón del ojo de un archivo para leer su diff.
2. Elige **Preparar archivo** para incluirlo en el próximo commit, o arrástralo a **Cambios preparados**. **Quitar del área preparada** lo saca sin perder tu edición.
3. Escribe un mensaje arriba de **Cambios preparados** y elige **Commit**. Solo se incluye el contenido preparado.

Para desechar un cambio, abre el menú del archivo y elige **Descartar cambios**. No se puede deshacer, y un archivo nuevo se elimina. Descartar un archivo preparado descarta también sus otras ediciones; la confirmación lo indica.

Revisa los archivos preparados antes de hacer commit, sobre todo mientras hay agentes trabajando.

### Detalles y límites {#commit-details}

- Selecciona varios archivos con Ctrl o Mayús y clic (Cmd en macOS) para prepararlos juntos.
- **Reemplazar** modifica (amend) el último commit de la rama que aparece a su lado. Se salta los hooks de Git y necesita una rama, no un HEAD separado.
- Una lista larga muestra 200 archivos y después **Mostrar 200 más**. Las acciones en bloque solo incluyen los archivos visibles.
- Cada worktree conserva su propio mensaje de commit.
- Si tu proyecto es una carpeta dentro de un repositorio, **Commit** se rechaza mientras haya preparados archivos de fuera de ella. Abre el repositorio completo para hacer commit de ellos.

## Leer el historial de commits {#commit-history}

Elige **Commits**, selecciona un commit y pulsa el botón del ojo de uno de sus archivos. Cada archivo se compara con el primer padre del commit. No se cambia de rama ni de versión.

**Filtrar commits cargados…** busca solo en los commits ya listados. **Cargar commits anteriores** añade más y **Actualizar** muestra los nuevos.

## Espacios en blanco y finales de línea {#whitespace-line-endings}

**Configuración → Avanzado → Ocultar cambios solo de espacios** está activado. **Cambios** omite entonces los archivos no preparados que solo difieren en espacios o finales de línea, y los diffs ignoran la sangría y los espacios finales. Desactívalo para verlos. Los archivos preparados, nuevos, eliminados, renombrados y binarios siempre aparecen, y los commits usan siempre el contenido real.

Los diffs nunca resaltan los finales de línea ni la marca de orden de bytes. Cuando no ha cambiado nada más, una nota lo indica.

## Inicializar Git {#initialize-git}

En una carpeta que no es un repositorio, abre **Cambios** o **Commits** y elige **Inicializar Git**. Se ejecuta al momento, en la carpeta que abriste, y no crea ningún commit inicial.

Necesita [Git instalado](install.md#requirements) en el equipo que tiene tu proyecto.
