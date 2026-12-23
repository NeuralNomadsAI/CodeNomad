# Atajos de teclado

## Descubrir comandos y abrir la ayuda {#discover-commands}

1. Abre **Paleta de comandos** con `Ctrl+Shift+P` en Windows/Linux o `Cmd+Shift+P` en macOS, o usa su botón/opción de menú visible.
2. Escribe parte de un nombre, una palabra clave, varias palabras, una ruta de archivo o un ID de sesión `ses_…` (por ejemplo, `sesion` coincide con `Sesión`). Las coincidencias exactas y por prefijo aparecen primero, una búsqueda vacía muestra solo comandos ordenados por categoría, la disponibilidad depende de la vista activa, las confirmaciones abiertas y las capacidades del servidor, y los comandos con un atajo activo lo muestran junto a la acción cuando el espacio lo permite (incluido el menú de desbordamiento del encabezado):
   - **Comandos y Configuración**: acciones de la aplicación y navegación directa a **Ajustes de notificaciones**, **Ajustes de voz**, **Acceso remoto**, **Proveedores**, **SideCars**, **Registros de OpenCode** y **Acerca de CodeNomad**; una búsqueda no vacía también incluye **Chat**, **Atajos de teclado**, **Misiones**, **Avanzado** y, cuando el servidor lo admite, **Servidores**, **Estadísticas** y **Archivos de configuración** en **Configuración**. Los comandos personalizados están en el menú `/` del compositor.
   - **Sesiones abiertas**: en búsquedas no vacías, sesiones ya cargadas en las pestañas de proyecto abiertas y autorizadas de esta ventana (hasta 100 por búsqueda, sin abrir proyectos cerrados ni consultar historial no cargado).
   - **Archivos**: en búsquedas no vacías, rutas coincidentes de la copia de trabajo seleccionada en **Espacio de trabajo** del proyecto activo (hasta 100 al final de la lista, incluso con el panel **Archivos** oculto o sin sesión activa, excluyendo carpetas y rutas `.git`, que se abren en el lector de **Espacio de trabajo** sin crear una sesión).
3. Ejecuta **Abrir ayuda** para abrir esta guía en el idioma actual de la interfaz en un contexto de navegador externo. **Ayuda → Ayuda de CodeNomad** nativo abre la misma guía. **Apoyar a CodeNomad** (**Ayuda → Apoyar a CodeNomad** nativo) abre del mismo modo la página [Apoyar a CodeNomad](sponsor.md).

La ayuda deja intactos la vista de la aplicación y el borrador. Que un comando se pueda descubrir no significa que tenga un atajo personalizable: el gestor de atajos cubre 69 acciones configurables principales en todos los clientes más 7 acciones locales de escritorio (selección de carpeta, carpeta del proyecto, terminal y editores), 76 en total, no todas las acciones de la paleta o del menú. Incluye comandos de la paleta como **Compactar sesión**, **Eliminar herramientas y razonamientos de la sesión**, **Deshacer último mensaje**, **Rehacer último mensaje**, **Abrir ayuda**, **Apoyar a CodeNomad** y **Acerca de CodeNomad**, que empiezan con **Sin atajo**.

## Grabar, desactivar y restablecer {#customize}

1. Abre **Configuración → Atajos de teclado** y usa **Filtrar atajos** para buscar la acción o una combinación de teclas.
2. Elige **Editar** y pulsa la combinación deseada en **Pulsa una combinación de teclas**. Grabar guarda esa asignación.
3. Usa **Borrar atajo** (×) para retirar la asignación del renderer de esa acción, **Restablecer** para recuperar su valor predeterminado o **Restablecer todos** para todas las asignaciones del renderer.
4. Resuelve las advertencias de todas las filas en conflicto; los conflictos se notifican, no se desactivan silenciosamente.

