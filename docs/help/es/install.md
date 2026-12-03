# Instalar CodeNomad

Instala la aplicación de escritorio nativa (`codenomad-rune` con su backend `codenomad-rs` integrado), la aplicación remota nativa de Android o ejecuta el [servidor independiente](server.md) (`codenomad-rs`). En todos los casos, OpenCode es propietario del servicio nativo compartido y del historial.

## Descargas de escritorio {#desktop-downloads}

1. Abre [la página de descarga](download.md) o [las versiones en GitHub](https://github.com/NeuralNomadsAI/CodeNomad/releases).
2. Elige el paquete que corresponda a tu sistema operativo y procesador.
3. Ejecuta el instalador, extrae el archivo o haz ejecutable la AppImage y, después, inicia CodeNomad.

| Plataforma | Paquete | Arquitecturas | Notas de la plataforma |
| --- | --- | --- | --- |
| Windows | Instalador (`CodeNomad-Rune-windows-x64-<version>-setup.exe`) | x64 | Windows 10 o posterior; las vistas previas integradas usan WebView2. |
| macOS | Archivo (`CodeNomad-Rune-macos-<arch>-<version>.app.tar.gz`) | Apple Silicon (`arm64`), Intel (`x64`) | Extrae `CodeNomad Rune.app`; las vistas previas integradas usan WKWebView (almacenes por perfil en macOS 14+). |
| Linux | AppImage (`CodeNomad-Rune-linux-<arch>-<version>.AppImage`) | x64, arm64 | Compilado en Ubuntu 22.04 (`x64`, glibc 2.35+) y Ubuntu 24.04 (`arm64`, glibc 2.39+); requiere controladores Vulkan/OpenGL y WebKitGTK 4.1 para las vistas previas integradas. |
| Android | APK firmado (`CodeNomad-Rune-android-arm64-<version>.apk`) | arm64 | Android 8.0 (API 26) o posterior; cliente remoto que se conecta a un anfitrión de CodeNomad en ejecución (consulta [Móvil y PWA](mobile.md)). |
| iPhone, iPad | Aplicación sin firmar (`CodeNomad-Rune-ios-<version>-unsigned.ipa`), solo en versiones preliminares | arm64 | iOS 16 o posterior; se instala con una herramienta externa que la firma con tu cuenta de Apple; cliente remoto (consulta [Móvil y PWA](mobile.md#ios-app)). |

Las versiones de escritorio incluyen la aplicación de escritorio nativa, el backend nativo `codenomad-rs` y el paquete de navegador WebAssembly, por lo que no se requiere ninguna instalación de Node.js ni npm para ejecutarlas. Git no está incluido. La automatización nativa del navegador por agentes es compatible en escritorio en Windows, macOS y Linux; macOS y Linux usan vistas previas WebKit con límites de densidad y entrada propios del motor; consulta las [vistas previas del navegador](browser-sidecars.md#signins-automation).

Si una descarga verificada se bloquea al iniciarse, consulta la [solución de problemas de la plataforma](troubleshooting.md#desktop-launch). Nunca ejecutes un archivo de origen no fiable solo para eludir una advertencia.

## Instalar en Linux {#linux-install}

Desde la carpeta que contiene la AppImage descargada, sustituye la arquitectura (`x64` o `arm64`) y la versión por las reales:

```sh
chmod +x CodeNomad-Rune-linux-x64-<version>.AppImage
./CodeNomad-Rune-linux-x64-<version>.AppImage
```

Si FUSE no está disponible, usa el modo de extracción y ejecución de la AppImage:

```sh
./CodeNomad-Rune-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Para problemas con controladores gráficos de Linux o al iniciar con FUSE, consulta [Gráficos de Linux y FUSE](troubleshooting.md#linux-graphics).

## Requisitos {#requirements}

| Requisito | Dónde debe estar disponible | Requisito actual |
| --- | --- | --- |
| CLI de OpenCode | Equipo de ejecución seleccionado, incluida la distribución WSL seleccionada cuando corresponda | Mínimo **2.4.2**; **2.4.3** es la versión recomendada/verificada. Las versiones más nuevas o personalizadas pasan una validación de contratos en lugar de prohibirse por no haberse probado. |
| Git | `PATH` de la cuenta del backend de CodeNomad | Necesario para la identidad del repositorio, las operaciones Git y los worktrees. No está incluido con CodeNomad. |
| Carpeta del espacio de trabajo | Disco accesible para el backend | Una carpeta física abierta explícitamente, no una carpeta local del dispositivo deducida por un navegador remoto o un teléfono. |
| Cadena de herramientas de compilación *(solo compilaciones desde el código fuente)* | Equipo de compilación | Rust `1.99.1`, Git y la versión de Node.js fijada en `.node-version` para los scripts de empaquetado y ayuda; consulta [Compilar desde el código fuente](support.md#build-from-source). Las versiones de escritorio y los binarios independientes `codenomad-rs` no requieren Node.js ni npm. |

En Windows, instala [Git for Windows](https://gitforwindows.org/) con el acceso desde la línea de comandos/aplicaciones de terceros activado. Basta con una instalación por usuario en la que este pueda escribir. En macOS/Linux, sigue las [instrucciones de Git para tu plataforma](https://git-scm.com/downloads).

Después de cambiar `PATH`, sal completamente de la aplicación de escritorio y vuelve a iniciarla, o reinicia el backend independiente con la cuenta prevista. Recargar un navegador no actualiza el entorno del backend. Que Git esté disponible solo dentro de WSL no satisface el requisito de Git de un backend de Windows.

Sin Git, aún puedes abrir una carpeta física y usar conversaciones limitadas al directorio, incluso pedir ayuda de instalación al agente. Las operaciones de repositorio/worktree siguen sin estar disponibles; el acceso a las sesiones permanece limitado a esa carpeta exacta. El equipo de ejecución del agente puede ser distinto del equipo del backend, así que instala Git para el backend, no solo para el shell del agente.

## Seleccionar OpenCode en el primer inicio {#first-launch}

1. Durante la configuración inicial, elige un ejecutable compatible existente o usa la acción de instalación de OpenCode ofrecida.
2. Verifica el estado del entorno de ejecución antes de abrir un proyecto.
3. Vuelve a **Preferencias → OpenCode** para gestionar por separado el ejecutable, la instalación y el servicio compartido.

CodeNomad prefiere ejecutables compatibles presentes en `PATH` y admite seleccionar explícitamente un ejecutable. Si `PATH` inicia un OpenCode anterior, la configuración ofrece reemplazar, previa confirmación, un OpenCode 1.x instalado con npm, o instalar OpenCode 2 para CodeNomad junto a una instalación hecha de otra forma, que nunca modifica; consulta la [configuración de OpenCode](opencode.md#select-cli). Instalar/actualizar una CLI no reinicia silenciosamente un servicio compartido que ya esté en ejecución. Consulta la [configuración de OpenCode](opencode.md) para conocer las consecuencias de reiniciar/recargar, WSL y el entorno de las sesiones.

## Usar un navegador en su lugar {#browser-install}

Instala Git y OpenCode en el equipo servidor, prepara el binario de servidor `codenomad-rs` y su paquete `public/` de interfaz WebAssembly y sigue los [procedimientos de inicio del servidor](server.md). Conéctate con la dirección indicada, la autenticación configurada y un certificado de confianza. Un navegador/PWA o la aplicación de Android necesita un backend activo; no es una copia sin conexión de tus proyectos.

Para puertos, direcciones de escucha y TLS, consulta [acceso directo](remote-access.md). Para emparejar un dispositivo sin abrir puertos entrantes, usa [Control remoto](remote-control.md). Para los comandos de desarrollo y empaquetado, consulta [compilaciones desde el código fuente](support.md#build-from-source).
