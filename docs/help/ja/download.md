# CodeNomad をダウンロード

無料のオープンソース（MIT）です。デスクトップ版は `codenomad-rs` を同梱し、OpenCode サービスに接続します。[要件](install.md#requirements)を先に確認してください。

## デスクトップとモバイルのアプリ {#desktop}

デスクトップでは自動ボタンと下の表から最新の安定版 CodeNomad をダウンロードできます。スマートフォンとタブレットでは、自動ボタンで[モバイルアクセスガイド](mobile.md)を開きます。プレビュー版とアルファ版は[リリースページ](https://github.com/NeuralNomadsAI/CodeNomad/releases)にあります。

{{release}}

{{download-button}}

| プラットフォーム | ダウンロード | 備考 |
| --- | --- | --- |
| Windows 10 以降 | [インストーラー、x64](release:rune-windows-x64) | ユーザー単位インストーラー（`setup.exe`）。埋め込みプレビューには WebView2 を使用します。 |
| macOS 14 以降（プロファイル別プレビュー） | [アーカイブ、Apple Silicon](release:rune-macos-arm64) · [アーカイブ、Intel](release:rune-macos-x64) | `CodeNomad.app` を展開します。埋め込みプレビューには WKWebView を使用します。 |
| Linux（glibc 2.35+ x64 / 2.39+ arm64） | [AppImage、x64](release:rune-linux-x64) · [AppImage、arm64](release:rune-linux-arm64) | 埋め込みプレビューには Vulkan/OpenGL ドライバーと WebKitGTK 4.1 が必要です。 |
| Android 8.0（API 26）以降 | [署名済み APK、arm64](release:rune-android-arm64) | 実行中の CodeNomad ホストに接続するリモートクライアントです。[モバイルアクセス](mobile.md#android-app)を参照してください。 |
| iPhone と iPad | [最新リリース](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | 未署名の `CodeNomad-ios-<version>-unsigned.ipa`。[iPhone と iPad へのインストール](mobile.md#ios-app)を参照。 |

デスクトップリリースには、ネイティブアプリ、`codenomad-rs` バックエンド、WebAssembly ブラウザーバンドルが含まれ、アプリ内更新に対応しており Node.js や npm は不要です。Windows、macOS、Linux でエージェントによるネイティブのブラウザー自動操作をサポートします。macOS と Linux は WebKit プレビューを使用し、密度と入力にはエンジン固有の制限があります。Linux の埋め込みプレビューには X11 ウィンドウが必要です。ネイティブの Wayland ウィンドウには対応していません。[プラットフォーム別の詳細](install.md#desktop-downloads)。

## スタンドアロン Rust サーバー {#standalone-server}

CodeNomad をヘッドレスで使うには、お使いのプラットフォーム向けのアーカイブをダウンロードします。各アーカイブには `codenomad-rs`、Web インターフェース、プラグインが含まれます。

| プラットフォーム | ダウンロード |
| --- | --- |
| Windows 10 以降 | [ZIP、x64](release:server-windows-x64) |
| macOS 14 以降 | [アーカイブ、Apple Silicon](release:server-macos-arm64) · [アーカイブ、Intel](release:server-macos-x64) |
| Linux | [アーカイブ、x64](release:server-linux-x64) · [アーカイブ、arm64](release:server-linux-arm64) |

最新の安定版サーバーを 1 コマンドでインストールするには、次のスクリプトを実行します（プレビュー版には `CODENOMAD_UPDATE_FEED=preview` を設定するか、macOS と Linux では `sh -s -- --channel preview` にパイプします）。macOS と Linux では `python3`、`curl`、`tar` を `PATH` に用意します。`latest-rune.json` に SHA-256 が含まれていれば、インストーラーがアーカイブを検証します。

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## パッケージマネージャーとスタンドアロンサーバー {#package-managers}

Windows では WinGet から `winget install NeuralNomadsAI.CodeNomad` で署名済み安定版をインストールするか、上の[インストーラー](#desktop)を使います。

CodeNomad をスタンドアロンサーバーとして実行してブラウザーで使うには、ホスト上で `public/` WebAssembly UI バンドルとともに `codenomad-rs` を起動します。

```sh
codenomad-rs serve --generate-token
```

Windows では 1 コマンドでインストールした後、ユーザーの `PATH` を反映するために端末を開き直します。必要に応じて、PowerShell で `codenomad-rs` の代わりに `& "$env:LOCALAPPDATA\Programs\CodeNomad Server\codenomad-rs.exe"` を使います。macOS と Linux の既定のシンボリックリンクは `~/.local/bin/codenomad-rs` です。`~/.local/bin` が `PATH` にない場合はこのパスを使います。macOS と Linux のインストーラーは `PATH` をそのままにします。

[スタンドアロンサーバー](server.md#run)のページでは、初回ログイン、UI バンドルの配置、アドレス、認証を説明しています。[要件](install.md#requirements)には Git と OpenCode が記載されています（サーバーホストに Node.js ランタイムは不要です）。

## インストールと初回起動 {#verify-and-install}

ダウンロードはこのページまたは[公式リリース](https://github.com/NeuralNomadsAI/CodeNomad/releases)からのみ行い、警告を回避するためだけに信頼できないアーカイブを実行しないでください。

- **Linux**：AppImage を実行可能にします（FUSE が利用できない場合は `--appimage-extract-and-run` を付けて実行します）。[Linux へのインストール](install.md#linux-install)を参照してください。
- **macOS**：`CodeNomad.app` を展開します。macOS が初回起動をブロックする場合は、[macOS の隔離属性](troubleshooting.md#macos-quarantine)を参照してください。
- **Android**：APK をインストールし、ホストとペアリングします。ファイル名が `-debug.apk` で終わるプレビュー版は手動で更新してください。[Android アプリ](mobile.md#android-app)を参照してください。
- **バックエンドホスト**：[要件](install.md#requirements)に従い Git と互換性のある OpenCode CLI をインストールします。デスクトップでは[初回起動時に OpenCode を選択](install.md#first-launch)できます。
