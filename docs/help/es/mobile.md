# Aplicaciones móviles y acceso desde el navegador

Continúa desde la aplicación de Android o iPhone/iPad o desde un navegador móvil. Los proyectos y los agentes siguen en el anfitrión conectado.

## Aplicación de Android {#android-app}

1. Descarga e instala el APK de Android `arm64` firmado desde las versiones publicadas de CodeNomad.
2. Para emparejar, pega el enlace del host en **Dirección o enlace del servidor** o escanea su código QR con el botón junto al campo. El botón QR también funciona al volver a emparejar.
3. Para actualizar, abre **Configuración → Info → Actualizaciones** (o sigue la notificación de actualización en la aplicación) y elige **Instalar y reiniciar** cuando haya una versión firmada más reciente. La primera vez, permite que CodeNomad instale aplicaciones cuando Android lo pida; en Android 12 y posteriores, las siguientes actualizaciones se instalan normalmente sin confirmación. Algunos teléfonos, como los Xiaomi con HyperOS, abren en su lugar el instalador de Android, que pide confirmar cada actualización. La aplicación se cierra al instalarse la actualización; vuelve a abrirla.

Adjuntar archivos a los mensajes y guardar descargas o informes de diagnóstico utiliza el selector de archivos nativo de Android (Storage Access Framework). Las vistas previas web se abren en un Android WebView integrado. El dictado, la lectura en voz alta, las conversaciones de voz en directo y las [llamadas de voz](voice.md) funcionan en la aplicación de Android. Las notificaciones del sistema no están disponibles; las notificaciones en la aplicación y el historial siguen disponibles.

## Aplicación para iPhone y iPad {#ios-app}

1. Desde una versión de CodeNomad, descarga el archivo sin firmar `CodeNomad-ios-<version>-unsigned.ipa`.
2. Instálalo con una herramienta de instalación externa como Sideloadly, que lo firma con tu cuenta de Apple. Con una cuenta gratuita, vuelve a firmarlo e instalarlo cada 7 días; instala las versiones nuevas de la misma forma. En iOS 16 y posteriores, activa el [modo de desarrollador](https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device) antes de abrirla por primera vez.
3. Para emparejar, pega el enlace de emparejamiento del anfitrión en **Dirección o enlace del servidor** y toca **Conectar**, o escanea su código QR con el botón junto al campo. El botón QR también funciona al volver a emparejar.

Al adjuntar un archivo o guardar una descarga o un informe se abre el selector del sistema. Instala un IPA más reciente para actualizar y lee las notificaciones en la aplicación. El dictado, la lectura en voz alta, las conversaciones de voz en directo y las [llamadas de voz](voice.md) funcionan en la aplicación. Usa un navegador compatible para vistas previas web.

## Conectarse desde un teléfono o tableta {#connect}

