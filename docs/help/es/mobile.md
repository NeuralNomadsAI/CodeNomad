# Aplicaciones móviles y acceso desde el navegador

Sigue tus conversaciones, responde a los agentes y envía peticiones desde tu teléfono. Tus proyectos y los agentes se quedan en tu equipo o servidor, que debe estar encendido con CodeNomad en ejecución.

## Aplicación de Android {#android-app}

1. Descarga el APK `arm64` firmado desde las [descargas](download.md) e instálalo. Necesita Android 8.0 o posterior.
2. [Emparéjalo](#connect) con tu equipo.

La aplicación [se actualiza sola](updates.md#desktop-update). Algunos teléfonos, como los Xiaomi con HyperOS, te piden confirmar cada actualización en el instalador de Android.

## Aplicación para iPhone y iPad {#ios-app}

La aplicación no está en el App Store: se instala con una herramienta de instalación manual (sideloading). Necesita iOS 16 o posterior.

1. En una versión publicada de CodeNomad, descarga `CodeNomad-ios-<version>-unsigned.ipa`.
2. Instálalo con una herramienta como Sideloadly, que lo firma con tu cuenta de Apple. Con una cuenta gratuita, repítelo cada 7 días.
3. Activa el [modo de desarrollador](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device) en el dispositivo, abre la aplicación y [emparéjala](#connect).

Para actualizar, la aplicación comprueba en el canal elegido las versiones más nuevas con este IPA y abre la página de la versión para que instales el archivo más nuevo del mismo modo.

El dictado, la reproducción, la voz en vivo y las [llamadas de voz](direct.md#voice-call) funcionan en las dos aplicaciones.

## Conectar desde un teléfono o una tableta {#connect}

1. En tu equipo, abre **Configuración → Acceso remoto → Control remoto** y elige **Iniciar control remoto**.
2. En la aplicación del teléfono, escanea el código QR con el botón que hay junto a **Dirección o enlace del servidor**, o pega ahí el enlace. En un navegador, escanea el código con la cámara y abre el enlace en el navegador que vayas a seguir usando.

Para conectarte por tu propia red, usa el [HTTPS directo](remote-control.md#direct-https). Si pierdes el emparejamiento, [vuelve a emparejar](remote-control.md#re-pair).

## Añadir CodeNomad a la pantalla de inicio {#install-pwa}

Para usar un navegador como una aplicación, abre CodeNomad por HTTPS y añádelo a la pantalla de inicio. En Safari, usa **Compartir → Añadir a pantalla de inicio**. Si el acceso directo pide emparejar, hazlo desde él.

Así es también como se reciben los [avisos en el teléfono](settings.md#notifications): desde la aplicación web instalada o un navegador compatible, por HTTPS, en un dispositivo emparejado. Los avisos nunca muestran el texto de los mensajes. Las aplicaciones de Android e iOS solo avisan mientras están conectadas.

### Contexto seguro y certificados {#secure-context}

Un navegador necesita HTTPS de confianza, que coincida con el nombre o la dirección IP exactos, para usar el micrófono y otras funciones. Con un [certificado generado por CodeNomad](remote-access.md#generated-certificates), instala su autoridad de certificación en el teléfono. No desactives las comprobaciones de certificados.

## Trabajar con diseños táctiles {#touch-layout}

- **Panel izquierdo** y **Panel derecho** abren la navegación y las herramientas sobre la conversación, de uno en uno.
- Las acciones que no caben pasan a menús.
- En teléfonos, tabletas en vertical y pantallas estrechas, las pestañas de proyecto pasan a un selector desplegable arriba, conservando **+** y las acciones de pestaña.
- Enviar no vuelve a abrir el teclado en pantalla. Toca el campo de mensaje para escribir de nuevo.
- Mientras un agente trabaja, [**Más acciones**](conversations.md#follow-ups) te permite poner tu mensaje en cola o intervenir.

## Límites de funciones y conectividad {#limits}

| | Aplicación de Android | Aplicación para iPhone y iPad | Navegador móvil |
| --- | --- | --- | --- |
| [Vista previa web](browser-sidecars.md#session-browser) | Sí | Sí | Sí, con límites |
| Dictado | Proveedor o **Sistema** | Proveedor | Proveedor o **Sistema**, por HTTPS |
| Notificaciones | Solo en la aplicación | En la aplicación | Avisos en el teléfono posibles |

- Nada funciona sin conexión: mantén el equipo [activo](settings.md#keep-computer-awake) y CodeNomad en ejecución. Puedes cerrar su ventana. [Detener el servidor](desktop.md#windows-tabs) corta el acceso.
- Los archivos que adjuntas salen del teléfono. Los archivos del proyecto se leen en el equipo.
- Con **Restaurar el estado anterior** activado, al recargar la misma pestaña del navegador recuperas tus proyectos, borradores y posiciones de lectura. Una pestaña nueva empieza vacía.
- Si se pierde la conexión, comprueba si una acción se realizó antes de repetirla.
