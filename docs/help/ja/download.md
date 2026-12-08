# CodeNomad をダウンロード

無料のオープンソース（MIT）です。デスクトップ版は `codenomad-rs` を同梱し、OpenCode サービスに接続します。[要件](install.md#requirements)を先に確認してください。

## デスクトップとモバイルのアプリ {#desktop}

このガイドは CodeNomad 2.0 に対応しています。[2.0 プレビューリリース](https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v2.0.0-dev-20261208-4aa2f2d5)を開き、プレビュー列のファイルを選びます。下のファイル名の `<version>` は `2.0.0-dev-20261208-4aa2f2d5` です。デスクトップでは自動ダウンロードボタンと安定版の列が最新の安定版を案内します。スマートフォンとタブレットではボタンが[モバイルアクセスガイド](mobile.md)を開きます。

{{release}}

{{download-button}}

| プラットフォーム | 2.0 プレビューのファイル | 安定版 | 備考 |
| --- | --- | --- | --- |
| Windows 10 以降 | `CodeNomad-Rune-windows-x64-<version>-setup.exe` | [インストーラー、x64](release:rune-windows-x64) | ユーザー単位インストーラー（`setup.exe`）。埋め込みプレビューには WebView2 を使用します。 |
| macOS 14 以降（プロファイル別プレビュー） | `CodeNomad-Rune-macos-<arch>-<version>.app.tar.gz` (`arm64` / `x64`) | [アーカイブ、Apple Silicon](release:rune-macos-arm64) · [アーカイブ、Intel](release:rune-macos-x64) | `CodeNomad Rune.app` を展開します。埋め込みプレビューには WKWebView を使用します。 |
| Linux（glibc 2.35+ x64 / 2.39+ arm64） | `CodeNomad-Rune-linux-<arch>-<version>.AppImage` (`x64` / `arm64`) | [AppImage、x64](release:rune-linux-x64) · [AppImage、arm64](release:rune-linux-arm64) | 埋め込みプレビューには Vulkan/OpenGL ドライバーと WebKitGTK 4.1 が必要です。 |
| Android 8.0（API 26）以降 | `CodeNomad-Rune-android-arm64-<version>.apk` | [署名済み APK、arm64](release:rune-android-arm64) | 実行中の CodeNomad ホストに接続するリモートクライアントです。[モバイルアクセス](mobile.md#android-app)を参照してください。 |
| iPhone と iPad | `CodeNomad-Rune-ios-<version>-unsigned.ipa` | [安定版](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | [iPhone と iPad へのインストール](mobile.md#ios-app)を参照。 |

デスクトップリリースには、ネイティブアプリ、`codenomad-rs` バックエンド、WebAssembly ブラウザーバンドルが含まれ、アプリ内更新に対応しており Node.js や npm は不要です。Windows、macOS、Linux でエージェントによるネイティブのブラウザー自動操作をサポートします。macOS と Linux は WebKit プレビューを使用し、密度と入力にはエンジン固有の制限があります。Linux の埋め込みプレビューには X11 ウィンドウが必要です。ネイティブの Wayland ウィンドウには対応していません。[プラットフォーム別の詳細](install.md#desktop-downloads)。

## スタンドアロン Rust サーバー {#standalone-server}

CodeNomad 2.0 をヘッドレスで使うには、[同じプレビューリリース](https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v2.0.0-dev-20261208-4aa2f2d5)で対応するアーカイブを選びます。`codenomad-rs`、Web インターフェース、プラグインを同梱しています。

| プラットフォーム | 2.0 プレビューのファイル | 安定版 |
| --- | --- | --- |
| Windows 10 以降 | `CodeNomad-Server-windows-x64-<version>.zip` | [ZIP、x64](release:server-windows-x64) |
| macOS 14 以降 | `CodeNomad-Server-macos-<arch>-<version>.tar.gz` (`arm64` / `x64`) | [アーカイブ、Apple Silicon](release:server-macos-arm64) · [アーカイブ、Intel](release:server-macos-x64) |
| Linux | `CodeNomad-Server-linux-<arch>-<version>.tar.gz` (`x64` / `arm64`) | [アーカイブ、x64](release:server-linux-x64) · [アーカイブ、arm64](release:server-linux-arm64) |

1 コマンドでインストールするには、プレビューチャンネルを指定します。条件に合う最新リリースを選ぶため、この 2.0 プレビューを指定するには上のアーカイブを使います。macOS と Linux では `PATH` 上に `python3`、`curl`、`tar` が必要です。`latest-rune.json` に SHA-256 があれば検証します。

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh -s -- --channel preview

# Windows (PowerShell)
& ([scriptblock]::Create((irm 'https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1'))) -Channel preview
```

## パッケージマネージャーとスタンドアロンサーバー {#package-managers}

WinGet の `NeuralNomadsAI.CodeNomad` は CodeNomad 1.x です。Windows の CodeNomad 2.0 には、上の[プレビュー版インストーラー](#desktop)を使います。

CodeNomad をスタンドアロンサーバーとして実行してブラウザーで使うには、ホスト上で `public/` WebAssembly UI バンドルとともに `codenomad-rs` を起動します。

```sh
codenomad-rs serve --generate-token
```

Windows では 1 コマンドでインストールした後、ユーザーの `PATH` を反映するために端末を開き直します。必要に応じて、PowerShell で `codenomad-rs` の代わりに `& "$env:LOCALAPPDATA\Programs\CodeNomad Server\codenomad-rs.exe"` を使います。macOS と Linux の既定のシンボリックリンクは `~/.local/bin/codenomad-rs` です。`~/.local/bin` が `PATH` にない場合はこのパスを使います。macOS と Linux のインストーラーは `PATH` をそのままにします。

[スタンドアロンサーバー](server.md#run)のページでは、初回ログイン、UI バンドルの配置、アドレス、認証を説明しています。[要件](install.md#requirements)には Git と OpenCode が記載されています（サーバーホストに Node.js ランタイムは不要です）。

## インストールと初回起動 {#verify-and-install}

ダウンロードはこのページまたは[公式リリース](https://github.com/NeuralNomadsAI/CodeNomad/releases)からのみ行い、警告を回避するためだけに信頼できないアーカイブを実行しないでください。

- **Linux**：AppImage を実行可能にします（FUSE が利用できない場合は `--appimage-extract-and-run` を付けて実行します）。[Linux へのインストール](install.md#linux-install)を参照してください。
- **macOS**：`CodeNomad Rune.app` を展開します。macOS が初回起動をブロックする場合は、[macOS の隔離属性](troubleshooting.md#macos-quarantine)を参照してください。
- **Android**：署名済み APK をインストールし、ホストとペアリングします。[Android アプリ](mobile.md#android-app)を参照してください。
- **バックエンドホスト**：[要件](install.md#requirements)に従い Git と互換性のある OpenCode CLI をインストールします。デスクトップでは[初回起動時に OpenCode を選択](install.md#first-launch)できます。

## 開発を支援する {#support-development}

支援が大切な理由とその扱いについては、[CodeNomad を支援する](sponsor.md)のページで説明しています。

{{funding}}