Las asignaciones se guardan en la configuración de interfaz de CodeNomad y afectan a los clientes que la comparten. No editan las asignaciones CLI/TUI de OpenCode ni los aceleradores del menú nativo. En Windows y Linux, los menús de la aplicación dentro de la ventana muestran los atajos activos junto a las acciones correspondientes cuando hay espacio. La grabación suprime los atajos del renderer, pero no puede suprimir el sistema operativo ni el menú nativo. **Cancelar**, perder el foco, cerrar la sección o salir de la ventana termina la grabación. Se ignoran los modificadores solos y la composición IME; Tab/Shift+Tab sin modificadores adicionales mueve el foco, y `F6`/`Shift+F6` solos están reservados para cambiar el foco entre regiones de la interfaz y paneles flotantes.

## Valores predeterminados del renderer {#renderer-defaults}

`Mod` significa `Ctrl` en Windows/Linux y `Cmd` en macOS. Son valores predeterminados, no garantías de que el sistema operativo/anfitrión nativo entregue la tecla. El ámbito importa: la misma tecla puede ejecutar una acción distinta en una pestaña vacía, el editor o la búsqueda.

| Acción | Valor predeterminado |
| --- | --- |
| Abrir paleta de comandos | `Mod+Shift+P` |
| **Nueva pestaña** (pestaña de proyecto) / **Buscar una carpeta** (pestaña vacía y lista) | `Mod+N` |
| Cerrar pestaña de la aplicación | `Mod+W` |
| Pestaña anterior / siguiente de la aplicación | `Mod+[` / `Mod+]` |
| Pestaña 1–9 de la aplicación | `Mod+1` a `Mod+9` |
| Renombrar pestaña (contexto de pestaña) | `F2` |
| Nueva sesión | `Ctrl+Alt+N` (aplicación de escritorio de Windows); `Mod+Shift+N` (navegador y demás versiones de escritorio) |
| Cerrar sesión | `Mod+Shift+W` |
| Sesión anterior / siguiente | `Mod+Shift+[` / `Mod+Shift+]` |
| Pestaña de sesión 1–9 | `Mod+Shift+1` a `Mod+Shift+9` |
| OpenCode | `Mod+Shift+L` |
| Buscar en el historial de sesión | `Mod+F` |
| **Mensaje de usuario anterior** / **Siguiente mensaje de usuario**, también en **Más acciones** del cuadro de entrada | `Alt+ArrowUp` / `Alt+ArrowDown` (Windows, Linux) o `Mod+Alt+ArrowUp` / `Mod+Alt+ArrowDown` (macOS) |
| Resultado de búsqueda siguiente / anterior (búsqueda enfocada) | `Enter` / `Shift+Enter` |
| Enfocar entrada / Borrar entrada | `Mod+P` / `Mod+K` |
| Abrir selector de modelo / agente | `Mod+Shift+M` / `Mod+Shift+A` |
| Seleccionar variante del modelo | `Mod+Shift+T` |
| Dictar (tocar para empezar o parar, mantener para hablar) | `Mod+Shift+D` |
| Pasar herramientas bloqueantes a segundo plano (editor) | `Mod+B` |
| Enviar entrada | `Enter` |
| Enviar con comportamiento de seguimiento alternativo | `Alt+Enter` (Windows, Linux) o `Mod+Shift+Enter` |
| Insertar nueva línea | `Shift+Enter` o `Mod+Enter` |
| Entrada anterior / siguiente (editor) | `ArrowUp` / `ArrowDown` |
| Quitar foco de la entrada / Salir del modo shell | `Escape`, según el contexto del editor |
| Detener sesión | Pulsa `Escape` dos veces; la primera muestra una confirmación |
| Enviar pregunta aparte (ventana `/btw`) | `Mod+Enter` |
| Guardar archivo (editor del espacio de trabajo) | `Mod+S` |

