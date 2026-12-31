# Vistas previas web y SideCars

Mira tu aplicación web junto a la conversación, deja que los agentes la prueben y abre tus propias herramientas web como pestañas.

## Abrir una vista previa web {#session-browser}

1. En la cabecera de una conversación, elige **Abrir vista previa web**.
2. Escribe una dirección `http` o `https` en **URL de vista previa** y elige **Ir**.
3. Si un enlace o botón abre una página en la misma vista previa, elige **Volver** para regresar a la anterior. **Cerrar vista previa** te devuelve a la conversación. Al abrirla de nuevo, se recarga la misma dirección.

En la aplicación de escritorio, **Ventana flotante** y **Acoplar en la conversación** mueven la misma página sin recargarla. Cerrar la ventana cierra la vista previa. Guarda lo que no hayas enviado antes de recargar la página o cerrar la vista previa o su pestaña.

CodeNomad Web mantiene abiertas en segundo plano las cuatro vistas previas más recientes. Las páginas anteriores pueden volver a cargarse al regresar. **Volver** y **Adelante** también pueden recargar la página actual.

### Elegir dónde abrir los enlaces {#links}

En las aplicaciones instaladas, haz clic o toca un enlace web o de archivo de una conversación para abrirlo en CodeNomad. Ctrl+clic (Cmd+clic en Mac) o el botón central lo abre fuera. Para invertir las acciones, activa **Configuración → General → Abrir los enlaces fuera de CodeNomad de forma predeterminada**. Haz clic derecho o mantén pulsado para elegir dónde abrirlo o copiar el enlace. En iPhone y iPad, un archivo se abre fuera mediante el menú de compartir.

En CodeNomad Web, el navegador gestiona el clic y el clic derecho en los enlaces web. Este ajuste no tiene efecto aquí.

En la vista previa, `localhost` corresponde al equipo del proyecto; en tu navegador, al dispositivo que usas. Para acceder al equipo del proyecto, pega la dirección en **URL de vista previa**.

### Señalar lo que hay que cambiar {#preview-comments}

En el escritorio y en un navegador, activa **Modo de comentarios**, selecciona un elemento, escribe tu nota y elige **Agregar comentario**. Se añade a tu borrador.

### Cambiar el tamaño de pantalla {#templates}

En el escritorio y en un navegador, **Tamaño del viewport** ofrece:

- **Viewport adaptable**: todo el espacio disponible
- **Viewport de escritorio (1440 x 900)**
- **Viewport de tablet (768 x 1024)** y **Tablet horizontal (1024 x 768)**
- **Viewport móvil (390 x 844)** y **Móvil horizontal (844 x 390)**

En la aplicación de escritorio, los tamaños móviles además hacen que la página crea que está en un teléfono, y al cambiar a ellos o desde ellos se recarga. En un navegador solo cambia el tamaño. No se simulan los teclados ni las barras del sistema del teléfono.

### Detalles y límites {#preview-details}

- Si una notificación de CodeNomad oculta la vista previa, ciérrala para volver a ver la página.
- En un proyecto de otro servidor, `localhost` se refiere a ese servidor, incluso con reenvío de puertos. Ahí los service workers están desactivados.
- En el ordenador, Android, iPhone y iPad, los sitios públicos se cargan directamente en tu dispositivo. La barra de direcciones se actualiza al cambiar de sitio.
- En Android, iPhone y iPad, las ventanas de inicio de sesión se abren a pantalla completa, de una en una. Si cambias de pestaña antes de que se abra la ventana, esta puede responder a la página aunque sus animaciones estén en pausa. La verás al volver si sigue abierta. La barra muestra la dirección del sitio o la del proyecto para sus propias páginas. Cierra la ventana para volver a la página. Los enlaces normales a una pestaña nueva se quedan en la vista previa.
- En la aplicación de escritorio, las vistas previas comparten los inicios de sesión y el almacenamiento de los sitios entre proyectos y conversaciones. Cerrar sesión en un sitio desde una la cierra en las demás.
- Desde otro dispositivo, el botón de vista previa abre la página que la aplicación CodeNomad muestra para esta conversación en el equipo del servidor, si hay una. La página se carga por separado: lo que escribes en un lado no aparece en el otro, y los inicios de sesión no la acompañan.
- Las direcciones con usuario o contraseña se rechazan. La cámara, el micrófono, la geolocalización y las notificaciones están bloqueados. Las descargas del escritorio van a tu carpeta de Descargas sin sobrescribir archivos.
- En un navegador, un sitio que no permite mostrarse dentro de otra página hay que abrirlo en su propia pestaña.
- En Linux, la vista previa de escritorio necesita una ventana X11, no Wayland.
- Desde un dispositivo emparejado, las vistas previas funcionan mientras **Vistas previas web** esté activado en **Configuración → Acceso remoto → Control remoto** en el equipo anfitrión. Está activado de forma predeterminada. Mantén en privado la dirección interna de una vista previa. Si está desactivado, la vista previa lo indica y **Acceso remoto** abre el ajuste.

