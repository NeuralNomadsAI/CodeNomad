# Configuración de OpenCode

## Seleccionar o instalar la CLI {#select-cli}

1. Usa la aplicación de escritorio o abre la **Local Connection URL** indicada en un navegador del equipo servidor. También sirve un navegador [vinculado por HTTPS](remote-control.md). Abre **Configuración → OpenCode** y selecciona **Este equipo** si aparece el selector de servidor. Selecciona el ejecutable en la tarjeta **Binario de OpenCode**, debajo de **Versión de OpenCode**.
2. Deja seleccionada la entrada automática o despliega **Elegir otro binario…**, introduce la ruta del ejecutable y elige **Agregar**.
3. Usa **Comprobar estado y actualizaciones**. Si falta OpenCode, elige **Instalar e iniciar OpenCode**; revisa primero el equipo y el ámbito de instalación.
4. Si la configuración inicial ofrece **Conectar y continuar**, úsalo tras resolver el problema indicado.

**Instalar para el usuario y configurar PATH** cambia la configuración de terminal de ese usuario; abre una terminal nueva después. En un navegador, introduce la ruta al ejecutable en el equipo servidor; allí, **Ver registros de OpenCode** solo está disponible desde la conexión local del equipo servidor.

Cuando un OpenCode anterior aparece primero en el PATH, la acción ofrecida depende de cómo se instaló. Para OpenCode 1.x instalado con npm, **Reemplazar OpenCode {version} por OpenCode 2** pide confirmación, elimina ese paquete npm e instala OpenCode 2 en la misma carpeta npm; la carpeta de datos de OpenCode se conserva, y OpenCode 2 importa por sí mismo las conversaciones de 1.x. Un OpenCode anterior o inutilizable instalado de otra forma (winget, Homebrew, manual) nunca se modifica: **Instalar OpenCode 2 para CodeNomad** instala OpenCode 2 en la carpeta npm del usuario junto a él, y CodeNomad usa después esa copia. Si ese comando anterior está en la propia carpeta npm del usuario (por ejemplo, un enlace en `~/.local/bin`), o no se puede escribir en esa carpeta, la configuración explica el motivo en lugar de ofrecer la acción: mueve el comando o cámbiale el nombre, o corrige los permisos de la carpeta, y luego elige **Comprobar estado y actualizaciones**. El comando `opencode` de una terminal puede seguir iniciando la versión anterior. Un ejecutable personalizado seleccionado explícitamente nunca se reemplaza.

La tarjeta **Versión de OpenCode** muestra **Servicio en ejecución** por separado cuando su versión difiere de **Versión instalada** o es desconocida. **Detalles de versiones** muestra la versión mínima y, si es distinta, la recomendada.

## Versiones requeridas, recomendadas y no verificadas {#versions}

| Clasificación | Requisito actual | Significado |
| --- | --- | --- |
| Mínima | OpenCode **2.4.2** | Necesaria para esta versión de CodeNomad. Las conversaciones guardadas con versiones anteriores siguen siendo legibles tras actualizar. |
| Recomendada | Consulta **Detalles de versiones**. | Recomendación para el servidor CodeNomad conectado. |
| No verificada | Una versión más nueva o personalizada no validada por completo | No se rechaza simplemente por no estar probada; se comprueban los contratos API reales del servicio conectado. |

## Equipo, WSL y ámbito del servicio compartido {#execution-host}

En Windows, el servicio compartido requiere un ejecutable de Windows y la tarjeta **Binario de OpenCode** rechaza las rutas de WSL. En un [servidor autónomo](server.md), **Iniciar al arrancar** puede ejecutar un binario de WSL en su distribución si su ruta ya está configurada en `server.opencodeBinary`.

Al cerrar una pestaña de proyecto, se desvincula de inmediato y CodeNomad intenta eliminar en segundo plano su registro de espacio de trabajo en el servidor. **Restaurar el estado anterior** vuelve a abrir las pestañas a partir del estado guardado en el cliente; al salir de la página del navegador pueden liberarse los registros antiguos. El servicio compartido de OpenCode sigue en ejecución aunque se apague el backend de CodeNomad. Vuelve a abrir el proyecto para encontrar sus sesiones. Consulta [Proyectos](projects.md).

## Iniciar al arrancar {#login-start}

En **Configuración → OpenCode**, **Iniciar al arrancar** hace que el sistema operativo inicie el servidor de CodeNomad (y OpenCode) en segundo plano al iniciar sesión, incluso con la ventana de CodeNomad cerrada. Está desactivado hasta que lo actives, surte efecto en el próximo inicio de sesión y se aplica a tu cuenta en el equipo que ejecuta el servidor de CodeNomad. Al actualizar CodeNomad el registro se actualiza automáticamente. En un [servidor autónomo](server.md) solo se inicia OpenCode, y Windows no lo reinicia tras un fallo.

| Sistema | Qué inicia CodeNomad | Tras un fallo |
| --- | --- | --- |
| Windows | Una tarea programada oculta para tu cuenta, sin contraseña ni permisos de administrador. | Reiniciado con espera progresiva. |
| macOS | Un LaunchAgent. | Reiniciado por macOS. |
| Linux | Un servicio de usuario de systemd al iniciar sesión, sin activar lingering. | Reiniciado por systemd. |

