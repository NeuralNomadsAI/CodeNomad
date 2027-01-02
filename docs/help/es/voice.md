# Dictado, reproducción y conversación de voz

Habla en lugar de escribir, escucha las respuestas en voz alta o conversa con un asistente de voz. Sin clave API, las aplicaciones de escritorio y móviles pueden leer en voz alta con la voz del propio dispositivo y, en Windows y Android, dictar con su reconocimiento de voz. Algunos navegadores también pueden dictar. Para hablar con un agente en un hilo o en una llamada, consulta [Directo](direct.md#talk).

## Configurar la voz {#configure}

Un proveedor de voz es un servicio que escribe tus palabras, lee texto en voz alta o conversa.

1. Abre **Configuración → Proveedores**, despliega **Voz**, elige **OpenAI**, **Gemini** o **Servicio compatible** y pulsa **Conectar**.
2. Escribe la **Clave API**. Un servicio compatible pide además un nombre, una URL base y los modelos. Elige **Continuar**.
3. En **Configuración → Voz**, elige qué usar en **Dictado**, **Reproducción** y **Conversación**.

**OpenAI** hace las tres cosas. **Gemini** solo conversa. Un servicio compatible es cualquier otro servicio con una API de voz compatible con la de OpenAI.

### Detalles y límites {#provider-details}

- Los proveedores y las claves se guardan en el servidor CodeNomad, así que los comparten todas las aplicaciones conectadas a él. No hace falta tener un proyecto abierto.
- Una clave guardada no se vuelve a mostrar; deja el campo en blanco para conservarla. Una clave solo funciona con la **URL base** con la que se guardó: si cambias la URL, vuelve a escribir la clave.
- El servidor también puede usar la variable `OPENAI_API_KEY`. Envía esa clave solo a la dirección de `OPENAI_BASE_URL`, o a OpenAI cuando esa variable no está definida.
- Valores predeterminados de OpenAI: `gpt-transcribe` para transcribir, `gpt-realtime-2.1-mini` para leer en voz alta, voz `alloy`. **Conversación** necesita un **Modelo de conversación**; al conectar se sugiere uno.
- En un servicio compatible, deja en blanco el modelo de las funciones que no admita. Los modelos de voz `gpt-realtime-*` usan `realtime`; los demás usan `audio/speech`.
- Un servicio compatible no admite necesariamente todos los modelos, voces o formatos.

## Probar la entrada y la salida {#test}

- **Probar entrada por API**: habla, pulsa **Detener grabación** y revisa el texto. No se envía nada a un agente.
- **Probar reproducción**: escucha una muestra. Guarda antes una voz cambiada.

El proveedor puede cobrar por estas pruebas.

## Dictar un prompt {#dictate}

1. En una conversación, abre **Más acciones** y marca **Modo de dictado**. Aparece un micrófono al lado.
2. Tócalo para empezar y vuelve a tocarlo para parar, o mantenlo pulsado mientras hablas. `Ctrl+Shift+D` (`Cmd+Shift+D` en macOS) hace lo mismo.
3. Revisa el texto y envíalo. El dictado no lo envía por ti, salvo que pulses tu tecla de envío mientras todavía está escuchando.

Pulsa **Esc** para cancelar. Cambiar de conversación o salir de la ventana también cancela la grabación, mientras que el **Modo de dictado** permanece seleccionado entre conversaciones, pestañas y reinicios hasta que lo desactives. En un navegador, el micrófono necesita [HTTPS](mobile.md#secure-context).

### Detalles y límites {#dictate-details}

- **Entrada de voz del prompt**, en **Configuración → Voz** (activada de forma predeterminada), controla si se ofrece el dictado.
- Si editas el borrador mientras se están escribiendo las palabras, elige **Insertar la transcripción** o **Descartar la transcripción**.
- Con Hex o con el reconocimiento de voz de un teléfono o de un navegador, las últimas palabras aparecen sobre el campo de mensaje mientras hablas.
- Una grabación se detiene a los 120 segundos, o a los 49 segundos aproximadamente cuando se usa un proveedor de voz en las aplicaciones de escritorio o móviles.

### Elegir un motor en este dispositivo {#desktop-dictation}

En **Configuración → Voz → Dictado** de la aplicación de escritorio o de Android, o en un navegador con reconocimiento de voz, elige quién escribe tus palabras. Hasta que elijas, se usa el proveedor del servidor, o el dictado propio del dispositivo o del navegador si no hay ninguno.

| Motor | Adónde va tu voz |
| --- | --- |
| Un proveedor de voz | A través del servidor CodeNomad a ese servicio. |
| **Hex (local)**, en equipos | Se queda en este equipo. |
| **Dictado de Windows** | Al [reconocimiento de voz en línea de Microsoft](https://support.microsoft.com/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc-fec94565-c4bd-329d-e59a-af033fa5689f). |
| **Sistema**, en Android 12 o posterior con reconocimiento en el dispositivo | Se queda en el teléfono. |
| **Sistema**, en un navegador con reconocimiento de voz | Al servicio de voz del navegador o del sistema. |

En las aplicaciones de escritorio y móviles, OpenAI puede mostrar tus palabras mientras hablas: en **Configuración → Proveedores**, escribe `gpt-live-transcribe` como **Modelo de transcripción**. Cada minuto cuesta más que con `gpt-transcribe`, y tu voz se envía mientras hablas, aunque luego canceles.

**Sistema** necesita un navegador con reconocimiento de voz (`SpeechRecognition`), como Chrome, Edge o Safari. Firefox no lo tiene: usa el proveedor del servidor.

Hex funciona sin conexión. Elige **Activar Hex** tras comprobar el tamaño de descarga indicado. Puedes cancelar la activación y reanudarla.

#### Detalles y límites {#engine-details}

- Hex necesita Windows (x64 o arm64), macOS 15 o posterior en Apple silicon, o Linux (x64 o arm64) con glibc 2.36 o posterior, como Ubuntu 24.04. Detecta [el idioma que hablas](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3), sea cual sea el idioma de la aplicación, y permanece cargado durante tres minutos.
- **Dictado de Windows**: haz clic una vez en el micrófono. Windows muestra su propia barra y se encarga de parar y del idioma.
- **Sistema** escucha en el idioma de la aplicación o en el del teléfono o el navegador. Si falta el idioma en un teléfono, se pide a Android 13 o posterior que lo descargue; vuelve a intentarlo cuando esté instalado.
- Si tu motor guardado no está disponible, elige otro.

## Escuchar los mensajes {#playback}

Elige **Reproducir mensaje** en una respuesta del agente, y **Detener reproducción** para terminar.

La lectura la hace el proveedor del servidor, cuando puede. Si no, las aplicaciones de escritorio y móviles usan la voz del dispositivo. Para usar siempre la voz del dispositivo, elige **Sistema** en **Configuración → Voz → Reproducción**. En Linux, esa voz es [espeak-ng](https://github.com/espeak-ng/espeak-ng): instálalo antes, por ejemplo con `sudo apt install espeak-ng`. Para que la voz y el dictado del sistema sigan la configuración del sistema o del navegador en lugar del idioma de la interfaz, activa **Configuración → Avanzado → Usar la configuración regional del sistema**.

Con un proveedor también puedes ajustar la **Voz**, el **Modo de reproducción** (**En streaming**, el predeterminado, empieza según llega el audio; **Con búfer** espera a tenerlo todo) y el **Formato de salida** (MP3, el predeterminado, WAV, Opus o AAC).

## Conversación de voz {#conversation}

Habla sobre la conversación en la que estás. Elige una modalidad en **Configuración → Voz → Conversación**:

- **Dictado y reproducción**: tú dictas y se te lee un breve resumen hablado de cada respuesta. Solo necesita una voz de reproducción.
- **Gemini Live** u **OpenAI Realtime**: un asistente en vivo escucha y responde. Necesita la clave de ese proveedor y un **Modelo de conversación**.

Después, en la conversación:

1. Abre **Más acciones** y marca **Modo de conversación**. Permanece seleccionado entre conversaciones, pestañas y reinicios hasta que lo desactives.
2. Usa el botón que aparece junto a **Más acciones** para empezar.
3. Con un asistente en vivo, elige **Aceptar y empezar** y permite el micrófono.

El asistente en vivo conoce el estado de la conversación, su última respuesta y los errores recientes, pero no puede leer tus archivos. Envía tus peticiones al agente sin pedirte que las confirmes. El [modo de permisos](permissions.md#conversation-mode) sigue aplicándose.

### Detalles y límites {#conversation-details}

- Una conversación en vivo avisa cuando el agente termina, falla o espera un permiso o una respuesta a una pregunta. Termina tras dos minutos sin voz (en pausa mientras el agente trabaja, hasta 15 minutos sin voz), cuando cambias de conversación o de pestaña, o cuando cierras la ventana. Tras un corte de red o un error temporal del proveedor, se reconecta sola.
- La aplicación guarda en memoria un breve resumen de la llamada anterior hasta 45 minutos dentro de la misma conversación (nunca en disco; se borra al cambiar de conversación o cerrar la aplicación).
- Una sola conversación en vivo a la vez por usuario o dispositivo emparejado. Empezar una termina la otra.
- **Interrumpir la respuesta** (OpenAI) cancela la contestación. **Detener reproducción** (Gemini) solo la silencia aquí: Gemini puede continuar y seguir enviando peticiones.
- En un servidor remoto guardado se usan los proveedores de ese servidor, y cada servidor pide tu consentimiento.

### Hablar en un hilo de Directo {#direct-talk}

Consulta [Hablar con un agente](direct.md#talk).

### Llamar desde Directo {#direct-call}

Consulta [Llamar para repasar tus hilos](direct.md#voice-call).

## Flujo de datos y privacidad {#privacy}

- Dictado: consulta [adónde va tu voz](#desktop-dictation) con cada motor.
- Reproducción: el texto va a través del servidor CodeNomad al proveedor, salvo que lo lea el dispositivo.
- Conversación en vivo: Google u OpenAI reciben tu audio, el nombre del proyecto, la rama, el worktree, el título y el estado de la conversación y, posiblemente, la última respuesta y los errores recientes. Para las llamadas, consulta [Directo](direct.md#voice-call-details).

Las claves API se quedan en el servidor. Los proveedores pueden cobrar en tu cuenta. Consulta [Seguridad](security.md) antes de dar acceso a tu servidor a otras personas.
