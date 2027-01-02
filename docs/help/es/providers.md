# Proveedores y cuentas

Conecta los servicios que ejecutan tus modelos y controla lo que te queda en cada uno. Los inicios de sesión los guarda el servidor OpenCode, así que valen para todos tus proyectos y para otras aplicaciones que lo usen.

## Conectar un proveedor de modelos o de búsqueda {#connect}

1. Con una carpeta abierta, abre **Configuración → Proveedores**.
2. En **Modelos**, elige un proveedor en **Seleccionar proveedor** y pulsa **Conectar**.
3. Si te lo pide, elige un **Método de autenticación**: clave API, OAuth o comando. En OAuth, usa **Abrir página de autorización** y pega un código solo si se te pide.
4. En una conversación, abre el selector de **Modelo** y elige un modelo.

No compartas el enlace ni el código de autorización. Una conexión que procede de una variable de entorno es de solo lectura aquí: cambia la variable.

Los proveedores de búsqueda se conectan igual en **Búsqueda web**, con una clave API.

## Elegir qué modelos ves {#models}

- En el selector de **Modelo**, busca por nombre y usa **Agregar a favoritos**. Los favoritos y los modelos recientes aparecen primero.
- Para acortar la lista, elige **Gestionar modelos** junto a un proveedor y desmarca las casillas. **Mostrar todos** los recupera. Los modelos solo se ocultan en CodeNomad.
- Algunos modelos ofrecen niveles de **Razonamiento**, que se eligen junto al modelo. Se aplica a tus siguientes mensajes.

## Seleccionar y gestionar cuentas {#accounts}

Puedes guardar varios inicios de sesión para un mismo proveedor.

- **Añadir cuenta** (+) añade uno.
- **Cuenta activa** elige el que se usa.
- **Renombrar cuenta** y **Eliminar cuenta** actúan sobre la activa.

**Eliminar cuenta** actúa al momento, sin confirmación. Un cambio aquí se aplica a todos los proyectos y aplicaciones que usan este servidor OpenCode. Quitar un inicio de sesión no borra tus conversaciones ni tu cuenta en el proveedor.

### Límites de la selección automática {#automatic-selection}

**Seleccionar cuenta automáticamente** aparece cuando un proveedor tiene dos cuentas guardadas y lo admite. CodeNomad pasa entonces a otra cuenta a medida que se agotan las cuotas.

| Proveedor | Cuentas entre las que puede cambiar |
| --- | --- |
| OpenAI | Inicios de sesión de suscripción Codex (ni claves API ni el inicio de sesión de ChatGPT sin cifras de uso) |
| OpenCode Go | Claves de Go, o inicios de sesión y claves de OpenCode Console solo para Go |
| Anthropic | El inicio de sesión de Claude Pro/Max de OpenCode (no el de Claude Code) |
| Google | Inicios de sesión de `gemini-cli` o `antigravity`; la cuota se comprueba por familia de modelos |
| GitHub Copilot | Inicios de sesión con peticiones premium legibles (no Enterprise) |
| Planes de programación | Claves para Z.AI, Zhipu AI, Kimi for Coding y MiniMax |

- Cambia de una cuenta agotada antes de tu siguiente mensaje o tras un rechazo por cuota.
- Mientras un agente trabaja, también cambia de cuenta al llegar al 95 % de una ventana de cuota, o al 90 % si hay tres o más conversaciones en ese proveedor. Una cuenta que tú elijas por encima de ese nivel se mantiene hasta que se agota.
- En OpenCode Go, Console, Anthropic y Google se puede probar una cuenta cuya cuota restante se desconoce.

### Cuando se agota una cuota {#quota-restart}

La conversación muestra **Cuota agotada**. Si el restablecimiento se anuncia para dentro de 26 horas, CodeNomad reinicia la conversación a esa hora, y **Cancelar** en el aviso lo detiene. Los proveedores de la tabla anterior necesitan **Seleccionar cuenta automáticamente** activado, lo que requiere dos cuentas guardadas; los demás no necesitan nada.

Con **Seleccionar cuenta automáticamente** activado y otra cuenta libre, cambia y reinicia al momento. Si el reinicio no se puede enviar, CodeNomad vuelve a intentarlo y muestra el aviso.

No se reinician los subagentes, las conversaciones de Misiones, los turnos que tú detuviste ni las conversaciones que han seguido adelante. Tras un fallo, revisa la conversación antes de volver a enviar algo.

## Uso, recuento de tokens e inicios de sesión caducados {#usage}

**Uso**, en el panel derecho, muestra las ventanas de cuota, las horas de restablecimiento y los saldos que informa el proveedor de la conversación abierta. Que falte un dato no significa que el uso sea cero ni que quede capacidad, y los costes en tokens que aparecen bajo los mensajes no son tu factura.