## Qué pueden hacer los agentes {#signins-automation}

Pide a un agente que pruebe tu aplicación, por ejemplo: «Abre http://localhost:3000 y revisa el formulario de registro». Usa la vista previa de su conversación, aunque tú estés trabajando en otro sitio. Necesita la aplicación de escritorio, Android, iPhone o iPad con el proyecto abierto y las herramientas de navegador de OpenCode (2.6.7 o posterior).

| Acción del agente | Windows | macOS y Linux | Android, iPhone y iPad |
| --- | --- | --- | --- |
| Abrir páginas, leerlas, elegir en listas desplegables | Sí | Sí | Sí |
| Rellenar o vaciar campos de texto | Sí | Sí | Sí |
| Capturar la vista previa en la posición de desplazamiento actual | Sí | Sí | Sí |
| Hacer clic, pasar el puntero y desplazarse | Sí | Sí | Sí |
| Pulsar teclas | Sí | No | No |
| Leer los mensajes de consola y de red | Sí | No | No |
| Adjuntar archivos a un formulario | Sí | No | No |
| Ejecutar JavaScript | Sí, salvo en las páginas propias de otro servidor | No | No |

- En Android, iPhone y iPad, los clics y el desplazamiento se simulan mediante script: los menús que solo se abren con `:hover` de CSS siguen cerrados y algunas páginas ignoran esos clics. Los marcos de otro sitio quedan fuera de alcance.
- Un adjunto sale del equipo que ejecuta OpenCode: hasta 8 archivos y 5 MiB en total, con permiso para leerlos.
- Para conservar la página y el formulario actuales, pide al agente que muestre la vista previa sin indicar una dirección.
- Puedes seguir escribiendo en otra pestaña mientras el agente hace clic, se desplaza por la página o toma una captura. En Mac, puedes dejar una ventana flotante sobre CodeNomad. Si se agota el tiempo de espera, revisa la página antes de volver a intentarlo: la acción puede haberse realizado.
- Las animaciones de una vista previa oculta pueden detenerse entre las acciones del agente. Mantén la vista previa en pantalla para verlas sin interrupciones. En el móvil o la tableta, cambiar de aplicación también puede pausar la vista previa.
- En el escritorio, las ventanas emergentes de un sitio y las páginas adicionales que abre un agente tienen sus propias ventanas, hasta ocho por conversación. En un proyecto de otro servidor, esto vale también para los sitios públicos. En las páginas propias de ese servidor, un sitio puede abrir una ventana de inicio de sesión, pero el agente permanece en la página principal. Los SideCars mantienen una sola vista.
- En el escritorio, una ventana emergente puede responder a una vista previa oculta sin interrumpir lo que escribes. Vuelve a la vista previa para ver las ventanas que sigan abiertas.
- En Windows y Linux, si un sitio te pide que confirmes una acción del agente, vuelve a esa pestaña para responder en la vista previa.
- Un agente usa la vista previa de la pestaña desde la que enviaste tu último mensaje. Si no, prefiere la que tienes delante, después la que ya usa y, por último, la del equipo que ejecuta CodeNomad.
- Puedes pedir una página en otro equipo o teléfono, por ejemplo en tu PC mientras escribes desde el teléfono, o al revés. Ese dispositivo debe tener el proyecto abierto en CodeNomad. La página se abre allí en la vista previa de esta conversación, sin cambiar la conversación en pantalla.

