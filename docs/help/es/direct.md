# Directo

En Directo los agentes te escriben mensajes cortos y preguntas, para que no tengas que leer conversaciones enteras. Responde escribiendo o hablando, en CodeNomad o desde Telegram, Discord o Slack.

## Leer tus hilos {#threads}

Abre **Directo** desde la barra superior, o desde su menú en una pantalla estrecha. En teléfonos, Directo ocupa toda la pantalla para cambiar entre hilos sin volver a la vista de código. Cada hilo pertenece a una conversación. El campo de búsqueda filtra por agente, título, carpeta del proyecto o último mensaje, y **Requiere respuesta** muestra cuántos hilos esperan una pregunta o decisión. Dentro de un hilo, un contador junto a **Volver** indica los mensajes sin leer en otros hilos, y el botón del encabezado abre la conversación del hilo.

## Empezar un hilo {#start-thread}

Pídeselo al agente en su conversación, por ejemplo: «Envíame tus resultados por Directo». El hilo aparece entonces en **Directo**. Las preguntas que el agente te hace con un formulario también aparecen ahí.

## Responder {#reply}

Abre el hilo, escribe tu respuesta y pulsa Intro. Le llega al agente aunque esté trabajando: las herramientas compatibles en curso pasan a segundo plano sin cancelarse para que responda primero en Directo antes de continuar. También puedes elegir una de las respuestas que ofrece o rellenar su formulario de preguntas.

Para enviar imágenes o archivos, pégalos, arrástralos o usa el clip: hasta 10 archivos y 20 MiB en total.