Desactivarlo elimina únicamente esa tarea, LaunchAgent o servicio; un servidor de CodeNomad y OpenCode en ejecución siguen activos. **No disponible en este sistema.** aparece cuando el servidor de CodeNomad se ejecuta en WSL o en otro sistema sin inicio de sesión.

## Actualizar, reiniciar o recargar {#maintenance}

1. En **Configuración → OpenCode**, elige **Servidor** cuando haya servidores remotos configurados (**Este equipo** de forma predeterminada) y después elige **Comprobar estado y actualizaciones**.
2. Para reemplazar los archivos de la CLI instalada, elige **Actualizar a OpenCode {version}** cuando se ofrezca. Espera a que termine.
3. Revisa el estado del servicio en ejecución. Usa **Reiniciar servicio compartido** solo cuando quieras activar la instalación seleccionada para todos los clientes conectados.
4. Para reiniciar el proceso sin instalar nada, expande **Solución de problemas** y elige **Reiniciar servicio OpenCode** para reiniciar de inmediato.

Elige un **Servidor** remoto guardado para gestionar su entorno OpenCode, las actualizaciones, el servicio compartido y **Iniciar al arrancar**. Para seleccionar el ejecutable, abre CodeNomad en el anfitrión de ese servidor y usa su tarjeta **Binario de OpenCode**. El nivel de registro y los registros también se gestionan en ese equipo.

CodeNomad pasa el nivel de registro guardado al iniciar el servicio compartido de OpenCode. El nivel que haya guardado el propio OpenCode tiene prioridad.

| Acción | Ámbito y efecto |
| --- | --- |
| Actualizar CLI | Cambia el ejecutable instalado compatible; no reinicia implícitamente el daemon en ejecución. |
| Reiniciar servicio | Reemplaza el proceso compartido e interrumpe el trabajo activo de todos los clientes OpenCode conectados; el historial de sesiones permanece. |
| Recargar la configuración de OpenCode | Mantiene el proceso. Cancela los permisos y formularios pendientes, cierra los terminales interactivos y puede interrumpir el trabajo activo de todos los clientes conectados. Los comandos de Shell en segundo plano siguen ejecutándose. |

Usa **Recargar la configuración de OpenCode**, en **Solución de problemas** cuando el servicio en ejecución lo admite, cuando una configuración guardada o un plugin instalado siga sin estar disponible. Al elegirla, la recarga comienza de inmediato y puede interrumpir el trabajo activo de todos los clientes conectados. CodeNomad no usará una CLI seleccionada más antigua para rebajar un daemon en ejecución más nuevo.

## Entorno de sesión {#session-environment}

1. Abre **Configuración → Avanzado** y expande **Variables de entorno**.
2. Añade sustituciones, o selecciona una variable guardada para editar su valor y elige **Guardar**, o elimínala. Los nombres guardados son de solo lectura.
3. Envía el siguiente mensaje, comando personalizado o solicitud shell de sesión a través de CodeNomad para aplicar el entorno actual a esa conversación.

Es un ajuste del perfil de configuración. Abrir/leer una conversación o guardar ajustes no altera una sesión nativa. Retirar un valor sobrescrito restaura el valor heredado del equipo de ejecución, o lo elimina si allí no existe.

El entorno controla los posteriores lanzamientos locales de shell en esa sesión nativa. Los procesos ya en ejecución conservan su entorno. **No** reconfigura proveedores, servidores MCP/LSP, terminales independientes ni shells en segundo plano exclusivos de una Location. Los mensajes en cola no capturan cada uno su propio entorno, y otro cliente OpenCode puede reemplazar el entorno de la misma sesión. No supongas que las sesiones hijas creadas enteramente dentro de OpenCode reciben una actualización de CodeNomad en el momento del envío.

Las variables permitidas también se pasan al iniciar un servicio detenido; conectarse a un daemon existente no cambia el entorno de su proceso. Si el servidor CodeNomad se ejecuta en WSL, los valores se combinan con el entorno de Linux.

## Editar archivos de configuración nativos {#configuration-files}

1. Abre **Configuración → Archivos de configuración** y selecciona **Archivo**.
2. Comprueba la ruta mostrada, edita y elige **Guardar**.
3. Usa **Recargar** para volver a leer el archivo; no es **Recargar la configuración de OpenCode**.

El editor de configuración abre `opencode.json` y `opencode.jsonc` en el directorio global que indica el servicio OpenCode conectado. Comprueba el destino con la ruta que aparece en pantalla.

Guardar escribe el archivo como texto; no valida toda la configuración nativa ni reinicia/recarga OpenCode. Coordina las ediciones con otros clientes: esta superficie no ofrece combinación de cambios externos. Conserva una copia antes de reemplazar una parte sustancial de la configuración. Cambiar de archivo o recargar un borrador modificado pregunta si quieres descartarlo.

Consulta [Integraciones](integrations.md), [Proveedores](providers.md), [Misiones](missions.md) y la [documentación de OpenCode](https://opencode.ai/v2/docs/) para flujos específicos de configuración.