## Registrar un SideCar {#register-sidecar}

Un SideCar es una herramienta web que ejecutas tú, como un editor o un terminal, y que CodeNomad abre en una pestaña.

1. Inicia la herramienta en el equipo que ejecuta CodeNomad, escuchando en `127.0.0.1` y un puerto.
2. Abre **Configuración → SideCars**, o elige **SideCars** en **Explorar** en una pestaña vacía. Escribe el **Nombre** y el **Puerto**.
3. Ajusta el **Protocolo**: **HTTPS** viene seleccionado, así que elige **HTTP** para una herramienta sencilla. Ajusta el **Modo de prefijo**.
4. Elige **Añadir SideCar** y después **Abrir vista previa**. Más tarde, ábrelo desde el [lanzador de pestañas nuevas](projects.md#new-instance-launcher) o desde **Pestañas recientes**.

Añade solo herramientas en cuyo código confíes. Un SideCar no está aislado: su página puede usar CodeNomad con tu acceso ya autenticado. En la aplicación de escritorio, una herramienta del mismo equipo con **HTTP** y **Quitar prefijo** se abre en su propia dirección, sin ese acceso.

| Modo de prefijo | Lo que recibe la herramienta para `/sidecars/<id>/path` |
| --- | --- |
| **Quitar prefijo** (predeterminado) | `/path` |
| **Conservar prefijo** | `/sidecars/<id>/path`. Configura la ruta base de la herramienta para que coincida. |

### Detalles y límites {#sidecar-details}

- CodeNomad no inicia ni detiene la herramienta. Quitar el SideCar o cerrar su pestaña la deja en ejecución.
- Si no se puede acceder a ella, comprueba el proceso y el puerto. Si la página carga sin estilos o sin actualizaciones en vivo, comprueba la ruta base y el modo de prefijo, y elige **Editar**.
- Para usar SideCars desde otros dispositivos, activa **Abrir SideCars por HTTPS** y usa un [navegador emparejado por HTTPS directo](remote-control.md#direct-https). El [Control remoto](remote-control.md#remote-surface) los bloquea.
- Usa **Servidor** en **Configuración → SideCars** para gestionar los de otro servidor. Se abren en pestañas aisladas, sin acceso a CodeNomad.
- CodeNomad nunca envía sus propias cookies de sesión a la herramienta. Las vistas previas y los SideCars no pueden apuntar a los puertos del propio CodeNomad.

## Ejemplo con OpenVSCode Server {#openvscode}

1. Ejecuta el editor en el equipo que ejecuta CodeNomad, en una shell de Linux o macOS:

```sh
docker run -it --init -p 127.0.0.1:8000:3000 -v "${HOME}:${HOME}:cached" -e HOME=${HOME} gitpod/openvscode-server --server-base-path /sidecars/vscode
```

2. Añade un SideCar con **Nombre** `VSCode`, **Puerto** `8000`, **HTTP** y **Conservar prefijo**.

La ruta base tiene que ser `/sidecars/vscode`, como en el comando. Este comando da al editor toda tu carpeta personal; monta una más pequeña si te basta.

## Ejemplo con el terminal ttyd {#ttyd}

1. Inicia un terminal en el equipo que ejecuta CodeNomad:

```sh
ttyd --interface 127.0.0.1 --writable --check-origin zsh
```

2. Añade un SideCar con **Nombre** `Terminal`, **Puerto** `7681`, **HTTP** y **Quitar prefijo**.

El terminal tiene los permisos de la cuenta que inició ttyd, y cualquier programa de ese equipo puede conectarse a él. Deja `--check-origin`: sin él, una página web abierta en ese equipo también podría conectarse. Usa otra shell si no tienes `zsh`, y protege tu acceso a CodeNomad.
