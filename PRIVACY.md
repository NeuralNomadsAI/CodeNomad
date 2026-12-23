# Privacy policy

CodeNomad is open-source software maintained by NEURALNOMADSAI that runs on your
own computer and connects from your mobile devices to your own CodeNomad server.
It has no CodeNomad accounts, telemetry, analytics or advertising. NEURALNOMADSAI
does not collect, receive, store or sell personal data from people who use it.

## Data on your devices

Projects, conversations, settings, credentials and logs stay on the machines you
run CodeNomad and OpenCode on. OpenCode is separate software that CodeNomad
connects to; it stores conversations and sends them to the AI model providers
you configure, under those providers' terms. CodeNomad does not send your
conversations, files or credentials anywhere else.

## Mobile apps (Android and iOS)

The CodeNomad mobile apps connect directly over HTTPS to the CodeNomad server
you pair them with:

- **Local device storage**: paired server addresses, device identifiers, pairing
  credentials and pinned TLS certificate fingerprints stay on the phone and are
  removed when you forget a server or uninstall the app.
- **Data exchanged with your paired server**: recent and open workspace tabs,
  messages, code snippets, attachments and permission replies are exchanged only
  between the app and your paired CodeNomad server (and visible to other devices
  paired to that same server until revoked).
- **Camera (optional)**: used only on demand to scan a server pairing QR code.
  Camera frames are processed on device and never saved or uploaded.
- **Microphone (optional, Android)**: used only while you dictate or during
  a voice conversation or call you start. The audio goes through your paired
  CodeNomad server to the speech service you configured there and is not saved
  by CodeNomad.
- **App updates**: builds distributed through Google Play and the App Store are
  updated by those stores and do not check GitHub for app updates. Direct APK
  builds distributed on GitHub check `api.github.com` for newer releases.

## Automatic connections

CodeNomad contacts the services below without a specific action from you.
These requests contain no conversation content, files, credentials or personal
data. As with any internet request, each service receives your IP address and
standard request details, handled under its own privacy policy.

| Service | When | Purpose |
|---|---|---|
| `api.github.com` | At startup and while running | Show the repository's star count and, on desktop and direct APK builds, check for new CodeNomad releases |
| `registry.npmjs.org` | When CodeNomad checks your OpenCode installation (desktop) | Find the latest OpenCode version |
| `raw.githubusercontent.com` | While Settings → Info is open | Prepare the bug-report form |

## Connections you start

- **Remote Control** connects through the [OpenTunnel](https://github.com/anomalyco/opentunnel)
  relay while it is started. The connection is encrypted end to end; the relay
  can see hostnames, connection times and traffic sizes, not contents.
- **Voice input and speech** send audio or text to the speech service you
  configure.
- **Provider usage and account rotation** read quotas from your AI providers
  with the credentials you configured for them.
- **Installing or updating OpenCode or CodeNomad** downloads packages from npm
  or GitHub.
- **Panel extensions** read the official catalogue on GitHub and download the
  extensions you choose to install.
- **Browser previews, Git remotes and cloned repositories** connect to the
  addresses you open or configure.
- **Report a bug** opens a prefilled GitHub issue in your browser. Nothing is
  sent until you submit it on GitHub yourself.

## Questions and privacy contact

Contact NEURALNOMADSAI at <mailto:contact@neuralnomadsai.org> or open an issue
at <https://github.com/NeuralNomadsAI/CodeNomad/issues>.
