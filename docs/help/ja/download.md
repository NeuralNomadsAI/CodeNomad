# CodeNomad をダウンロード

Windows、macOS、Linux、Android 向けの無料のオープンソース（MIT）ネイティブアプリです。デスクトップ版には `codenomad-rs` バックエンドが同梱されており、お使いの OpenCode サービスに接続します。まず[要件](install.md#requirements)を確認してください。

## デスクトップおよび Android アプリ {#desktop}

{{release}}

{{download-button}}

| プラットフォーム | ダウンロード | 備考 |
| --- | --- | --- |
| Windows 10 以降 | [インストーラー、x64](release:rune-windows-x64) | ユーザー単位インストーラー（`setup.exe`）。埋め込みプレビューには WebView2 を使用します。 |
| macOS 14 以降（プロファイル別プレビュー） | [アーカイブ、Apple Silicon](release:rune-macos-arm64) · [アーカイブ、Intel](release:rune-macos-x64) | `CodeNomad Rune.app` を展開します。埋め込みプレビューには WKWebView を使用します。 |
| Linux（glibc 2.35+ x64 / 2.39+ arm64） | [AppImage、x64](release:rune-linux-x64) · [AppImage、arm64](release:rune-linux-arm64) | 埋め込みプレビューには Vulkan/OpenGL ドライバーと WebKitGTK 4.1 が必要です。 |
| Android 8.0（API 26）以降 | [署名済み APK、arm64](release:rune-android-arm64) | 実行中の CodeNomad ホストに接続するリモートクライアントです。[モバイルと PWA](mobile.md#android-app)を参照してください。 |

デスクトップリリースには、ネイティブアプリ、`codenomad-rs` バックエンド、WebAssembly ブラウザーバンドルが含まれ、アプリ内更新に対応しており Node.js や npm は不要です。Windows、macOS、Linux でエージェントによるネイティブのブラウザー自動操作をサポートします。macOS と Linux は WebKit プレビューを使用し、密度と入力にはエンジン固有の制限があります。[プラットフォーム別の詳細](install.md#desktop-downloads)。

## スタンドアロン Rust サーバー {#standalone-server}

ネイティブの `codenomad-rs` アーカイブ（Web インターフェースとプラグインを同梱）を使うと、Node.js なしで CodeNomad をヘッドレス実行できます。

| プラットフォーム | スタンドアロン Rust サーバー（`codenomad-rs`） |
| --- | --- |
| Windows 10 以降 | [ZIP、x64](release:server-windows-x64) |
| macOS 14 以降 | [アーカイブ、Apple Silicon](release:server-macos-arm64) · [アーカイブ、Intel](release:server-macos-x64) |
| Linux | [アーカイブ、x64](release:server-linux-x64) · [アーカイブ、arm64](release:server-linux-arm64) |

1 行コマンドでインストール（`latest-rune.json` に対して SHA-256 を検証）し、以後は `codenomad-rs --upgrade` でその場更新できます。

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

## パッケージマネージャーとスタンドアロンサーバー {#package-managers}

Windows では、winget で Windows デスクトップアプリをインストールできます。

```sh
winget install NeuralNomadsAI.CodeNomadRune
```

CodeNomad をスタンドアロンサーバーとして実行してブラウザーで使うには、ホスト上で `public/` WebAssembly UI バンドルとともに `codenomad-rs` を起動します。

```sh
codenomad-rs serve --generate-token
```

[スタンドアロンサーバー](server.md#run)のページでは、初回ログイン、UI バンドルの配置、アドレス、認証を説明しています。[要件](install.md#requirements)には Git と OpenCode が記載されています（サーバーホストに Node.js ランタイムは不要です）。

## インストールと初回起動 {#verify-and-install}

ダウンロードはこのページまたは[公式リリース](https://github.com/NeuralNomadsAI/CodeNomad/releases)からのみ行い、警告を回避するためだけに信頼できないアーカイブを実行しないでください。

- **Linux**：AppImage を実行可能にします（FUSE が利用できない場合は `--appimage-extract-and-run` を付けて実行します）。[Linux へのインストール](install.md#linux-install)を参照してください。
- **macOS**：`CodeNomad Rune.app` を展開します。macOS が初回起動をブロックする場合は、[macOS の隔離属性](troubleshooting.md#macos-quarantine)を参照してください。
- **Android**：署名済み APK をインストールし、ホストとペアリングします。[Android アプリ](mobile.md#android-app)を参照してください。
- **すべてのプラットフォーム**：[要件](install.md#requirements)に記載された Git と互換性のある OpenCode CLI をインストールし、[初回起動時に OpenCode を選びます](install.md#first-launch)。その他の起動の問題は[トラブルシューティング](troubleshooting.md#desktop-launch)で説明しています。

## 開発を支援する {#support-development}

支援が大切な理由とその扱いについては、[CodeNomad を支援する](sponsor.md)のページで説明しています。

{{funding}}
