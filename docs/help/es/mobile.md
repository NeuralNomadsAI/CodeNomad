# Aplicaciones móviles y acceso desde el navegador

Continúa desde la aplicación de Android o iPhone/iPad o desde un navegador móvil. Los proyectos y los agentes siguen en el anfitrión conectado.

## Aplicación de Android {#android-app}

1. Descarga e instala el APK de Android `arm64` firmado desde las versiones publicadas de CodeNomad.
2. Para emparejar, pega un enlace del anfitrión en **Dirección o enlace del servidor** o pulsa el botón de al lado para escanear el QR de emparejamiento.
3. Para actualizar, abre **Configuración → Info → Actualizaciones** (o sigue la notificación de actualización en la aplicación) y elige **Instalar y reiniciar** cuando haya una versión firmada más reciente. La primera vez, permite que CodeNomad instale aplicaciones cuando Android lo pida; en Android 12 y posteriores, las siguientes actualizaciones se instalan normalmente sin confirmación. Algunos teléfonos, como los Xiaomi con HyperOS, abren en su lugar el instalador de Android, que pide confirmar cada actualización. La aplicación se cierra al instalarse la actualización; vuelve a abrirla.

Adjuntar archivos a los mensajes y guardar descargas o informes de diagnóstico utiliza el selector de archivos nativo de Android (Storage Access Framework). Las vistas previas web y los SideCars se abren en un Android WebView integrado. Las funciones de voz (dictado, reproducción y conversación de voz en directo) y las notificaciones del sistema no están disponibles en la aplicación de Android; las notificaciones en la aplicación y el historial siguen disponibles.

## Aplicación para iPhone y iPad {#ios-app}

1. Desde una versión de CodeNomad Rune, descarga el archivo sin firmar `CodeNomad-Rune-ios-<version>-unsigned.ipa`.
2. Instálalo con una herramienta de instalación externa como Sideloadly, que lo firma con tu cuenta de Apple. Con una cuenta gratuita, vuelve a firmarlo e instalarlo cada 7 días; instala las versiones nuevas de la misma forma. En iOS 16 y posteriores, activa el [modo de desarrollador](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device) antes de abrirla por primera vez.
3. Para emparejar, pega un enlace del anfitrión en **Dirección o enlace del servidor**.

Al adjuntar un archivo o guardar una descarga o un informe se abre el selector del sistema. Pega los enlaces de emparejamiento en **Dirección o enlace del servidor**, instala un IPA más reciente para actualizar y lee las notificaciones en la aplicación. Usa un navegador compatible para vistas previas web o funciones de voz.

## Conectarse desde un teléfono o tableta {#connect}

