# CodeNomad

CodeNomad es una aplicación para trabajar con agentes de OpenCode. Ten varios proyectos y conversaciones abiertos a la vez, en tu equipo, en un navegador o desde el teléfono.

[Descargar CodeNomad](download.md)

{{tour-video}}

## Consigue tu primera respuesta {#read-this-first}

1. [Instala CodeNomad](install.md) y ábrelo. Si falta OpenCode, instálalo desde **Configuración → OpenCode**.
2. En la pestaña vacía, elige **Explorar** y selecciona la carpeta de tu proyecto.
3. Abre **Configuración → Proveedores** y [conecta un proveedor de modelos](providers.md#connect).
4. Vuelve a tu proyecto, elige **Nueva sesión** y selecciona un modelo debajo del campo de mensaje.
5. Escribe lo que quieres y pulsa Intro.

El agente trabaja en la carpeta que abriste: puede leer y cambiar archivos y ejecutar comandos en ella. Para aprobar antes las ediciones y los comandos, pon la conversación en modo [Supervisado](permissions.md#conversation-mode).

## ¿Ya usas OpenCode? {#from-opencode}

Abre la misma carpeta: tus conversaciones, proveedores y configuración ya están ahí. CodeNomad usa el mismo servicio de OpenCode que tu terminal, así que una conversación empezada en uno continúa en el otro. Necesita OpenCode 2.6.7 o posterior. Consulta [Configurar OpenCode](opencode.md) para elegir qué instalación usa.

## Encuentra lo que necesitas {#explore-by-task}

- **Hablar con un agente**: [conversaciones, modelos, deshacer y comandos](conversations.md)
- **Responder a sus solicitudes**: [permisos y preguntas](permissions.md)
- **Revisar su trabajo**: [archivos, cambios y commits](files.md), [vista previa web](browser-sidecars.md)
- **Usar varios agentes sin conflictos**: [proyectos y worktrees](projects.md)
- **Encontrar o limpiar conversaciones antiguas**: [historial](history.md)
- **Conectar modelos y herramientas**: [proveedores](providers.md), [MCP, plugins y skills](integrations.md), [extensiones](extensions.md)
- **Ponerlo a tu gusto**: [configuración](settings.md), [atajos](shortcuts.md), [voz](voice.md)
- **Ejecutarlo en un servidor**: [servidor independiente](server.md), [red y TLS](remote-access.md), [seguridad](security.md)
- **Resolver un problema**: [solución de problemas](troubleshooting.md), [informar de un error](support.md)

## Encarga el trabajo largo a las Misiones {#missions}

Describe un resultado una sola vez. Un coordinador divide el trabajo en tareas, las reparte entre otros agentes e informa del resultado. Una Misión puede ejecutarse una vez, según un horario o cuando algo cambia en tu proyecto. Consulta [Misiones](missions.md) y [Guiones](playbooks.md).

## Sigue trabajando desde tu teléfono {#phone-access}

Escanea un código QR para conectar un teléfono, una tableta u otro equipo al CodeNomad que se ejecuta en el tuyo. Puedes seguir las conversaciones, responder preguntas y enviar nuevas peticiones, mientras el trabajo se queda en tu equipo. Consulta [Control remoto](remote-control.md) y [Acceso móvil](mobile.md).

## Oriéntate en historiales largos {#large-histories}

Busca en todo lo que se ha dicho en una conversación, o en todo el proyecto, y salta a cualquier punto con la línea de tiempo. Consulta [Historial](history.md).

## Qué sigue funcionando al cerrar {#state-and-scope}

- **Una pestaña**: sus conversaciones continúan. Vuelve a abrir la carpeta para encontrarlas.
- **La ventana**: las conversaciones, las Misiones y los teléfonos conectados continúan.
- **Todo**: elige **Configuración → Info → Solución de problemas → Detener servidor** para detener también el servidor CodeNomad y luego sal. Las Misiones y el acceso desde el teléfono esperan entonces al próximo inicio. OpenCode sigue funcionando.

## Elige dónde usarlo {#choose-your-client}

- **Aplicación de escritorio**: lo hace todo, en el equipo que tiene tus proyectos.
- **Navegador**: se conecta a un equipo que ejecuta CodeNomad, sin instalar nada en el tuyo.
- **Teléfono**: la [aplicación para Android o iPhone](mobile.md), o su navegador, conectados del mismo modo.
