# Actualizaciones

Actualiza CodeNomad desde la aplicación y conoce qué cambia cuando vienes de una versión anterior.

## Actualizar una instalación de escritorio o Android {#desktop-update}

1. Guarda tu trabajo en todas las ventanas.
2. Elige **Configuración → Info → Actualizaciones**, o en el escritorio **Ayuda → Buscar actualizaciones…**.
3. Revisa la versión ofrecida y elige **Instalar y reiniciar**.

En Android, la primera vez, permite que CodeNomad instale aplicaciones en la página que abre Android. Cuando la aplicación se cierre, ábrela de nuevo.

Una actualización de escritorio cierra todas las ventanas y reinicia el servidor CodeNomad. OpenCode sigue funcionando.

### Actualizar otro ordenador {#remote-update}

Deja CodeNomad abierto en ese ordenador. En el dispositivo emparejado, abre **Configuración → Info**. Si aparece **Servidor**, selecciona el ordenador. Comprueba su nombre y la versión ofrecida y elige **Actualizar CodeNomad**. La conexión se interrumpe brevemente mientras se reinicia la aplicación en el ordenador.

Si la conexión es lenta, deja que el equipo termine la descarga. Si se corta, comprueba la versión instalada antes de volver a intentarlo.

### Detalles y límites {#update-details}

- CodeNomad comprueba la firma de lo que instala.
- Si no puede instalar la actualización por sí mismo, **Descargar actualización** abre la página de la versión; en Android es **Descargar APK**.
- En iPhone y iPad, la aplicación comprueba en el canal elegido las versiones con el IPA sin firmar y abre la página de la versión para reinstalarlo manualmente.
- En Linux, la AppImage y su carpeta deben permitir escritura y no ser enlaces simbólicos.

### Qué envía la búsqueda de actualizaciones {#update-privacy}

Al iniciarse, y después como máximo una vez al día, CodeNomad busca una versión nueva a través de `updates.neuralnomadsai.org`, un servicio de NeuralNomadsAI alojado en Cloudflare. Envía la versión de CodeNomad, el canal de actualizaciones, el sistema operativo y si pregunta la aplicación o el servidor. Solo sirven para contar las versiones en uso: no se envía ningún identificador, cookie, proyecto ni conversación, y el servicio no guarda tu dirección IP, que Cloudflare ve como en cualquier sitio web. Las demás búsquedas, y esta si el servicio no responde, van directamente a GitHub.

## Elegir el canal de versiones {#feed}

En **Configuración → Info → Actualizaciones**, pon **Canal de actualizaciones** en **Versiones estables**, **Versiones preliminares y estables** o **Versiones alfa (Rune)**, y elige **Actualizar**. Tus datos no cambian.

Si no eliges, sigues el canal de la versión que instalaste. Las versiones preliminares y alfa son para pruebas, y se pueden ofrecer con un número de versión menor que el tuyo: lee antes las notas de la versión y guarda los borradores importantes.

## Actualizar desde CodeNomad 2.0.x {#from-2-0}

CodeNomad 2.1 no necesita ningún plugin en OpenCode. La propia aplicación quita el que instalaron las versiones anteriores y pasa tus [Misiones](missions.md#lifetime) al servidor CodeNomad, una sola vez y para siempre.

Detén todos los CodeNomad 2.0.x que sigan en ejecución, servidores incluidos: hasta entonces, las Misiones no se trasladan y el plugin se queda.

Si vuelves a 2.0.x:

- La 2.0.x muestra las Misiones tal como estaban al actualizar, en pausa: reanuda las que quieras. Lo que hicieron en 2.1 no se traslada de vuelta.
- En cuanto edites un proveedor de voz o elijas otro en 2.1, un CodeNomad más antiguo que use la misma configuración dejará de encontrar tus claves y modelos de voz.

## Actualizar un servidor independiente {#standalone-update}

Detén el servidor, ejecuta `codenomad-rs upgrade` y vuelve a arrancarlo con las mismas opciones. Consulta [Actualizar un servidor independiente](server.md#maintenance) para ver canales y límites. Cuando el servidor puede actualizarse a sí mismo desde la aplicación, aparece **Actualizar servidor** en **Configuración → Info**.

## El mantenimiento de OpenCode va aparte {#opencode-separate}

Actualizar CodeNomad no actualiza, reinicia ni recarga OpenCode. Consulta [Actualizar, reiniciar o recargar](opencode.md#maintenance). Tras un reinicio, revisa una conversación antes de volver a enviar algo.
