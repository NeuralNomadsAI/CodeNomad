# Instalar CodeNomad

Instala la aplicación, comprueba que OpenCode está listo y abre tu primera carpeta. Descarga el archivo para tu sistema desde [Descargar](download.md).

**¿Solo quieres el servidor y su interfaz web?** Ve directamente a [Servidor independiente](server.md).

## Instala la aplicación {#desktop-downloads}

| Tu sistema | Qué hacer |
| --- | --- |
| Windows | Ejecuta el instalador. |
| macOS | Extrae el archivo y abre `CodeNomad.app`. Si macOS la bloquea, consulta [problemas al abrir la aplicación](troubleshooting.md#desktop-launch). |
| Linux | [Haz ejecutable la AppImage](#linux-install) y ejecútala. |
| Android | [Instala el APK](mobile.md#android-app) y emparéjalo con un equipo que ejecute CodeNomad. |
| iPhone, iPad | Necesitas iOS 16 o posterior. [Instala la aplicación manualmente](mobile.md#ios-app) y emparéjala del mismo modo. |

En Windows, macOS y Linux, la aplicación incluye su servidor CodeNomad y no necesita Node.js ni npm. OpenCode y Git se instalan aparte. Las [vistas previas web y las acciones de los agentes en el navegador](browser-sidecars.md#signins-automation) varían de un sistema a otro.

## Instalar en Linux {#linux-install}

En la carpeta de la descarga, con su procesador (`x64` o `arm64`) y su versión reales:

```sh
chmod +x CodeNomad-linux-x64-<version>.AppImage
./CodeNomad-linux-x64-<version>.AppImage
```

Sin FUSE, ejecútala así:

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Si hay errores de pantalla o de FUSE, consulta [Gráficos y FUSE en Linux](troubleshooting.md#linux-graphics).

## Primer inicio {#first-launch}

1. **Comprueba OpenCode.** Abre **Configuración → OpenCode**. Si falta OpenCode, elige **Instalar e iniciar OpenCode**. Si el tuyo es anterior a 2.6.7, usa la actualización o el reemplazo que se ofrece ahí.
2. **Instala Git** si no lo tienes (consulta [lo que necesitas](#requirements)).
3. **Conecta un proveedor de modelos** en **Configuración → Proveedores**: consulta [conectar un proveedor](providers.md#connect).
4. **Abre una carpeta.** En la pestaña vacía, en **Explorar**, elige **Este equipo**, selecciona la carpeta de tu proyecto y elige **Abrir**.

Después elige **Nueva sesión** para empezar una [conversación](conversations.md).

Si una carpeta no se abre porque OpenCode es demasiado antiguo, elige **Abrir Configuración de OpenCode**, actualiza y pulsa **Reintentar**. Para elegir otra instalación o reiniciar el servicio de OpenCode, consulta [Configurar OpenCode](opencode.md).

## Lo que necesitas {#requirements}

- **OpenCode 2.6.7 o posterior**, en el equipo que tiene tus carpetas. Las [versiones](opencode.md#versions) más nuevas también sirven.
- **Git**, en ese mismo equipo y en su `PATH`, para los worktrees, los cambios y los commits. CodeNomad no lo incluye. Sin él puedes seguir [hablando con los agentes](projects.md#initialize-git).

Para instalar Git en Windows, usa [Git for Windows](https://gitforwindows.org/) y permite su uso desde la línea de comandos y otros programas. Una copia instalada solo dentro de WSL no cuenta. En macOS y Linux, sigue [las instrucciones de Git](https://git-scm.com/downloads).

En Windows, después de instalar Git o de cambiar `PATH`, elige **Configuración → Info → Solución de problemas → Reiniciar servidor**. En macOS y Linux, un Git instalado en una carpeta que ya está en `PATH` no necesita reinicio; después de cambiar `PATH`, elige **Detener servidor** en el mismo lugar, cierra la sesión del equipo, vuelve a iniciarla y abre CodeNomad.

Para compilar CodeNomad tú mismo, consulta [Compilar desde el código fuente](support.md#build-from-source).

## Usa un navegador {#browser-install}

En un servidor sin la aplicación de escritorio, ejecuta el [servidor independiente](server.md), con OpenCode y Git en el mismo equipo. Para acceder desde otro dispositivo a un equipo que ejecuta CodeNomad, usa el [Control remoto](remote-control.md) o el [acceso directo](remote-access.md).

## Actualizar desde CodeNomad 1.x {#upgrade-v1}

CodeNomad 2 recupera tus pestañas y ajustes de escritorio sin borrar tus datos. En Windows, el instalador cierra la 1.x si está abierta y la sustituye, junto con sus accesos directos: guarda antes tu trabajo. Si usabas una 1.x portátil, borra tú su carpeta cuando CodeNomad 2 funcione.

Si vienes de 2.0.x, lee [Actualizar desde CodeNomad 2.0.x](updates.md#from-2-0).