En una configuración con envío mediante Enter desactivado, **Enviar entrada** usa por defecto `Mod+Enter` e **Insertar nueva línea**, `Enter` o `Shift+Enter`. Una asignación explícita de atajo reemplaza ese valor. Usa el gestor para ver la asignación efectiva. En macOS, `Option+Return` sigue siendo un salto de línea, por lo que solo `Cmd+Shift+Return` envía con el comportamiento alternativo; el menú **Más acciones** del editor ofrece la misma elección (**Poner mensaje en cola** o **Intervenir ahora**) mientras una sesión trabaja. Las acciones de **Más acciones** con un atajo activo lo muestran junto a la acción cuando el espacio lo permite. **Borrar entrada** ejecuta la propia acción de borrado del editor, incluso en el primer borrador de una conversación nueva. Sesión anterior/siguiente recorre la lista de sesiones; no es el historial tipo navegador **Atrás**/**Adelante** de la barra lateral, que no tiene atajo.

## Teclas nativas e interceptación de la plataforma {#native-keys}

Las teclas nativas son fijas y siguen activas aunque cambies o desactives los atajos de la interfaz. En la aplicación de escritorio de Windows, **Nueva ventana** usa `Ctrl+Shift+N`, por lo que **Nueva sesión** usa `Ctrl+Alt+N` por defecto. En el navegador en Windows, **Nueva sesión** usa `Ctrl+Shift+N` por defecto. `Mod+W` sigue asignado a **Cerrar pestaña de aplicación**, mientras que **Cerrar ventana** usa `Ctrl+Alt+W` en Linux y `Cmd+Option+W` en macOS. `F6` y `Shift+F6` sin otras teclas quedan reservados para mover el foco entre regiones.

| Acción nativa | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Nueva ventana | `Ctrl+Shift+N` | `Ctrl+Alt+N` | `Cmd+Option+N` |
| Cerrar ventana | Menú / cierre de ventana | `Ctrl+Alt+W` | `Cmd+Option+W` |
| Minimizar | Control de ventana | Control de ventana | `Cmd+M` |
| **Actualizar** / **Forzar actualización** (Windows); **Recargar** / **Forzar recarga** (Linux, macOS) | `Ctrl+R` / `Ctrl+Shift+R` | `Ctrl+R` / `Ctrl+Shift+R` | `Cmd+R` / `Cmd+Shift+R` |
| Tamaño real / Zoom | `Ctrl+0` / `Ctrl++` / `Ctrl+-` | `Ctrl+0` / `Ctrl++` / `Ctrl+-` | `Cmd+0` / `Cmd++` / `Cmd+-` |
| Pantalla completa | `F11` | `F11` | `Ctrl+Cmd+F` |
| Herramientas de desarrollo | `Ctrl+Alt+I` | `Ctrl+Alt+I` | — |

En una pestaña normal del navegador web, los atajos reservados del navegador (`Mod+N`, `Mod+W`, `Mod+Shift+N`, `Mod+Shift+W`, `Mod+1`–`9`, `F5`, `F12` y `Mod+V`) siguen perteneciendo al navegador salvo que los reasignes en **Configuración → Atajos de teclado** o uses una ventana de aplicación instalada; dentro del editor web, las teclas imprimibles sin modificadores o solo con Alt permanecen en la edición de texto. Si una asignación nunca llega a CodeNomad, elige otra combinación en lugar de desactivar seguridad o cambiar teclas de todo el sistema operativo.

## Distribuciones de teclado y entrada de texto {#layouts-ime}

En Windows, el gestor muestra la distribución activa. Los atajos con dígitos o corchetes indican la tecla que debes pulsar, como `Ctrl+&` para la primera pestaña de proyecto en un teclado AZERTY francés.

Al hacer clic en otra pestaña de proyecto con una conversación abierta, usa las flechas para desplazarte o empieza a escribir en el borrador. En la lista de sesiones, una letra lleva a una sesión por su inicial. Usa `Mod+P` para volver a la entrada.

Los atajos de la fila de dígitos y los corchetes usan las posiciones físicas de las teclas para grabar, ejecutar y comprobar conflictos, incluidas las distribuciones AZERTY/QWERTZ. Las demás teclas usan sus valores lógicos. Graba con el teclado que quieras usar y comprueba después el resultado mostrado.

Durante la composición IME, la entrada de texto tiene prioridad. El historial de entradas y las acciones de Escape también dependen del foco, el estado del selector/shell y la operación actual; no supongas que cada ArrowUp o Escape es una acción global incondicional. En el escritorio, enviar mueve el foco a la conversación para que las flechas, las teclas de página y Espacio la desplacen; escribir un carácter vuelve al editor con ese carácter, y **Enfocar entrada** vuelve a él antes de usar el historial de entradas.

[Nueva pestaña](projects.md#new-instance-launcher).