**Configuración → Avanzado → Saldo de créditos del proveedor** (desactivado de forma predeterminada) añade los saldos de créditos.

Las [preguntas frecuentes de Antigravity](https://antigravity.google/docs/faq/) de Google indican que usar software de terceros con un inicio de sesión de Antigravity infringe sus condiciones y puede llevar a la suspensión o cancelación de la cuenta.

### Qué muestran algunos proveedores {#usage-details}

| Proveedor | Qué conviene saber |
| --- | --- |
| OpenCode Console | Peticiones en 24 horas, 7 días y 30 días, y después por modelo. |
| Modelos gratuitos de OpenCode | Tus peticiones gratuitas en 24 horas frente a una referencia de 800; el límite real puede ser distinto. |
| OpenAI | Un método de inicio de sesión de ChatGPT no tiene cifras de uso: elige **Ver uso de ChatGPT**. |
| Claude | `anthropic` lee el inicio de sesión de OpenCode. `claude-agent` y `claude-code` leen el de Claude Code en el equipo que ejecuta CodeNomad, que puede ser otra cuenta. |
| OpenRouter | **Límite de la clave** solo aparece en claves con un límite de gasto. Una URL base personalizada debe ser una dirección HTTPS pública. |
| GitHub Copilot | Asignación usada y total, o **Ilimitado**. |
| Kimi | Límites de cinco horas, semanal y mensual. |

- Ante un 401 o 403 de OpenCode Console, comprueba el inicio de sesión, su ID de organización y su permiso **Usage > Read**.
- Si una clave de OpenCode Go ha caducado, crea otra en [OpenCode Console](https://opencode.ai/console/login), en **Account → Personal API keys**, y vuelve a conectarla.
- Ante **El uso no está disponible temporalmente.** o **No se puede acceder a OpenCode Console.**, comprueba la red y actualiza.

### Variables de entorno opcionales para el uso {#usage-environment}

Algunos datos de uso necesitan una variable definida para el servidor CodeNomad antes de que arranque. Reinicia el servidor después de cambiarla.

| Uso | Variable |
| --- | --- |
| Cursor | `CURSOR_ACCESS_TOKEN`, o `CURSOR_TOKEN` |
| Ollama Cloud | `OLLAMA_CLOUD_COOKIE` |
| OpenCode Go (uso adicional) | `OPENCODE_GO_WORKSPACE_ID` y `OPENCODE_GO_AUTH_COOKIE` juntas |
| ZenMux | `ZENMUX_PLATFORM_API_KEY` (no la clave que se usa para los modelos) |
| exe.dev | `EXE_DEV_USAGE_TOKEN` |
| Command Code | `COMMAND_CODE_API_KEY`, cuando no hay un inicio de sesión guardado |

Para el uso de equipo de Cursor, tu cuenta necesita permiso para leer el panel del equipo. No dejes tokens ni cookies en el historial de la shell, en capturas de pantalla ni en informes.

## Búsqueda web predeterminada y por proyecto {#web-search}

1. En **Configuración → Proveedores**, abre **Búsqueda web** y conecta un proveedor de búsqueda si necesita clave.
2. Elige la **Búsqueda predeterminada** para todos los proyectos.
3. Usa **Para el proyecto actual** para cambiarla en un solo proyecto.

Los cambios se guardan solos. **Desactivado** apaga la búsqueda, **Proveedor automático** deja que OpenCode elija y **Predeterminado / heredado** mantiene lo configurado en otro sitio. Guardar una clave no la selecciona, y las claves se comparten entre todos los proyectos. **Desconectar** elimina una clave guardada.

## Proveedores de voz {#voice}

En **Voz**, dentro de **Configuración → Proveedores**, añade OpenAI, Gemini o un servicio compatible con la API de voz de OpenAI. Son ajustes del servidor CodeNomad y no necesitan un proyecto abierto. En [Voz](voice.md#configure) se elige entre ellos.

## Generación y almacenamiento de imágenes {#images}

Abre **Imágenes** en **Configuración → Proveedores**. Los dos ajustes se aplican a todos los proyectos.

- **Generación de imágenes** está en **Activada, modelo automático**. Elige un modelo, o **Desactivada**. Los agentes solo tienen la herramienta de imágenes mientras un proveedor conectado ofrezca un modelo de imagen.
- **Guardar las imágenes una sola vez** conserva una sola copia de cada imagen nueva, adjunta o generada, en vez de una en cada mensaje.

Las dos son funciones experimentales de OpenCode, que solo aparecen si tu versión de OpenCode las tiene. Si otro archivo de configuración tiene prioridad, o si guardar ocultaría otros ajustes, **Imágenes** te indica qué archivo cambiar.

Para crear y refinar imágenes en una conversación, consulta [la extensión Design](extensions.md#design).
