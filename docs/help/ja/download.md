# CodeNomad をダウンロード

Windows、macOS、Linux 向けの無料のオープンソース（MIT）デスクトップアプリと、Android 向けリモートアプリです。お使いの OpenCode サービスに接続します。まず[要件](install.md#requirements)を確認してください。

## デスクトップおよび Android アプリ {#desktop}

{{release}}

{{download-button}}

| プラットフォーム | Rune（新ネイティブ） | Tauri | Electron |
| --- | --- | --- | --- |
| Windows 10 以降 | [インストーラー、x64](release:rune-windows-x64) | [インストーラー、x64](release:tauri-windows-x64) | [ZIP、x64](release:electron-windows-x64) |
| macOS — Rune・Tauri は 14 以降、Electron は 13.5 以降 | [アーカイブ、Apple Silicon](release:rune-macos-arm64) · [アーカイブ、Intel](release:rune-macos-x64) | [ZIP、Apple Silicon](release:tauri-macos-arm64) · [ZIP、Intel](release:tauri-macos-x64) | [ZIP、Apple Silicon](release:electron-macos-arm64) · [ZIP、Intel](release:electron-macos-x64) |
| Linux（Ubuntu 24.04 でテスト済み） | [AppImage、x64](release:rune-linux-x64) · [AppImage、arm64](release:rune-linux-arm64) | [AppImage、x64](release:tauri-linux-x64) | [Debian パッケージ、x64](release:electron-linux-x64) |
| Android 8.0（API 26）以降 | [署名済み APK、arm64](release:rune-android-arm64) | — | — |

3 つのデスクトップビルドはいずれも同じワークスペースを提供し、Windows、macOS、Linux でエージェントによるネイティブのブラウザー自動操作をサポートします。Rune は新しいネイティブ Rust アプリ（Node.js ランタイム不要の `codenomad-rs` バックエンドを同梱し、Linux arm64 および Android リモート APK に対応）です。Rune と Tauri はアプリ内から更新をインストールでき、Electron は新しいリリースをダウンロードして更新します。macOS/Linux の Rune と Tauri はネイティブの WebKit プレビューを使用し、密度と入力にはエンジン固有の制限があります。[ビルドを比較する](install.md#desktop-downloads)。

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

## パッケージマネージャー {#package-managers}

Windows では、winget で Rune ビルドまたは Tauri ビルドをインストールできます。

```sh
winget install NeuralNomadsAI.CodeNomadRune
winget install NeuralNomadsAI.CodeNomad
```

CodeNomad をスタンドアロンサーバーとして実行してブラウザーで使うには、Node.js 24 があるホストで npm を使って起動します。

```sh
npx @neuralnomads/codenomad --generate-token --launch
```

[スタンドアロンサーバー](server.md#run)のページでは、初回ログイン、グローバルインストール、アドレス、認証を説明しています。[要件](install.md#requirements)には Node.js、Git、OpenCode が記載されています。

## インストールと初回起動 {#verify-and-install}

ダウンロードはこのページまたは[公式リリース](https://github.com/NeuralNomadsAI/CodeNomad/releases)からのみ行い、警告を回避するためだけに信頼できないアーカイブを実行しないでください。

- **Linux**：AppImage を実行可能にする（Rune x64/arm64 または Tauri x64）か、Electron の Debian パッケージをインストールします。[Linux へのインストール](install.md#linux-install)を参照してください。
- **macOS**：macOS が初回起動をブロックする場合は、[macOS の隔離属性](troubleshooting.md#macos-quarantine)を参照してください。
- **Android**：署名済み Rune APK をインストールし、実行中の CodeNomad ホストとペアリングします。[モバイルと PWA](mobile.md)を参照してください。
- **すべてのプラットフォーム**：[要件](install.md#requirements)に記載された Git と互換性のある OpenCode CLI をインストールし、[初回起動時に OpenCode を選びます](install.md#first-launch)。その他の起動の問題は[トラブルシューティング](troubleshooting.md#desktop-launch)で説明しています。

## 開発を支援する {#support-development}

支援が大切な理由とその扱いについては、[CodeNomad を支援する](sponsor.md)のページで説明しています。

{{funding}}
