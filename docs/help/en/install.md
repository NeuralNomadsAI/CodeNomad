# Install CodeNomad

Install the app, check that OpenCode is ready and open your first folder. Get the file for your system from [Download](download.md).

**Only want the server and its web interface?** Go straight to [Standalone server](server.md).

## Install the app {#desktop-downloads}

| Your system | What to do |
| --- | --- |
| Windows | Run the installer. |
| macOS | Extract the archive and open `CodeNomad.app`. If macOS blocks it, see [desktop launch problems](troubleshooting.md#desktop-launch). |
| Linux | [Make the AppImage executable](#linux-install), then run it. |
| Android | [Install the APK](mobile.md#android-app), then pair it with a computer that runs CodeNomad. |
| iPhone, iPad | You need iOS 16 or later. [Sideload the app](mobile.md#ios-app), then pair it the same way. |

On Windows, macOS and Linux, the app includes its CodeNomad server and needs no Node.js or npm. OpenCode and Git are installed separately. [Web previews and agent browser actions](browser-sidecars.md#signins-automation) differ from one system to another.

## Install on Linux {#linux-install}

In the folder of your download, with its real processor (`x64` or `arm64`) and version:

```sh
chmod +x CodeNomad-linux-x64-<version>.AppImage
./CodeNomad-linux-x64-<version>.AppImage
```

Without FUSE, run it this way:

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

For display or FUSE errors, see [Linux graphics and FUSE](troubleshooting.md#linux-graphics).

## First launch {#first-launch}

1. **Check OpenCode.** Open **Settings → OpenCode**. If OpenCode is missing, choose **Install and start OpenCode**. If yours is older than 2.6.7, use the update or replacement offered there.
2. **Install Git** if you do not have it (see [what you need](#requirements)).
3. **Connect a model provider** in **Settings → Providers**: see [connect a provider](providers.md#connect).
4. **Open a folder.** In the empty tab, under **Browse**, choose **This computer**, pick your project's folder and choose **Open**.

Then choose **New session** to start a [conversation](conversations.md).

If a folder does not open because OpenCode is too old, choose **Open OpenCode Settings**, update, then **Retry**. To pick a particular installation or restart the OpenCode service, see [OpenCode setup](opencode.md).

## What you need {#requirements}

- **OpenCode 2.6.7 or later**, on the computer that holds your folders. Newer [versions](opencode.md#versions) work too.
- **Git**, on that same computer and in its `PATH`, for worktrees, changes and commits. CodeNomad does not include it. Without it you can still [talk to agents](projects.md#initialize-git).

To install Git on Windows, use [Git for Windows](https://gitforwindows.org/) and allow its use from the command line and other software. A copy installed only inside WSL does not count. On macOS and Linux, follow [Git's instructions](https://git-scm.com/downloads).

On Windows, after installing Git or changing `PATH`, choose **Settings → Info → Troubleshooting → Restart server**. On macOS and Linux, a Git installed in a folder already in `PATH` needs no restart; after changing `PATH`, choose **Stop server** there, sign out of the computer, sign in again and open CodeNomad.

To compile CodeNomad yourself, see [Build from source](support.md#build-from-source).

## Use a browser instead {#browser-install}

On a server without the desktop app, run the [standalone server](server.md), with OpenCode and Git on the same machine. To reach a computer that runs CodeNomad from another device, use [Remote Control](remote-control.md) or [direct access](remote-access.md).

## Upgrading from CodeNomad 1.x {#upgrade-v1}

CodeNomad 2 takes over your desktop tabs and settings without deleting your data. On Windows, the installer closes a running 1.x, then replaces it and its shortcuts: save your work first. Delete a portable 1.x folder yourself once CodeNomad 2 works.

Coming from 2.0.x, read [Update from CodeNomad 2.0.x](updates.md#from-2-0).
