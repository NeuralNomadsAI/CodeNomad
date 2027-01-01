# Updates

Update CodeNomad from the app, and know what changes when you come from an earlier version.

## Update a desktop or Android installation {#desktop-update}

1. Save your work in every window.
2. Choose **Settings → Info → Updates**, or on desktop **Help → Get Updates...**.
3. Review the offered version, then choose **Install and restart**.

On Android, the first time, allow CodeNomad to install apps on the page Android opens. When the app closes, open it again.

A desktop update closes all windows and restarts the CodeNomad server. OpenCode keeps running.

### Update another computer {#remote-update}

Leave CodeNomad open on that computer. On the paired device, open **Settings → Info**. If **Server** appears, select the computer. Check its name and the offered version, then choose **Update CodeNomad**. The connection drops briefly while the computer’s app restarts.

On a slow connection, let the computer finish downloading. If the connection drops, check the installed version before trying again.

### Details and limits {#update-details}

- CodeNomad checks the signature of what it installs.
- If it cannot install the update itself, **Download update** opens the release page; on Android it is **Download APK**.
- On iPhone and iPad, the app checks the chosen feed for releases that include the unsigned IPA and opens the release page for manual sideloading.
- On Linux, the AppImage and its folder must be writable and must not be symbolic links.

### What the update check sends {#update-privacy}

When it starts, then at most once a day, CodeNomad looks for a new version through `updates.neuralnomadsai.org`, a NeuralNomadsAI service hosted by Cloudflare. It sends the CodeNomad version, the update feed, the operating system, and whether the app or the server is asking. We use them only to count the versions in use: no identifier, cookie, project or conversation is sent, and the service does not record your IP address, which Cloudflare sees as for any website. Other checks, and this one if the service does not answer, go straight to GitHub.

## Choose the release feed {#feed}

In **Settings → Info → Updates**, set **Update feed** to **Stable releases**, **Previews and stable releases** or **Alpha releases (Rune)**, then choose **Refresh**. Your data does not change.

Without a choice, you follow the feed of the version you installed. Previews and alpha releases are for testing, and can be offered with a lower version number than yours: read the release notes and save important drafts first.

## Update from CodeNomad 2.0.x {#from-2-0}

CodeNomad 2.1 needs no plugin in OpenCode. It removes the one that earlier versions installed and moves your [Missions](missions.md#lifetime) to the CodeNomad server, once and for good.

Stop every CodeNomad 2.0.x that is still running, servers included: until then, the Missions do not move and the plugin stays.

If you go back to 2.0.x:

- It shows the Missions as they were at the update, paused: resume the ones you want. What they did in 2.1 is not carried back.
- Once you edit a voice provider or choose another one in 2.1, an older CodeNomad using the same configuration no longer finds your voice keys and models.

## Update a standalone server {#standalone-update}

Stop the server, run `codenomad-rs upgrade`, then start it again with the same options. See [Update a standalone server](server.md#maintenance) for channels and limits. When the server can update itself from the app, **Update server** appears under **Settings → Info**.

## Keep OpenCode maintenance separate {#opencode-separate}

Updating CodeNomad does not update, restart or reload OpenCode. See [Update, restart or reload](opencode.md#maintenance). After a restart, check a conversation before you send something again.