Los servidores guardados están disponibles en **Explorar** en una pestaña vacía y en **Configuración → Servidores**. [Restaurar pestañas remotas](projects.md#restore-remote-tabs).

1. En el anfitrión, abre **Configuración → Acceso remoto → Control remoto** y elige **Iniciar control remoto**.
2. En la aplicación de Android, toca el botón del escáner QR junto a **Dirección o enlace del servidor** para escanear el código QR de emparejamiento. En un navegador móvil, escanea el QR con tu dispositivo y abre el enlace en el navegador que quieras seguir usando.
3. En tu red, configura el [acceso directo](remote-access.md) y usa un [enlace de emparejamiento HTTPS directo](remote-control.md#direct-https). Con una CA local generada, empareja en un navegador que confíe en ella. Para la aplicación nativa, usa un certificado para la dirección anunciada que encadene a una raíz de confianza integrada, o empareja a través del túnel.

HTTPS directo requiere una dirección accesible y un certificado de confianza. Tras emparejar, abre el servidor guardado o la misma dirección HTTPS para reutilizar la credencial guardada. Si falta o caducó, [empareja de nuevo](remote-control.md#re-pair).

## Añadir CodeNomad a la pantalla de inicio {#install-pwa}

1. Abre la URL de CodeNomad con HTTPS de confianza en el navegador móvil.
2. Si el navegador lo ofrece, usa su acción para añadir a la pantalla de inicio o instalar el sitio. En Safari para iPhone o iPad, usa **Compartir → Añadir a pantalla de inicio**.
3. Abre el acceso directo y empareja allí si usa un almacenamiento separado.

El acceso directo abre el sitio en este dispositivo y usa el backend conectado. Para retirar el acceso del dispositivo, [revócalo en el anfitrión](remote-control.md#paired-devices).

### Contexto seguro y certificados {#secure-context}

Usa HTTPS de confianza para la dirección exacta. El micrófono requiere un contexto seguro. Si usas una [CA local generada](remote-access.md#generated-certificates), importa su certificado en el almacén de confianza del cliente.

No desactives la autenticación ni la verificación TLS para arreglar la instalación.

## Trabajar con disposiciones táctiles {#touch-layout}

Usa los controles **Panel izquierdo** y **Panel derecho** para abrir la navegación y las herramientas. En disposiciones estrechas, los paneles se superponen a la conversación en lugar de imponer un lienzo de anchura de escritorio; abrir un panel flotante cierra el otro. Elegir una sesión en el panel flotante de sesiones lo cierra para mostrar tu elección, incluso la sesión ya mostrada; **Atrás** y **Adelante** lo mantienen abierto. Las acciones de la cabecera de conversación pasan al menú de desbordamiento cuando falta espacio.

El editor de mensajes mantiene Agente, Modelo y Razonamiento en su pie. El tamaño del campo se calcula a partir de la altura de la conversación sin el teclado en pantalla. Al abrirse el teclado, el campo puede reducirse temporalmente para dejar espacio a los controles y mensajes, sin cambiar la proporción de altura guardada. Los borradores largos se pueden seguir desplazando. En dispositivos solo táctiles, enviar no vuelve a abrir el teclado en pantalla, para que puedas leer la respuesta; toca el editor para continuar. Mientras una sesión se ejecuta, el menú **Más acciones** del editor ofrece **Poner mensaje en cola** o **Intervenir ahora**, lo que no haga tu envío normal, sin necesitar un atajo de teclado físico. Abrir una interrupción compacta temporalmente el editor sin cambiar su altura guardada ni su borrador. Responde permisos/preguntas en el panel superior, manteniendo accesible su pie de acciones. Consulta [Conversaciones](conversations.md) y [Permisos](permissions.md).

## Límites de capacidades y conectividad {#limits}

| Capacidad | Aplicación de Android | Navegador móvil |
| --- | --- | --- |
| Proyectos, conversaciones, archivos y permisos | Operan en el equipo del backend conectado. Adjuntar archivos y guardar descargas o diagnósticos usa el selector de archivos nativo de Android (Storage Access Framework); las referencias del proyecto se resuelven en el anfitrión. | Operan en el equipo del backend conectado, sujetos a sus controles de acceso. Los adjuntos del dispositivo se suben desde el teléfono; las referencias del proyecto se resuelven en el anfitrión. |
| Emparejamiento y actualizaciones | Escáner QR integrado junto a **Dirección o enlace del servidor**; actualizaciones APK firmadas en **Configuración → Info → Actualizaciones → Instalar y reiniciar**. | Emparejamiento por cámara del sistema o enlace; las actualizaciones de interfaz se sirven desde el anfitrión conectado. |
| Vista previa de navegador | Vista previa integrada en Android WebView (sin herramientas de automatización de escritorio ni preajustes de viewport). | Iframe alternativo del navegador (solo dimensiones; sin capacidades nativas de navegador invitado). |
| Contenido de SideCar y WebSockets | Dependen de la vía de conexión; Control remoto bloquea el proxy de contenido de SideCar y sirve las vistas previas web, con sus WebSockets, mientras el anfitrión las permita. Consulta sus [restricciones exactas](remote-control.md). | Dependen de la vía de conexión; Control remoto bloquea el proxy de contenido de SideCar y sirve las vistas previas web, con sus WebSockets, mientras el anfitrión las permita. Consulta sus [restricciones exactas](remote-control.md). |
| Voz y notificaciones del sistema | Las funciones de voz y las notificaciones del sistema no están disponibles; las notificaciones en la aplicación y el historial siguen funcionando. | El micrófono, el portapapeles y las notificaciones dependen del navegador, el sistema, el contexto seguro y los permisos. |
| Acceso al espacio de trabajo | Usa el anfitrión conectado. | Usa el anfitrión conectado, incluso desde un acceso directo en la pantalla de inicio. |

Mantén accesible el backend y comprueba el resultado de una acción antes de repetirla. Un servidor autónomo sigue activo al cerrar el navegador. Salir de la aplicación de escritorio y su backend deja sin conexión el control remoto hasta el próximo inicio.

Cada pestaña del navegador restaura proyectos, conversaciones, borradores y posiciones de desplazamiento al recargarse. Una pestaña nueva del navegador abre una pestaña de proyecto vacía. Para desactivarlo, usa **Configuración → General → Restaurar el estado anterior**.