Los servidores guardados están disponibles en **Explorar** en una pestaña vacía y en **Configuración → Servidores**. [Restaurar pestañas remotas](projects.md#restore-remote-tabs).

1. En el anfitrión, abre **Configuración** → **Acceso remoto** → **Control remoto**. Elige **Iniciar control remoto** o [habilita el acceso directo](remote-access.md#enable-direct-access), selecciona una **Dirección HTTPS** accesible en **Emparejamiento HTTPS directo** y elige **Crear enlace de emparejamiento HTTPS**.
2. En la aplicación Android o iOS, usa el escáner situado junto a **Dirección o enlace del servidor**, o pega el enlace en ese campo. Para usar el navegador, escanea el QR con la cámara o abre el enlace en el navegador que vayas a seguir usando.

El acceso directo requiere enrutamiento y HTTPS en la dirección seleccionada. Para un certificado generado en una dirección de LAN o Tailscale, CodeNomad lo verifica mediante el enlace o código QR de emparejamiento. En un navegador, establece primero la confianza del certificado. Si borras los datos del sitio o cambias de perfil del navegador, [empareja de nuevo](remote-control.md#re-pair).

Para añadir otro dispositivo, puedes [solicitar acceso desde uno emparejado](remote-control.md#add-device-from-paired-one).

## Añadir CodeNomad a la pantalla de inicio {#install-pwa}

1. Abre la URL de CodeNomad con HTTPS de confianza en el navegador móvil.
2. Añade un acceso directo a la pantalla de inicio si el navegador ofrece esa opción. En Safari para iPhone o iPad, usa **Compartir → Añadir a pantalla de inicio**.
3. Abre el acceso directo y empareja allí si usa un almacenamiento separado.

El acceso directo abre el sitio en el navegador y sigue usando el servidor conectado. Para quitar el acceso al dispositivo, [revócalo en el host](remote-control.md#paired-devices).

### Contexto seguro y certificados {#secure-context}

Usa HTTPS de confianza para la dirección exacta. El micrófono requiere un contexto seguro. Si usas una [CA local generada](remote-access.md#generated-certificates), importa su certificado en el almacén de confianza del cliente.

Mantén activadas la autenticación y la verificación TLS.

## Trabajar con disposiciones táctiles {#touch-layout}

Usa los controles **Panel izquierdo** y **Panel derecho** para abrir la navegación y las herramientas. En disposiciones estrechas, los paneles se superponen a la conversación en lugar de imponer un lienzo de anchura de escritorio; abrir un panel flotante cierra el otro. Elegir una sesión en el panel flotante de sesiones lo cierra para mostrar tu elección, incluso la sesión ya mostrada; **Atrás** y **Adelante** lo mantienen abierto. Las acciones de la barra de pestañas de proyecto y de la cabecera de conversación pasan a sus menús de desbordamiento cuando falta espacio.

El editor de mensajes mantiene Agente, Modelo y Razonamiento en su pie. El tamaño del campo se calcula a partir de la altura de la conversación sin el teclado en pantalla. Al abrirse el teclado, el campo puede reducirse temporalmente para dejar espacio a los controles y mensajes, sin cambiar la proporción de altura guardada. Los borradores largos se pueden seguir desplazando. En dispositivos solo táctiles, enviar no vuelve a abrir el teclado en pantalla, para que puedas leer la respuesta; toca el editor para continuar. Mientras una sesión se ejecuta, el menú **Más acciones** del editor ofrece **Poner mensaje en cola** o **Intervenir ahora**, lo que no haga tu envío normal, sin necesitar un atajo de teclado físico. Abrir una interrupción compacta temporalmente el editor sin cambiar su altura guardada ni su borrador. Responde permisos/preguntas en el panel superior, manteniendo accesible su pie de acciones. Consulta [Conversaciones](conversations.md) y [Permisos](permissions.md).

## Límites de capacidades y conectividad {#limits}

| Capacidad | Aplicación de Android | Navegador móvil |
| --- | --- | --- |
| Proyectos, conversaciones, archivos y permisos | Operan en el equipo del backend conectado. Adjuntar archivos y guardar descargas o diagnósticos usa el selector de archivos nativo de Android (Storage Access Framework); las referencias del proyecto se resuelven en el anfitrión. | Operan en el equipo del backend conectado, sujetos a sus controles de acceso. Los adjuntos del dispositivo se suben desde el teléfono; las referencias del proyecto se resuelven en el anfitrión. |
| Emparejamiento y actualizaciones | Escáner QR integrado junto a **Dirección o enlace del servidor**; actualizaciones APK firmadas en **Configuración → Info → Actualizaciones → Instalar y reiniciar**. | Emparejamiento por cámara del sistema o enlace; las actualizaciones de interfaz se sirven desde el anfitrión conectado. |
| Vista previa de navegador | Vista previa integrada en Android WebView (sin herramientas de automatización de escritorio ni preajustes de viewport). | Iframe alternativo del navegador (solo dimensiones; sin capacidades nativas de navegador invitado). |
| Contenido de SideCar y WebSockets | Solo en el bucle local del anfitrión. | En el bucle local del anfitrión o por HTTPS directo si se [activa en el anfitrión](browser-sidecars.md#register-sidecar). |
| Voz y notificaciones del sistema | Las funciones de voz funcionan; el dictado usa un proveedor de voz o, a partir de Android 12 con reconocimiento de voz en el dispositivo, **Sistema**. Las notificaciones del sistema no están disponibles; las notificaciones en la aplicación y el historial siguen funcionando. | El micrófono, el portapapeles y las notificaciones dependen de la compatibilidad del navegador y del sistema operativo, del contexto seguro y de los permisos del usuario. |
| Ventanas nativas de escritorio y trabajo sin conexión | Sin backend local, ventanas de escritorio ni espacio de trabajo sin conexión; los proyectos, credenciales y ejecución de agentes permanecen en el anfitrión. | Un acceso directo en la pantalla de inicio abre el mismo sitio en el navegador. Los espacios de trabajo y la ejecución de agentes requieren una conexión con el host. |

Mantén accesible el backend y comprueba el resultado de una acción antes de repetirla. Cerrar la ventana de escritorio o el navegador mantiene activo el servidor de CodeNomad en segundo plano; **Archivo → Salir por completo** o **Configuración → Info → Detener servidor** detiene el servidor de escritorio y deja sin conexión el control remoto hasta el próximo inicio.

Cada pestaña del navegador restaura proyectos, conversaciones, borradores y posiciones de desplazamiento al recargarse. Una pestaña nueva del navegador abre una pestaña de proyecto vacía. Para desactivarlo, usa **Configuración → General → Restaurar el estado anterior**.
