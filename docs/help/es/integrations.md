# Integraciones

Una integración da herramientas nuevas a los agentes de OpenCode, mientras que una [extensión](extensions.md) añade un panel a CodeNomad.

## Qué puedes añadir {#integration-scopes}

| Para conseguir | Añádelo | Úsalo |
| --- | --- | --- |
| Controlar una aplicación, como Blender | [**Añadir una integración…**](#integration-rows) | **Estado → Plugins** |
| Un plugin de OpenCode | [**Añadir un plugin…**](#plugin-sources) | **Estado → Plugins** |
| Herramientas de un servidor MCP | [La configuración de OpenCode](#mcp) | **Estado → Servidores MCP** |
| Skills y comandos propios | La configuración de OpenCode | [`@`](#skills) y [`/`](#commands) en el campo de mensaje |

A diferencia de las extensiones, estos no están en un entorno aislado: se ejecutan en el equipo donde se ejecuta OpenCode, con tus permisos, sujetos a los permisos de OpenCode.

## Añadir una integración {#integration-rows}

1. En **Estado → Plugins**, abre **+** y elige **Añadir una integración…**.
2. Escoge una de la lista revisada, elige el ámbito y pulsa **Instalar**. Algunas solo funcionan como **Global**.
3. Si su línea ofrece **Instalar en Blender**, o el nombre de otra aplicación, [instala la parte de la aplicación](#application-installation).
4. Con un documento abierto en la aplicación, elige **Vincular…** para enlazar la conversación con él.

El menú **…** de la integración muestra su conexión, su documentación, sus actualizaciones y cómo quitarla. Para desvincular la conversación, selecciona el documento vinculado: la aplicación sigue abierta y las demás conversaciones conservan su vínculo.

## Instalar la parte de la aplicación {#application-installation}

Algunas integraciones también necesitan una parte dentro de la aplicación. Elige **Instalar en la aplicación…**, **Actualizar la aplicación…** o **Reinstalar en la aplicación…** en el menú **…** y confirma.

Se instala en el equipo donde se ejecuta OpenCode, que puede no ser el tuyo. No es posible cuando OpenCode se ejecuta en WSL.

Si el resultado es incierto, comprueba la aplicación antes de volver a intentarlo.

## Añadir o quitar un plugin {#plugin-sources}

1. En **Estado → Plugins**, abre **+** y elige **Añadir un plugin…**.
2. Escribe un paquete npm, como `name` o `name@1.2.3`, o un repositorio Git, como `github:owner/repo`.
3. Deja **Global**, o elige **Proyecto** solo para esta carpeta, y pulsa **Añadir**.

El código de un plugin se ejecuta con tus permisos dentro de OpenCode: añade solo código en el que confíes. Un plugin de **Proyecto** se ejecuta cada vez que esa carpeta se abre en OpenCode.

Para añadir un plugin local, decláralo en el archivo de configuración de OpenCode.

Para quitar uno, abre el menú junto a su nombre y elige **Quitar de Global** o **Quitar de Proyecto**. Quitarlo puede interrumpir las conversaciones que lo usan, y quitarlo de **Global** afecta también a otros proyectos.

## Activar o desactivar un plugin {#plugins}

En **Estado → Plugins**, usa el interruptor **Global** o **Proyecto**. Un ajuste de proyecto prevalece sobre el global.

El menú junto a un plugin empaquetado ofrece **Buscar actualizaciones de …** y después **Actualizar …**. Una actualización se aplica a todos los proyectos que usan el paquete.

Si el estado parece incorrecto, usa **Actualizar controles de plugins**. Al pasar el puntero por el nombre se ve de dónde viene el plugin y por qué ha fallado.

## Servidores MCP {#mcp}

1. Añade el servidor a la configuración de OpenCode, como explica la [documentación de MCP de OpenCode](https://opencode.ai/v2/docs/mcp-servers/).
2. Abre **Estado → Servidores MCP** y usa su interruptor para conectarlo o desconectarlo.

Desconectar no quita ni desinstala el servidor. Otros clientes que trabajen en la misma carpeta ven el cambio.

En un servidor marcado como **Inicio de sesión requerido**, elige **Iniciar sesión** y termina en tu navegador. Si aparece **Registro de cliente requerido**, corrige la configuración del servidor.

## Adjuntar skills {#skills}

Escribe `@` y elige una skill para adjuntarla a tu siguiente mensaje; quítala antes de enviar si cambias de idea. La lista contiene las skills que OpenCode encuentra para la carpeta de la conversación. Para escribir una, consulta [las skills de OpenCode](https://opencode.ai/v2/docs/skills/).

## Comandos personalizados {#commands}

Escribe `/`, elige tu comando y añade sus argumentos. Para escribir uno, consulta [los comandos de OpenCode](https://opencode.ai/v2/docs/commands/). Si falta una skill o un comando nuevo, [recarga la configuración](opencode.md#maintenance): esto puede interrumpir el trabajo en curso.
