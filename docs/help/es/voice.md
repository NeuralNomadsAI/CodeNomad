# Dictado, reproducción y conversación por voz

Usa las funciones de voz en escritorio, en navegadores compatibles o en las aplicaciones móviles.

## Configurar Voz {#configure}

Registra un proveedor de voz en **Configuración → Proveedores → Voz** y elígelo después en **Configuración → Voz**. En escritorio es la ventana de configuración nativa, también para proyectos remotos guardados. En un navegador, la configuración está dentro de la vista principal y la captura de micrófono requiere un contexto seguro.

1. En **Proveedores**, expande **Voz**. En la lista, elige **OpenAI** (transcribe, lee en voz alta, conversa), **Gemini** (conversa) o **Servicio compatible** (otro servicio con una API de voz compatible con OpenAI) y pulsa **Conectar**. OpenAI y Gemini piden la **Clave API**; un servicio compatible pide nombre, URL base, clave y modelos. Pulsa **Continuar**. El grupo no necesita ningún proyecto abierto.
2. En **Voz**, en la lista **Dictado**, elige un proveedor que transcriba, o [Hex, Dictado de Windows o Sistema](#desktop-dictation) donde se ofrezcan.
3. En la lista **Reproducción**, elige un proveedor, o **Sistema** para las voces del propio dispositivo en Windows y Android, una elección que se queda en este dispositivo. Si quieres, escribe una **Voz predeterminada** (vacía, vale la del proveedor) y pulsa **Guardar**. Debajo están **Modo de reproducción** y **Formato de salida**, salvo cuando lee **Sistema**.

Los selectores se guardan al elegir. Cada lista ofrece lo que funciona, además de la elección actual. El **+** de al lado (**Añadir un proveedor de voz**) abre el grupo. Un problema aparece bajo su fila.

Los proveedores, las claves y las elecciones pertenecen a la configuración del servidor CodeNomad conectado, no al proyecto seleccionado ni a la conexión de proveedor de OpenCode. Los demás clientes que la comparten los usan. Un servicio conectado muestra lo que hace (**Dictado · Reproducción · Conversación**), o **Se requiere un modelo**; el lápiz cambia sus modelos y su clave. Una clave nunca se devuelve: un campo vacío conserva el valor guardado. Una clave solo se usa con la **URL base** con la que se guardó, así que cambiar la URL sin volver a introducirla la borra. La papelera (**Eliminar**) borra una clave guardada o un servicio compatible; una clave **Configurado desde variables de entorno** muestra un candado en su lugar.

El backend también puede usar `OPENAI_API_KEY`, solo con `OPENAI_BASE_URL` (la dirección de OpenAI si no está definida). Borrar una clave guardada no elimina esa credencial de entorno; cambia el entorno del backend y reinícialo para quitarla. Las claves y los modelos guardados por una versión anterior aparecen allí como proveedores. El primer cambio los guarda en esta forma, y un CodeNomad más antiguo que use la misma configuración deja de encontrarlos.

| Ajuste | Significado / valor predeterminado |
| --- | --- |
| URL base | Raíz de la API de un servicio compatible, como `https://api.openai.com/v1`. La entrada usa `audio/transcriptions`; la salida usa `realtime` (WebSocket, WAV) con los modelos `gpt-realtime-*` y `audio/speech` con otros modelos TTS. |
| Modelo de transcripción | `gpt-transcribe` por defecto en OpenAI. Déjalo vacío en un servicio compatible que no transcriba. |
| Modelo de voz | `gpt-realtime-2.1-mini` por defecto en OpenAI. Déjalo vacío en un servicio compatible que no lea en voz alta. |
| Modelo de conversación | Obligatorio para Gemini Live (**Gemini**) y OpenAI Realtime (**OpenAI**). Se rellena mientras el proveedor no tenga una clave guardada. |
| Voz predeterminada | Identificador de voz del proveedor; por defecto `alloy`. Cada proveedor conserva la suya. |
| Streaming | Predeterminado. Empieza a reproducir conforme llega el audio, cuando proveedor y navegador admiten el formato seleccionado. |
| Con búfer | Espera la respuesta de audio completa antes de reproducir. |
| Formato de salida | `mp3`, `wav`, `opus` o `aac`; por defecto `mp3`. La compatibilidad varía según navegador/proveedor. |

Son solicitudes al servicio configurado, no una garantía de que todos los endpoints compatibles implementen todos los modelos, voces o formatos.

## Probar entrada y salida {#test}

1. Elige **Probar entrada por API**, concede permiso de micrófono, habla y después **Detener grabación**. Comprueba la transcripción devuelta.
2. Elige **Probar reproducción** para escuchar la muestra; **Detener muestra** la finaliza. Guarda antes una voz modificada.

**Probar entrada por API** aparece mientras un proveedor de voz se encarga del dictado, y le envía el audio. No envía ningún mensaje a la conversación. El proveedor puede cobrar por estas pruebas.

## Dictar un mensaje {#dictate}

1. Mantén activada **Entrada de voz del prompt** en **Voz** (está activada por defecto).
2. En **Más acciones**, marca **Modo de dictado** (marcar cualquiera de los modos de voz cambia directamente a él y muestra su botón junto a **Más acciones**).
3. Usa el mismo micrófono del cuadro de mensaje, junto a **Más acciones**, para proyectos locales y remotos guardados. Tócalo para empezar a dictar con las manos libres y vuelve a tocarlo para parar, o mantenlo pulsado, habla y suelta; con el foco en él, la barra espaciadora e Intro hacen lo mismo. `Mod+Shift+D` ([Dictar](shortcuts.md#renderer-defaults)) funciona igual desde cualquier punto de la conversación y activa el **Modo de dictado**. Concede acceso al micrófono si se solicita. `Escape` cancela; también cambiar de conversación, salir de la ventana o cerrar el cuadro de mensaje. Con **Dictado de Windows**, haz clic en el botón o pulsa el atajo una vez en lugar de mantenerlo pulsado. Con **Hex (local)** o el reconocimiento de voz de un teléfono, una línea sobre el cuadro de mensaje muestra las últimas palabras mientras hablas; el texto entra en el borrador al parar. Con un proveedor de voz no aparece nada antes de parar. En un ordenador lento, la línea de Hex deja de actualizarse; la grabación se transcribe entera igualmente.
4. Revisa el texto. Solo sustituye la selección original si el borrador y la selección no han cambiado. Si han cambiado, elige **Insertar la transcripción** en modo normal o **Descartar la transcripción** antes de volver a dictar. Para enviar de inmediato, pulsa tu tecla de envío o elige **Enviar** mientras CodeNomad escucha: el texto se añade al borrador y el mensaje se envía. Si no se puede insertar, no se envía nada. En los demás casos, el dictado nunca envía el mensaje.

Las grabaciones locales de Hex se detienen a los 120 segundos. Las grabaciones por API se detienen automáticamente al alcanzar el límite de tamaño de la solicitud (unos 49 segundos para captura WAV en escritorio, o hasta 120 segundos dentro del límite de tamaño del navegador) y se transcriben automáticamente.

### Elegir un motor en este dispositivo {#desktop-dictation}

En **Configuración → Voz → Dictado** de la aplicación de escritorio o Android, abre la lista **Dictado**. Ofrece los proveedores registrados que transcriben, **Hex (local)** una vez activado, el dictado del dispositivo (**Dictado de Windows** en Windows, **Sistema** en Android) y la elección actual. Este y **Hex (local)** se aplican a todos los proyectos de este dispositivo; el proveedor elegido se guarda además en el servidor, para sus otros clientes. Mientras no elijas, el dictado usa el servicio de transcripción del servidor, o el dictado del dispositivo si no lo hay.

**Dictado de Windows**, en Windows, y **Sistema**, en teléfonos con Android 12 o posterior y reconocimiento de voz en el dispositivo, son la entrada de voz del propio dispositivo.

- **Windows:** haz clic en el micrófono del cuadro de mensaje. CodeNomad coloca el cursor en el cuadro y abre la escritura por voz de Windows (Windows + H), que muestra su propia barra, escribe allí el texto y gestiona la parada y el idioma. Usa el [reconocimiento de voz en línea](https://support.microsoft.com/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc-fec94565-c4bd-329d-e59a-af033fa5689f): tu voz se envía a Microsoft.
- **Android:** toca el micrófono para empezar y otra vez para parar, o mantenlo pulsado y suelta, para obtener el texto. No hace falta clave de API y el audio se queda en el teléfono. Escucha en el idioma de la aplicación o, en su defecto, en el del sistema. Si el teléfono no tiene ese idioma, el dictado falla y, en Android 13 o posterior, se pide al teléfono que lo descargue; vuelve a intentarlo cuando esté instalado.

- Si el motor guardado no está disponible, elige aquí **Hex (local)**, si se ofrece, o un proveedor de voz. En los Mac Intel o con una versión anterior a macOS 15, usa un proveedor de voz. Una elección **Sistema** guardada por una aplicación de escritorio anterior cuenta como no disponible.
- Voz muestra qué componentes faltan y el tamaño de descarga de cada uno y del total. Un clic en **Activar Hex** verifica y reutiliza los archivos compatibles, descarga lo que falta y selecciona Hex cuando está listo. Sigue el progreso en Voz. Puedes usar **Cancelar la activación de Hex** y, cuando aparezca, **Reanudar la activación de Hex**. Si falla o se cancela, se mantiene el motor anterior. Abrir Preferencias, seleccionar **Hex (local)** cuando ya está listo o dictar con él no inicia otra descarga.
- Hex se ofrece en equipos compatibles: Windows x64/arm64, Apple Silicon con macOS 15 o posterior y Linux x64/arm64 con glibc 2.36 o posterior y las bibliotecas que requiere Hex. Los Mac Intel y los sistemas Linux con una glibc anterior o con musl no son compatibles. El motor y los modelos se obtienen aparte del instalador de CodeNomad; no hace falta usar la terminal ni una clave de API.

Ubuntu 24.04 cumple el requisito de glibc, mientras que Ubuntu 22.04 no. Hex detecta el idioma hablado entre los [idiomas admitidos por Parakeet](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3), entre ellos el inglés y el francés. Esta lista es independiente del idioma de la aplicación.

Hex carga su modelo en segundo plano al iniciar la grabación y lo mantiene listo durante tres minutos tras el último dictado.

En una pestaña de proyecto de escritorio, usa el micrófono del editor para proyectos locales o remotos. **Hex (local)** transcribe sin conexión en este dispositivo, incluidos proyectos WSL. Un proveedor de voz recibe la grabación a través del backend del proyecto seleccionado. Revisa el texto en el editor.

## Leer mensajes en voz alta {#playback}

1. Usa **Reproducir mensaje** en un mensaje, o la misma acción en una llamada a herramienta, cuando TTS esté disponible. Sin síntesis de voz en el servidor, Windows y Android leen con la voz del dispositivo.
2. Usa **Detener reproducción** en el mismo control para terminarla; iniciar otra lectura detiene la actual.
3. Cambia la voz, el modo o el formato en **Voz**, o el modelo en **Proveedores → Voz**.

La reproducción usa la proyección de texto de CodeNomad, no una captura narrada: los bytes binarios/de imágenes y los comprobantes de permisos no son contenido de voz. No ejecuta un mensaje ni cambia el modelo OpenCode seleccionado.

## Conversación por voz {#conversation}

En una sesión de un servidor guardado, Gemini Live y OpenAI Realtime se ejecutan en ese servidor con su configuración y claves de proveedor, usando el motor elegido en este dispositivo; cada servidor guardado pide su propio consentimiento.

En la lista **Conversación**, elige un motor. **Gemini Live** y **OpenAI Realtime** aparecen cuando su proveedor tiene una clave y un **Modelo de conversación**:

- **Dictado y reproducción** solo requiere una voz: la [reproducción](#playback) del servidor en un formato compatible o, en su defecto, la voz del dispositivo en Windows y Android. Marca **Modo de conversación** en **Más acciones** y usa el botón de altavoz junto a **Más acciones** para iniciarlo o detenerlo. CodeNomad lee el resumen `spoken` completo de la respuesta en la sesión principal activa. Se aplica a la pestaña del proyecto hasta que lo desmarques o recargues.
- **Gemini Live** usa el proveedor **Gemini** y **OpenAI Realtime** el de **OpenAI**, cada uno con su clave y su **Modelo de conversación**. Opcionalmente define **Voz** y pulsa **Guardar**. Abre la sesión de destino, marca **Modo de conversación** en **Más acciones**, activa el botón de altavoz junto a **Más acciones** y, cuando aparezca el diálogo de consentimiento del proveedor, pulsa **Aceptar y empezar**. Permite el acceso al micrófono.

Si el proveedor deja de estar disponible mientras el aviso sigue abierto, elige **Ajustes de voz** para abrir la tarjeta de conversación.

El modelo de voz puede leer el estado de la sesión fijada al inicio, la última respuesta visible y los errores recientes. No tiene acceso a archivos. Si le pides que envíe una solicitud al agente, la envía directamente como mensaje tuyo, sin confirmación en pantalla. Se mantienen el [modo de permisos de la conversación](permissions.md#conversation-mode) y las preguntas del agente.

El servidor admite una conversación en directo a la vez por usuario autenticado o por dispositivo emparejado con Control remoto. **Detener** finaliza el audio y deja abierta la transcripción. Esta se conserva en memoria hasta que se cierra la ventana; las solicitudes enviadas al agente quedan como mensajes de la sesión. Iniciar otra termina la anterior. La conversación también termina tras dos minutos sin hablar, al cambiar de sesión de destino o al cerrar la ventana. Tras un corte de red, por ejemplo al pasar de wifi a 4G, se reconecta sola y continúa. No hay cambio automático de proveedor.

En OpenAI Realtime, **Interrumpir la respuesta** detiene la reproducción y solicita cancelar la respuesta en curso. En Gemini Live, **Detener reproducción** solo silencia la respuesta en este dispositivo: Gemini puede seguir generándola y enviar solicitudes al agente.

### Hablar en un hilo de Directo {#direct-talk}

Abre un hilo en **Directo**, toca el micrófono del campo de respuesta y habla. Tras un breve silencio, tus palabras se envían al agente exactamente como las dijiste y cada mensaje nuevo del hilo se lee en voz alta; al hablar, la lectura se pausa. Tras un simple ruido se reanuda; tus palabras omiten el resto del mensaje que se está leyendo y los siguientes esperan a que las tuyas se envíen. Vuelve a tocar el micrófono para terminar. Salir del hilo o iniciar otra función de voz, incluida una llamada, también lo termina; las palabras aún no enviadas quedan en el campo de respuesta del hilo. `Escape` descarta primero las palabras aún no enviadas y después detiene la lectura. Con la escritura por voz de Windows, mira más abajo.

No interviene ningún motor de conversación. Tu [motor de dictado](#desktop-dictation) recoge tus palabras, como en el cuadro de mensaje; con el dictado **Sistema**, un teléfono necesita Android 13 o posterior. Los mensajes se leen con la voz de [reproducción](#playback) del servidor o, si el servidor no tiene ninguna, con la voz del dispositivo en Windows y Android. Si nada puede recoger tus palabras, se abren los ajustes de Voz.

Con **Dictado de Windows**, el micrófono coloca el cursor en el campo de respuesta y abre la escritura por voz de Windows, que escribe ahí tus palabras: pulsa Intro para enviarlas y cierra la escritura por voz desde su propia barra. Los mensajes nuevos se siguen leyendo en voz alta. El sonido de un altavoz puede acabar escrito en el campo, así que usa mejor auriculares; no se lee nada nuevo mientras el campo tenga texto sin enviar.

### Llamar desde Directo {#direct-call}

En **Directo**, elige **Iniciar una llamada de voz** para atender tus hilos por voz: el asistente te dice lo que está pendiente, anuncia los mensajes nuevos sin interrumpirte y envía las respuestas que dictas, sin confirmación en pantalla. La llamada usa el motor de conversación elegido o, si está seleccionado **Dictado y reproducción**, el proveedor que tenga clave API. Continúa aunque cambies de pestaña o cierres **Directo**, hasta que elijas **Colgar** o se alcance uno de los límites anteriores. También puede rellenar el formulario de pregunta de un agente: hace las preguntas una a una y envía tus elecciones cuando las confirmas. En la aplicación de Android, la pantalla permanece encendida durante la llamada; bloquear el teléfono o cambiar de aplicación la pausa.

También llega a tus otras conversaciones: pide el estado, la última respuesta o los errores recientes, o dicta una petición, que se envía sin confirmación en pantalla. «Él» o «ella» se refiere a la conversación abierta en pantalla, y la llamada la sigue cuando abres otra; si no hay ninguna abierta, nombra la conversación. Cada conversación mantiene su modo de permisos y la llamada no puede aprobar permisos. En lugar de los datos de la sesión, Google u OpenAI recibe los títulos y mensajes de tus hilos directos y los títulos, carpetas, estados, últimas respuestas y errores recientes de tus conversaciones; la aplicación te pide antes tu consentimiento. Con un servidor que no ofrezca esto, la llamada solo cubre los hilos directos.

## Flujo de datos y privacidad {#privacy}

**Hex (local)** conserva el audio en el dispositivo y no cambia al proveedor de API. Con **Dictado de Windows**, la escritura por voz de Windows envía tu voz al servicio en línea de Microsoft y CodeNomad no graba nada; con **Sistema** en Android, el audio se queda en el teléfono. Con un proveedor de voz, el audio del micrófono pasa por el servidor de CodeNomad al endpoint de transcripción configurado. El texto seleccionado para síntesis viaja por ese servidor al endpoint TTS configurado; el audio devuelto se reproduce en el cliente. Las claves API permanecen en el servidor.

Con **Gemini Live** u **OpenAI Realtime**, Google u OpenAI recibe el audio del micrófono, el nombre del proyecto, la rama, el árbol de trabajo, el título y el estado de la sesión. El proveedor también puede recibir el texto de la última respuesta visible del agente y los errores recientes. El uso puede facturarse a tu cuenta con el proveedor elegido.

Usa un proveedor al que confíes lo que dictas, lees o compartes. Las credenciales de OpenCode no autorizan automáticamente los servicios de voz. Consulta [Seguridad](security.md) antes de exponer un servidor a otros usuarios.