Los permisos no se aprueban desde un hilo: [apruébalos en la conversación](permissions.md#permission-decisions).

### Detalles y límites {#reply-details}

- Si un mensaje muestra **Error**, elige **Reintentar**. Si no aparece ese botón, vuelve a adjuntar los archivos y envía el mensaje de nuevo.
- CodeNomad conserva hasta 128 hilos y 200 mensajes por hilo. Los más antiguos se eliminan.
- Para recibir avisos en el teléfono, activa **Mensajes directos** en [Notificaciones push](settings.md#notifications).

## Hablar con un agente {#talk}

Abre un hilo, toca **Hablar con el agente** y habla. Tras un breve silencio, tus palabras se envían tal como las dijiste. Los nuevos mensajes del agente se leen en voz alta, y si hablas la lectura se pausa. Toca de nuevo para parar. Salir del hilo también lo detiene.

No hay ningún asistente de voz entre tú y el agente. Se usan tu [motor de dictado](voice.md#desktop-dictation) y tu [voz de reproducción](voice.md#playback).

### Detalles y límites {#talk-details}

- En un teléfono, el dictado del **Sistema** en un hilo necesita Android 13 o posterior, y no funciona en un navegador.
- Con **Dictado de Windows**, Windows escribe tus palabras en el campo de respuesta: pulsa Intro para enviarlas. Usa auriculares, o lo que suene por el altavoz podría escribirse también. No se lee nada nuevo mientras el campo tenga texto sin enviar.
- **Esc** descarta las palabras aún no enviadas y después detiene la lectura.

## Llamar para repasar tus hilos {#voice-call}

Elige **Iniciar una llamada de voz**. El asistente de voz te dice qué está pendiente, anuncia los mensajes nuevos y envía tus respuestas habladas. Puede rellenar contigo un formulario de preguntas y envía tus elecciones cuando las confirmas.

La llamada también llega a tus demás conversaciones: pregunta por su estado, su última respuesta o sus errores recientes, o dales un encargo. Si dices «esta», el asistente entiende que te refieres a la conversación abierta en pantalla.

El asistente envía mensajes sin pedirte confirmación. No puede aprobar permisos.

La llamada necesita **Gemini Live** u **OpenAI Realtime**, [configurados en Voz](voice.md#conversation). Sigue activa aunque cambies de pestaña o cierres **Directo**, hasta que elijas **Colgar**.

### Detalles y límites {#voice-call-details}

- La llamada avisa de nuevos mensajes directos y de cuando una conversación seguida termina, falla o espera un permiso. Termina tras dos minutos sin voz (en pausa mientras un agente seguido trabaja, hasta 15 minutos sin voz). Empezar otra conversación de voz la termina.
- La aplicación guarda en memoria un breve resumen de la llamada anterior hasta 45 minutos en el mismo servidor (nunca en disco; se borra al cambiar de servidor o cerrar la aplicación).
- Mientras CodeNomad está en pantalla, una llamada la mantiene encendida (un navegador puede negarse). En la aplicación para iPhone y iPad, la llamada sigue con la pantalla bloqueada. En la aplicación de Android, bloquear el teléfono o cambiar de aplicación pausa la llamada.
- Google u OpenAI reciben tu audio, tus hilos directos y sus mensajes, y los títulos, carpetas, estados, últimas respuestas y errores recientes de tus conversaciones. La aplicación te pide antes tu consentimiento, y puede que se te cobre en tu cuenta.

## Responder desde Telegram, Discord o Slack {#chat-apps}

Vincula un hilo a una aplicación de chat para recibir ahí sus mensajes y responder desde cualquier lugar. Tu equipo debe seguir encendido con CodeNomad en ejecución; su ventana puede estar cerrada. No hace falta una dirección pública ni abrir puertos.

En ese equipo o en un [dispositivo emparejado](remote-control.md#start-and-pair):

1. Abre **Configuración → Chat** y despliega [Telegram](#telegram), [Discord](#discord) o [Slack](#slack).
2. Crea el bot, pega su token y elige **Verificar y guardar**.
3. Elige **Crear código de vinculación** y envía el código al bot.
4. En **Hilos de Directo vinculados**, escoge un **Hilo de Directo** y elige **Vincular hilo**. **Enviar prueba** lo comprueba.

Para enviar automáticamente los hilos nuevos a tu chat o canal predeterminado, activa **Reflejar automáticamente nuevos hilos directos** en **Avanzado** y elige ahí ese chat.

### Telegram {#telegram}

Elige **Abrir BotFather** y crea un bot con `/newbot`. Usa un bot solo para este CodeNomad. Para vincularlo, escanea el código QR, elige **Abrir en Telegram** o envía `/pair <CODE>` desde tu propia cuenta. **Crear tema dedicado de Telegram** da a cada hilo su propio tema.

### Discord {#discord}

Elige **Abrir Discord Developer Portal** y crea un bot. Envía `!pair <CODE>` en un mensaje directo o en un canal privado con él.

### Slack {#slack}

Elige **Abrir Slack Apps** y crea una aplicación con Socket Mode activado. Pega el **Token del bot (xoxb-)** y el **Token de aplicación (xapp-)**. Envía `pair <CODE>` en un mensaje directo con la aplicación. **Crear hilo dedicado de Slack** da a cada hilo de CodeNomad su propio hilo de Slack.

### Responder allí {#chat-answers}

Responde al mensaje del agente o toca sus botones. Si el bot no sabe a qué hilo te refieres, responde a uno de sus mensajes (en Slack, dentro del hilo del agente). Los bots solo admiten texto.

Un formulario de preguntas se hace pregunta a pregunta. Para escribir tu propia respuesta, responde al mensaje de la pregunta, o elige **Otra respuesta…** y después envíala. Algunos formularios, como los que tienen campos condicionales, hay que contestarlos en CodeNomad. Los permisos y las decisiones de Misiones pendientes solo se contestan en CodeNomad.

### Detalles y límites {#chat-limits}

- Un código de vinculación sirve una vez, durante diez minutos y con diez intentos. Solo se acepta la cuenta que lo usó.
- Los tokens están protegidos por el cifrado de Windows o el Llavero de macOS. En Linux, están en un archivo que solo tu usuario puede leer.
- Para cortar el acceso al momento, abre **Avanzado** y elige **Desvincular**, **Eliminar bot** o, en Slack, **Eliminar app**.
