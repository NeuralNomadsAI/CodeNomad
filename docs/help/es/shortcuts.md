# Atajos de teclado

`Mod` significa `Ctrl` en Windows y Linux, y `Cmd` en macOS. Estos son los predeterminados: puedes [cambiarlos](#customize).

## Atajos del día a día {#renderer-defaults}

| Para | Pulsa |
| --- | --- |
| Encontrar cualquier acción (paleta de comandos) | `Mod+Shift+P` |
| Empezar una conversación | `Ctrl+Alt+N` en la aplicación de Windows, `Mod+Shift+N` en el resto |
| Abrir una [pestaña nueva](projects.md#new-instance-launcher) | `Mod+N` |
| Conversación anterior o siguiente | `Mod+Shift+[` o `Mod+Shift+]` |
| Pestaña de proyecto anterior o siguiente | `Mod+[` o `Mod+]` |
| Enviar el mensaje | `Enter` |
| Empezar una línea nueva | `Shift+Enter` o `Mod+Enter` |
| Detener el agente | `Escape` dos veces, en menos de un segundo |
| Buscar en el historial de la conversación | `Mod+F` |
| Ir al campo de mensaje | `Mod+P` |
| Elegir el modelo | `Mod+Shift+M` |
| Dictar | `Mod+Shift+D`: pulsa para empezar y parar, o mantén pulsado mientras hablas |
| Cerrar la vista de la conversación (no se borra nada) | `Mod+Shift+W` |
| [Cerrar la pestaña de proyecto](projects.md#close-stop) | `Mod+W` |

### Otros atajos predeterminados {#more-shortcuts}

| Para | Pulsa |
| --- | --- |
| Pestaña de proyecto 1 a 9 | `Mod+1` a `Mod+9` |
| Conversación 1 a 9 de la lista | `Mod+Shift+1` a `Mod+Shift+9` |
| Renombrar la pestaña de proyecto con el foco | `F2` |
| Tu mensaje anterior o siguiente | `Alt+ArrowUp` o `Alt+ArrowDown`; `Mod+Alt+ArrowUp` o `Mod+Alt+ArrowDown` en macOS |
| Resultado de búsqueda anterior o siguiente | `Shift+Enter` o `Enter` |
| Elegir el agente o la variante del modelo | `Mod+Shift+A` o `Mod+Shift+T` |
| Abrir la configuración de OpenCode | `Mod+Shift+L` |
| Prompt anterior o siguiente, en el campo de mensaje | `ArrowUp` o `ArrowDown` |
| Borrar el mensaje que estás escribiendo | `Mod+K` |
| Salir del campo de mensaje o del modo shell | `Escape` |
| Enviar [del otro modo](conversations.md#follow-ups) (en cola o intervención) | `Alt+Enter` o `Mod+Shift+Enter`; solo `Cmd+Shift+Enter` en macOS |
| Pasar a segundo plano las herramientas que bloquean | `Mod+B` |
| Enviar una pregunta al margen (`/btw`) | `Mod+Enter` |
| Guardar el archivo abierto | `Mod+S` |

Si tu configuración pone `promptSubmitOnEnter` en `false`, `Mod+Enter` envía y `Enter` empieza una línea nueva.

## Encontrar cualquier acción {#discover-commands}

Abre la paleta de comandos y escribe parte de un nombre. Encuentra acciones, secciones de configuración, conversaciones ya cargadas en tus proyectos abiertos y archivos del proyecto actual. Los comandos que hayas definido están en el menú `/` del campo de mensaje.

**Abrir ayuda**, también en **Ayuda → Ayuda de CodeNomad**, abre esta guía en tu navegador.

## Grabar, desactivar y restablecer {#customize}

1. Abre **Configuración → Atajos de teclado** y busca la acción con **Filtrar atajos**.
2. Elige **Editar** y pulsa las teclas. Se guardan al momento.
3. **Borrar atajo** lo quita, **Restablecer** recupera el predeterminado y **Restablecer todos** quita todos tus cambios.

Aparece un aviso cuando dos acciones comparten teclas: cambia una. Las acciones como **Compactar sesión** no tienen atajo hasta que les des uno.

Tus atajos se aplican en todos los sitios donde se use la misma configuración de CodeNomad. No cambian los atajos propios de OpenCode ni los atajos de menú de abajo. `F6` y `Shift+F6` están reservados para moverse entre las zonas de la ventana.

## Atajos de menú {#native-keys}

Los menús de escritorio tienen atajos fijos que no puedes cambiar.

| Acción de menú | Windows | Linux | macOS |
| --- | --- | --- | --- |
| Nueva ventana | `Ctrl+Shift+N` | `Ctrl+Alt+N` | `Cmd+Option+N` |
| Cerrar ventana | Menú / cierre de ventana | `Ctrl+Alt+W` | `Cmd+Option+W` |
| Minimizar | Control de la ventana | Control de la ventana | `Cmd+M` |
| **Recargar** y **Forzar recarga** | `Ctrl+R`, `Ctrl+Shift+R` | `Ctrl+R`, `Ctrl+Shift+R` | `Cmd+R`, `Cmd+Shift+R` |
| **Tamaño real**, **Acercar**, **Alejar** | `Ctrl+0`, `Ctrl++`, `Ctrl+-` | `Ctrl+0`, `Ctrl++`, `Ctrl+-` | `Cmd+0`, `Cmd++`, `Cmd+-` |
| **Pantalla completa** | `F11` | `F11` | `Ctrl+Cmd+F` |
| **Herramientas de desarrollo** | `Ctrl+Alt+I` | `Ctrl+Alt+I` | Ninguno |

En una pestaña del navegador, este se reserva algunas teclas, como `Mod+N`, `Mod+W` o `Mod+Shift+N`: graba otras, o instala la aplicación web. Si un atajo nunca llega a CodeNomad, elige otro en lugar de cambiar teclas de todo el sistema o ajustes de seguridad.

## Distribuciones de teclado y entrada de texto {#layouts-ime}

Los atajos con números y corchetes siguen la posición de la tecla, así que funcionan en teclados AZERTY y QWERTZ. Las aplicaciones de Windows, macOS y Linux, Chrome y Edge muestran el carácter de cada tecla, como `Ctrl+&` para la primera pestaña en un AZERTY francés. En los demás casos, ves el carácter estadounidense.

Con el foco en la conversación o en nada, lo que escribes va al campo de mensaje. Mientras compones caracteres con un método de entrada, las teclas escriben texto.
