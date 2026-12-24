# CodeNomad のインストール

`codenomad-rs` 同梱のデスクトップアプリをインストールするか、稼働中のホストに[モバイルクライアント](mobile.md)を接続するか、[スタンドアロンサーバー](server.md)を起動します。共有サービスと履歴は OpenCode が管理します。

## デスクトップ版のダウンロード {#desktop-downloads}

1. [ダウンロードページ](download.md)または [GitHub リリース](https://github.com/NeuralNomadsAI/CodeNomad/releases)を開きます。
2. お使いの OS とプロセッサーに合うパッケージを選びます。
3. インストーラーを実行する、アーカイブを展開する、または AppImage に実行権限を付与して、CodeNomad を起動します。

| プラットフォーム | パッケージ | アーキテクチャ | プラットフォームの注意事項 |
| --- | --- | --- | --- |
| Windows | インストーラー（`CodeNomad-windows-x64-<version>-setup.exe`） | x64 | Windows 10 以降。埋め込みプレビューは WebView2 を使用します。 |
| macOS | アーカイブ（`CodeNomad-macos-<arch>-<version>.app.tar.gz`） | Apple Silicon（`arm64`）、Intel（`x64`） | `CodeNomad.app` を展開します。埋め込みプレビューは WKWebView を使用します（macOS 14 以降ではプロファイル単位のストア）。 |
| Linux | AppImage（`CodeNomad-linux-<arch>-<version>.AppImage`） | x64、arm64 | Ubuntu 22.04（`x64`、glibc 2.35 以降）および Ubuntu 24.04（`arm64`、glibc 2.39 以降）でビルド。Vulkan/OpenGL ドライバーと、埋め込みプレビュー用の WebKitGTK 4.1 が必要です。 |
| Android | 署名済み APK（`CodeNomad-android-arm64-<version>.apk`） | arm64 | Android 8.0（API 26）以降。稼働中の CodeNomad ホストへ接続するリモートクライアントです（[モバイルアクセス](mobile.md#android-app)を参照）。 |
| iPhone、iPad | 未署名アプリ(`CodeNomad-ios-<version>-unsigned.ipa`) | arm64 | iOS 16 以降。Apple アカウントで署名するサイドロードツールでインストールします。リモートクライアントです([モバイルアクセス](mobile.md#ios-app)を参照)。 |

デスクトップリリースには、ネイティブデスクトップアプリ、ネイティブの `codenomad-rs` バックエンド、WebAssembly ブラウザーバンドルが同梱されているため、実行に Node.js や npm のインストールは不要です。Git は同梱されません。エージェントによるネイティブのブラウザー自動操作は Windows、macOS、Linux のデスクトップでサポートされています。macOS と Linux は WebKit プレビューを使用し、密度と入力にはエンジン固有の制限があります。Linux の埋め込みプレビューには X11 ウィンドウが必要です。ネイティブの Wayland ウィンドウには対応していません。[ブラウザープレビュー](browser-sidecars.md#signins-automation)を参照してください。

確認済みのダウンロードが起動時にブロックされる場合は、[プラットフォーム別のトラブルシューティング](troubleshooting.md#desktop-launch)を参照してください。警告を回避するためだけに、信頼できないアーカイブを実行しないでください。

## Linux へのインストール {#linux-install}

ダウンロードした AppImage があるフォルダーで、実際のアーキテクチャ（`x64` または `arm64`）とバージョンに置き換えて実行します。

```sh
chmod +x CodeNomad-linux-x64-<version>.AppImage
./CodeNomad-linux-x64-<version>.AppImage
```

FUSE が利用できない場合は、AppImage の展開・実行モードを使用します。

```sh
./CodeNomad-linux-x64-<version>.AppImage --appimage-extract-and-run
```

Linux のグラフィックスドライバーや FUSE による起動問題については、[Linux のグラフィックスと FUSE](troubleshooting.md#linux-graphics)を参照してください。

## 要件 {#requirements}

| 要件 | 必要な場所 | 現在の要件 |
| --- | --- | --- |
| OpenCode CLI | 該当する場合は選択した WSL ディストリビューションを含む、選択した実行ホスト | 最低 **2.6.7**。新しいバージョンやカスタム版は、CodeNomad に必要な機能を備えていれば使えます。履歴の読み取りと整理には、CodeNomad が OpenCode と同じシステムにある必要があります。 |
| Git | CodeNomad バックエンドのアカウントの `PATH` | リポジトリの識別、Git 操作、ワークツリーに必要です。CodeNomad には同梱されません。 |
| ワークスペースフォルダー | バックエンドからアクセスできるディスク | 明示的に開いた物理フォルダー。リモートブラウザーやスマートフォンから推測した端末ローカルのフォルダーではありません。 |
| ビルドツールチェーン *(ソースビルドのみ)* | ビルドホスト | Rust `1.99.1`、Git、およびバンドルやヘルプスクリプト用に `.opencode-bun` で固定された OpenCode 内蔵の Bun。[ソースからビルドする](support.md#build-from-source)を参照してください。デスクトップリリース、スタンドアロンの `codenomad-rs` バイナリ、ソースビルドには Node.js や npm は不要です。 |

Windows では、コマンドライン／サードパーティーからのアクセスを有効にして [Git for Windows](https://gitforwindows.org/) をインストールしてください。ユーザーが書き込めるユーザー単位のインストールで十分です。macOS/Linux では、[Git のプラットフォーム別手順](https://git-scm.com/downloads)を使用してください。

`PATH` を変更した後は、デスクトップアプリを完全に終了して再起動するか、意図したアカウントでスタンドアロンバックエンドを再起動します。ブラウザーを再読み込みしても、バックエンドの環境は更新されません。WSL 内だけにある Git では、Windows バックエンドの Git 要件を満たせません。

Git がなくても、物理フォルダーを開き、エージェントにインストールの支援を頼むなど、ディレクトリ専用の会話を利用できます。リポジトリ／ワークツリー操作は利用できず、セッションへのアクセスはそのフォルダーのみに制限されます。エージェントの実行ホストとバックエンドホストは異なる場合があるため、エージェントのシェルだけでなく、バックエンド用に Git をインストールしてください。

## 初回起動時に OpenCode を選ぶ {#first-launch}

1. セットアップで、互換性のある既存の実行ファイルを選ぶか、提示された OpenCode のインストール操作を使用します。
2. プロジェクトを開く前にランタイムの状態を確認します。
3. 実行ファイル、インストール、共有サービスを個別に管理するには **設定 → OpenCode** を開きます。

CodeNomad は、互換性のある `PATH` 上の実行ファイルを優先し、明示的に選択した実行ファイルもサポートします。`PATH` から古い OpenCode が起動する場合、セットアップは、npm でインストールされた OpenCode 1.x を確認後に置き換えるか、別の方法で行われたインストールの横に CodeNomad 用の OpenCode 2 をインストールするかを提案します。後者の既存インストールが変更されることはありません。[OpenCode のセットアップ](opencode.md#select-cli)を参照してください。CLI をインストール／更新しても、実行中の共有サービスが無断で再起動されることはありません。再起動／再読み込みの影響、WSL、セッション環境については、[OpenCode のセットアップ](opencode.md)を参照してください。

## ブラウザーを使う {#browser-install}

ホストに Git と OpenCode をインストールし、`codenomad-rs` と `public/` の WebAssembly UI バンドルを使う[サーバー起動手順](server.md)に従います。ホスト上では表示されたループバック HTTP URL、別の端末ではトンネルまたは直接 HTTPS のペアリングリンクを使います。利用中はバックエンドを稼働させます。

ポート、バインド、TLS については、[直接アクセス](remote-access.md)を参照してください。受信ポートを開かずに端末をペアリングするには、[リモートコントロール](remote-control.md)を使用します。開発やパッケージ化のコマンドは、[ソースビルド](support.md#build-from-source)を参照してください。

## CodeNomad 1.x からのアップグレード {#upgrade-v1}

CodeNomad 2 はユーザーデータを削除せずに既存のタブと設定を引き継ぎます。2.1 以降では、ミッションは CodeNomad サーバーへ自動で移されます。Windows ではインストーラーが既存の 1.x インストールとショートカットを置き換えます。ポータブル版 1.x のアーカイブがある場合は、CodeNomad 2 の起動後に手動で削除してください。
