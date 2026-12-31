# Configurar OpenCode

CodeNomad ejecuta tus agentes con OpenCode, instalado en el equipo que ejecuta el servidor CodeNomad. Todas sus aplicaciones comparten un mismo servicio de OpenCode.

## Seleccionar o instalar la CLI {#select-cli}

1. Abre **Configuración → OpenCode**. Elige **Este equipo** si aparece una lista **Servidor**.
2. Mira **Versión de OpenCode**. Si falta OpenCode, elige **Instalar e iniciar OpenCode**.
3. Elige **Comprobar estado y actualizaciones** y después **Conectar y continuar** si se ofrece.

Para usar otra instalación, abre **Elegir otro binario…** en **Binario de OpenCode**, escribe su ruta en ese equipo y elige **Añadir**. Funciona en la aplicación de escritorio, en un navegador de ese equipo y en un [navegador emparejado](remote-control.md).

**Instalar para el usuario y configurar PATH** cambia la configuración de tu terminal; abre después un terminal nuevo.

### Un OpenCode antiguo tiene prioridad {#older-opencode}

| Acción ofrecida | Qué hace |
| --- | --- |
| **Reemplazar OpenCode {version} por OpenCode 2** | Para la 1.x instalada con npm. Tras confirmar, la quita e instala OpenCode 2 en el mismo sitio. Tus datos de OpenCode se conservan, y OpenCode 2 importa las conversaciones de 1.x. |
| **Instalar OpenCode 2 para CodeNomad** | Para una copia antigua instalada de otro modo. No se toca; tu terminal puede seguir ejecutándola. |

Si ninguna es posible, CodeNomad indica qué comando o carpeta hay que corregir; después elige **Comprobar estado y actualizaciones**. Un ejecutable personalizado que hayas seleccionado nunca se sustituye.

## Actualizar, reiniciar o recargar {#maintenance}

1. En **Configuración → OpenCode**, elige **Comprobar estado y actualizaciones**.
2. Elige **Actualizar a OpenCode {version}** cuando se ofrezca y espera. El servicio en ejecución no se reinicia.
3. Para usar la versión nueva, elige **Reiniciar servicio compartido**.

| Acción | Efecto |
| --- | --- |
| **Reiniciar servicio compartido**, o **Reiniciar servicio OpenCode** en **Solución de problemas** | Actúa sobre todas las aplicaciones conectadas a este OpenCode e interrumpe su trabajo. El historial de las conversaciones se conserva. |
| **Recargar la configuración de OpenCode** en **Solución de problemas** | Mantiene el proceso. Cancela los permisos y preguntas pendientes, cierra los terminales interactivos y puede interrumpir el trabajo, en todas las aplicaciones conectadas. Los comandos en segundo plano siguen ejecutándose. |

Recarga cuando un ajuste guardado o un plugin instalado no aparezcan. Tanto **Reiniciar servicio OpenCode** como **Recargar la configuración de OpenCode** empiezan en cuanto haces clic.

Elige un servidor guardado en **Servidor** para gestionar su OpenCode desde aquí.

## Versiones requeridas, recomendadas y no verificadas {#versions}

- Requerida: OpenCode 2.6.7 o posterior. Las conversaciones guardadas con versiones anteriores se pueden seguir leyendo.
- Recomendada: aparece en **Detalles de versiones** cuando es distinta de la requerida.
- Versiones más nuevas o personalizadas: se aceptan mientras ofrezcan lo que CodeNomad necesita.

**Servicio en ejecución** aparece junto a **Versión instalada** cuando las dos son distintas.

## Iniciar al arrancar {#login-start}

**Configuración → OpenCode → Iniciar al arrancar** arranca el servidor CodeNomad y OpenCode cuando inicias sesión en tu equipo, incluso con CodeNomad cerrado. Está desactivado de forma predeterminada y surte efecto en tu próximo inicio de sesión. En un [servidor independiente](server.md), solo arranca OpenCode.

| Sistema | Qué lo arranca | Tras un fallo |
| --- | --- | --- |
| Windows | Una tarea programada oculta, sin permisos de administrador | Se reinicia, salvo el OpenCode de un servidor independiente |
| macOS | Un LaunchAgent | Se reinicia |
| Linux | Un servicio de usuario de systemd, que arranca cuando inicias sesión | Se reinicia |

Al desactivarlo se elimina esa entrada; lo que está en ejecución sigue ejecutándose. **No disponible en este sistema.** aparece donde no se admite, por ejemplo dentro de WSL.

## Entorno de las sesiones {#session-environment}

Define variables para los comandos que ejecutan los agentes.

1. Abre **Configuración → Avanzado → Variables de entorno**.
2. Añade una variable, o cambia un valor y elige **Guardar**.
3. Envía tu siguiente mensaje. La conversación usa los nuevos valores a partir de entonces.

Al quitar una variable vuelve el valor propio del equipo. Los procesos en ejecución conservan los valores con los que arrancaron. Estas variables no configuran proveedores, servidores MCP o LSP, terminales aparte ni comandos en segundo plano. También se aplican cuando CodeNomad arranca un servicio de OpenCode detenido, no a uno que ya está en marcha.

## Editar los archivos de configuración nativos {#configuration-files}

1. Abre **Configuración → Archivos de configuración** y elige un **Archivo**: el `opencode.json` u `opencode.jsonc` global. De forma predeterminada, CodeNomad selecciona el archivo existente (`opencode.jsonc` si existen ambos o ninguno aún) y recuerda el último archivo elegido.
2. Comprueba la ruta mostrada, edita y elige **Guardar**.

Guarda una copia antes de cambios grandes. Un error de sintaxis se muestra con su línea pero no impide guardar, y los cambios hechos en otro sitio no se combinan. Si al guardar se indica un conflicto o una escritura parcial, tu borrador se queda: copia tus ediciones antes de elegir **Recargar**, que vuelve a leer el archivo sin recargar OpenCode.

## Windows y WSL {#execution-host}

En Windows, CodeNomad necesita un OpenCode para Windows: no puede ejecutar uno instalado en WSL. Para trabajar en WSL, ejecuta dentro el [servidor CodeNomad](server.md).

La única excepción: un servidor independiente de Windows puede arrancar un ejecutable de WSL con **Iniciar al arrancar**, si `server.opencodeBinary` ya contiene su ruta.

Consulta también [Proveedores](providers.md), [Integraciones](integrations.md) y la [documentación de OpenCode](https://opencode.ai/v2/docs/).
