# Instalar CodeNomad

Instala la aplicación de escritorio con `codenomad-rs`, usa un [cliente móvil](mobile.md) con un host activo o ejecuta el [servidor autónomo](server.md). OpenCode gestiona el servicio compartido y el historial.

## Descargas de escritorio {#desktop-downloads}

1. Abre [la página de descarga](download.md) o [las versiones en GitHub](https://github.com/NeuralNomadsAI/CodeNomad/releases).
2. Elige el paquete que corresponda a tu sistema operativo y procesador.
3. Ejecuta el instalador, extrae el archivo o haz ejecutable la AppImage y, después, inicia CodeNomad.

| Plataforma | Paquete | Arquitecturas | Notas de la plataforma |
| --- | --- | --- | --- |
| Windows | Instalador (`CodeNomad-windows-x64-<version>-setup.exe`) | x64 | Windows 10 o posterior; las vistas previas integradas usan WebView2. |
| macOS | Archivo (`CodeNomad-macos-<arch>-<version>.app.tar.gz`) | Apple Silicon (`arm64`), Intel (`x64`) | Extrae `CodeNomad.app`; las vistas previas integradas usan WKWebView (almacenes por perfil en macOS 14+). |
| Linux | AppImage (`CodeNomad-linux-<arch>-<version>.AppImage`) | x64, arm64 | Compilado en Ubuntu 22.04 (`x64`, glibc 2.35+) y Ubuntu 24.04 (`arm64`, glibc 2.39+); requiere controladores Vulkan/OpenGL y WebKitGTK 4.1 para las vistas previas integradas. |
| Android | APK firmado (`CodeNomad-android-arm64-<version>.apk`) | arm64 | Android 8.0 (API 26) o posterior; cliente remoto que se conecta a un anfitrión de CodeNomad en ejecución (consulta [Acceso móvil](mobile.md#android-app)). |
| iPhone, iPad | Aplicación sin firmar (`CodeNomad-ios-<version>-unsigned.ipa`) | arm64 | iOS 16 o posterior; se instala con una herramienta externa que la firma con tu cuenta de Apple; cliente remoto (consulta [Acceso móvil](mobile.md#ios-app)). |

Las versiones de escritorio incluyen la aplicación de escritorio nativa, el backend nativo `codenomad-rs` y el paquete de navegador WebAssembly, por lo que no se requiere ninguna instalación de Node.js ni npm para ejecutarlas. Git no está incluido. La automatización nativa del navegador por agentes es compatible en escritorio en Windows, macOS y Linux; macOS y Linux usan vistas previas WebKit con límites de densidad y entrada propios del motor. En Linux, las vistas previas integradas requieren una ventana X11; las ventanas nativas de Wayland no son compatibles. Consulta las [vistas previas del navegador](browser-sidecars.md#signins-automation).

Si una descarga verificada se bloquea al iniciarse, consulta la [solución de problemas de la plataforma](troubleshooting.md#desktop-launch). Nunca ejecutes un archivo de origen no fiable solo para eludir una advertencia.

## Instalar en Linux {#linux-install}

Desde la carpeta que contiene la AppImage descargada, sustituye la arquitectura (`x64` o `arm64`) y la versión por las reales:

```sh
chmod +x CodeNomad-linux-x64-<version>.AppImage
./CodeNomad-linux-x64-<version>.AppImage
```

Si FUSE no está disponible, usa el modo de extracción y ejecución de la AppImage:

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Para problemas con controladores gráficos de Linux o al iniciar con FUSE, consulta [Gráficos de Linux y FUSE](troubleshooting.md#linux-graphics).

## Requisitos {#requirements}

| Requisito | Dónde debe estar disponible | Requisito actual |
| --- | --- | --- |
| CLI de OpenCode | Equipo de ejecución seleccionado, incluida la distribución WSL seleccionada cuando corresponda | Mínimo **2.4.2**; **2.5.1** es la versión recomendada/verificada. Las versiones más nuevas o personalizadas pasan una validación de contratos en lugar de prohibirse por no haberse probado. |
| Git | `PATH` de la cuenta del backend de CodeNomad | Necesario para la identidad del repositorio, las operaciones Git y los worktrees. No está incluido con CodeNomad. |
| Carpeta del espacio de trabajo | Disco accesible para el backend | Una carpeta física abierta explícitamente, no una carpeta local del dispositivo deducida por un navegador remoto o un teléfono. |
| Cadena de herramientas de compilación *(solo compilaciones desde el código fuente)* | Equipo de compilación | Rust `1.99.1`, Git y el Bun integrado de OpenCode fijado en `.opencode-bun` para los scripts de empaquetado y ayuda; consulta [Compilar desde el código fuente](support.md#build-from-source). Las versiones de escritorio, los binarios independientes `codenomad-rs` y las compilaciones desde el código fuente no requieren Node.js ni npm. |

En Windows, instala [Git for Windows](https://gitforwindows.org/) con el acceso desde la línea de comandos/aplicaciones de terceros activado. Basta con una instalación por usuario en la que este pueda escribir. En macOS/Linux, sigue las [instrucciones de Git para tu plataforma](https://git-scm.com/downloads).

Después de cambiar `PATH`, sal completamente de la aplicación de escritorio y vuelve a iniciarla, o reinicia el backend independiente con la cuenta prevista. Recargar un navegador no actualiza el entorno del backend. Que Git esté disponible solo dentro de WSL no satisface el requisito de Git de un backend de Windows.

Sin Git, aún puedes abrir una carpeta física y usar conversaciones limitadas al directorio, incluso pedir ayuda de instalación al agente. Las operaciones de repositorio/worktree siguen sin estar disponibles; el acceso a las sesiones permanece limitado a esa carpeta exacta. El equipo de ejecución del agente puede ser distinto del equipo del backend, así que instala Git para el backend, no solo para el shell del agente.

## Seleccionar OpenCode en el primer inicio {#first-launch}

1. Durante la configuración inicial, elige un ejecutable compatible existente o usa la acción de instalación de OpenCode ofrecida.
2. Verifica el estado del entorno de ejecución antes de abrir un proyecto.
3. Vuelve a **Configuración → OpenCode** para gestionar por separado el ejecutable, la instalación y el servicio compartido.

CodeNomad prefiere ejecutables compatibles presentes en `PATH` y admite seleccionar explícitamente un ejecutable. Si `PATH` inicia un OpenCode anterior, la configuración ofrece reemplazar, previa confirmación, un OpenCode 1.x instalado con npm, o instalar OpenCode 2 para CodeNomad junto a una instalación hecha de otra forma, que nunca modifica; consulta la [configuración de OpenCode](opencode.md#select-cli). Instalar/actualizar una CLI no reinicia silenciosamente un servicio compartido que ya esté en ejecución. Consulta la [configuración de OpenCode](opencode.md) para conocer las consecuencias de reiniciar/recargar, WSL y el entorno de las sesiones.

## Usar un navegador en su lugar {#browser-install}

Instala Git y OpenCode en el host y sigue la [guía de inicio del servidor](server.md) para el ejecutable `codenomad-rs` y su interfaz WebAssembly en `public/`. En el host usa la URL HTTP de bucle local indicada; en otro dispositivo, un enlace de emparejamiento por túnel o HTTPS directo. Deja el servidor en marcha durante el uso.

Para puertos, direcciones de escucha y TLS, consulta [acceso directo](remote-access.md). Para emparejar un dispositivo sin abrir puertos entrantes, usa [Control remoto](remote-control.md). Para los comandos de desarrollo y empaquetado, consulta [compilaciones desde el código fuente](support.md#build-from-source).

## Actualizar desde CodeNomad 1.x {#upgrade-v1}

CodeNomad 2.0 importa tus pestañas y configuración existentes sin borrar datos de usuario, migra automáticamente las Misiones a v3 y actualiza los complementos integrados de OpenCode al conectar. En Windows, el instalador 2.0 reemplaza limpiamente una instalación 1.x y sus accesos directos; elimina manualmente cualquier archivo portable 1.x cuando 2.0 esté funcionando.
