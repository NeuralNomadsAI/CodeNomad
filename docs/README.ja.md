# CodeNomad

[English](../README.md) · [Français](README.fr.md) · [Deutsch](README.de.md) · [Español](README.es.md) · [Русский](README.ru.md) · **日本語** · [简体中文](README.zh-CN.md) · [한국어](README.ko.md) · [עברית](README.he.md) · [Türkçe](README.tr.md) · [नेपाली](README.ne.md)

## 開発者向けのネイティブ Rust 製 OpenCode ワークスペース

**CodeNomad (`v2.1.2`)** は、GPU 描画のネイティブ Rust インターフェースと常駐する独立型 Rust サーバー（`codenomad-rs`）を組み合わせた OpenCode ワークスペースです。1 つの Rust コードベースで **Windows、macOS（Apple Silicon / Intel `x64`）、Linux、WebAssembly ブラウザー、Android、iOS** に対応し、OpenCode 側へのプラグイン導入や実行時の Node.js / npm は不要です。

> OpenCode がエンジンを提供し、CodeNomad がワークスペースを提供します。

![CodeNomad デモ：再帰ミッション、リアルタイムメッセージ絞り込み、分割 Git 差分、内蔵 Web プレビュー、ネイティブ設定](screenshots/codenomad-2.0-tour.gif)

*CodeNomad の画面（Classic ダークパレット、デモデータ）。*

[CodeNomad をダウンロード](https://codenomad.neuralnomadsai.org/ja/download.html) · [日本語ヘルプ（10 言語対応）](https://codenomad.neuralnomadsai.org/ja/) · [最新安定版 v2.1.2](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) · [GitHub で日本語ガイドを読む](help/ja/index.md)

---

## CodeNomad v2.1.2 の主な特長

- **OpenCode プラグイン不要・常駐 Rust サーバー**: **OpenCode `v2.6.7` 以降**に対応。エージェントツール、ミッション、クォータ復旧、履歴読み取りをすべて `codenomad-rs` サーバー内で直接処理するため、OpenCode にプラグインを入れる必要はありません（旧プラグインファイルは初回起動時に自動整理されます）。コンピューターの電源が入っている限り、デスクトップウィンドウを閉じてもエージェントやミッションは動作し続け、サーバー再起動後もウィンドウは下書きや開いたファイル、ダイアログを保ったまま自動再接続します。
- **1 ウィンドウのマルチバックエンドとリモートコントロール（Remote Control）**: ローカルのリポジトリと複数のペアリング済みリモートサーバーのプロジェクトを同じウィンドウのタブに並べて操作でき、新規プロジェクト、クローン、一時タブ、設定は開いているタブのサーバーに紐づきます。エンドツーエンド暗号化された [OpenTunnel](https://github.com/anomalyco/opentunnel) 経由の**リモートコントロール**（ポート開放・パスワード・VPN 不要）と、LAN / Tailscale 上の**直接 HTTPS ペアリング**（ホストが証明書期限前に `2.1.2` へ更新済みであれば 30 日ごとの証明書更新後もペアリングを維持。端末の管理と取り消しは **設定 → リモートアクセス** から実行）に対応しています。
- **再帰ミッション（Missions）とノード表示**: 1 つの会話に収まらない大きな作業をコーディネーターエージェントに任せ、依存関係のあるタスクへ分解してネイティブ OpenCode セッションに並列委譲できます。進行を可視化するリアルタイムの**ノード表示**、**プレイブック**（`custom`、`debug`、`wayfinder`、`delivery`、`compare`）、定期スケジュール、イベント駆動実行、根拠付きレポートに対応しています。
- **ダイレクト（Direct）と Telegram / Discord / Slack 連携**: **ダイレクト**でエージェントからの短い報告や質問フォームをまとめて確認でき、Markdown や画像・ファイル添付（1 回あたり最大 10 ファイル、合計 20 MiB）に対応します。**設定 → チャット** から **Telegram、Discord、Slack** ボットを統一的に設定でき（アプリの表示言語 10 言語に対応）、公開アドレスやポート開放なしで外出先から返信できます。
- **音声入力・ライブ文字起こし・音声通話**: **設定 → プロバイダー → 音声** で音声サービスを一元設定できます。デスクトップとモバイルでのライブ音声通話（Gemini Live / OpenAI Realtime）、返信の読み上げ、OpenAI `gpt-live-transcribe` によるライブ文字起こし、Windows 音声入力、Android 12 以降の端末内システム音声入力、デスクトップ向けオフラインローカル Hex 音声入力に対応しています。
- **セッション管理・全履歴検索・Git ワークツリー**: 入れ子のセッション階層、会話の分岐、JSON 形式のインポート／エクスポート、プロジェクトやワークツリーを横断した全履歴検索とタイムラインプレビュー、Git ワークツリーの作成・切り替え、インライン／分割差分、`/btw` サイド質問、プロバイダーのクォータ自動再試行とアカウント切り替えに対応。`.codenomad/design/` は既定で Git の追跡対象から除外されます。
- **タブごとの独立 Web プレビュー・パネル拡張・SideCars**: 同じ会話を開いた複数タブでもタブごとに独立した Web プレビューとサイズを保持でき、ペアリング済みのリモート端末からもホストのプレビューを開けます。Windows（WebView2）、macOS（WKWebView）、Linux（X11/XWayland 上の WebKitGTK 4.1）、Android WebView の埋め込みネイティブプレビューに対応し、サンドボックス化された JS/TS 右パネル拡張（**Design** を含む）や信頼済み Web ツール（**SideCars**）も利用できます。
- **開発者の作業に合わせる設計**: ウィンドウ単位のプロファイル・下書き・スクロール位置の復元、コマンドパレット、カスタムショートカット、ライト／ダークの配色パレット、10 言語の UI と CJK フォント・Linux X11 IME（`fcitx5`、`rime`）対応を備えています。

---

## はじめに

### デスクトップ・モバイルアプリ

最新安定版（`v2.1.2`）は[日本語ダウンロードページ](https://codenomad.neuralnomadsai.org/ja/download.html)または [GitHub Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) から入手できます。プレビュー版（`vX.Y.Z-dev-*`）とアルファ版も Releases ページで公開されています。

| プラットフォーム | パッケージ | アーキテクチャ | 備考 |
| --- | --- | --- | --- |
| Windows | `CodeNomad-windows-x64-<version>-setup.exe` | x64 | ユーザー単位インストーラー、Windows 10 以降、WebView2 プレビュー |
| macOS | `CodeNomad-macos-<arch>-<version>.app.tar.gz` | Apple Silicon (`arm64`), Intel (`x64`) | `CodeNomad.app` を展開、WKWebView プレビュー（macOS 14 以降はプロファイル分離） |
| Linux | `CodeNomad-linux-<arch>-<version>.AppImage` | x64, arm64 | x64 は Ubuntu 22.04（glibc 2.35+）、arm64 は Ubuntu 24.04（glibc 2.39+）、X11/XWayland で WebKitGTK 4.1 |
| Android | `CodeNomad-android-arm64-<version>.apk` | arm64 | Android 8.0（API 26）以降、署名済み APK（QR スキャナー・アプリ内更新対応） |
| iOS | `CodeNomad-ios-<version>-unsigned.ipa` | arm64 | iOS 16 以降、サイドロード用の未署名パッケージ |

**パッケージマネージャーでのインストール:**

- **Windows（WinGet、`2.1.2`）**:

```powershell
winget install NeuralNomadsAI.CodeNomad
```

- **Arch Linux（AUR、コミュニティ保守）**: [`codenomad-bin`](https://aur.archlinux.org/packages/codenomad-bin)（`x86_64`）を利用できます。

**Linux AppImage の起動:** ディストリビューションの GTK 3 と WebKitGTK 4.1 ランタイムを導入したうえで実行してください（ファイル名は実際にダウンロードしたものに置き換えてください）。

```bash
appimage=./CodeNomad-linux-x64-2.1.2.AppImage
chmod +x "$appimage"
"$appimage"
```

FUSE が使えない環境（コンテナーなど）では `--appimage-extract-and-run` を付けて起動します。デスクトップ版には `CodeNomad`、`codenomad-rs`、WebAssembly 版 UI（`public/`）が同梱され、署名検証付きのアプリ内更新に対応し、Node.js や npm は不要です。

**Intel Mac (`macos-x64`)** をご利用の方は、[Intel Mac 向け OpenCode + CodeNomad ガイド](https://neuralnomadsai.org/blog/intel-mac-coding-agent-opencode-codenomad/)も参照してください。

### スタンドアロンサーバー（`codenomad-rs`）

任意のホストで `codenomad-rs` を起動し、デスクトップアプリ、WebAssembly ブラウザー、Android / iOS アプリから接続できます。

**ワンコマンドインストール**（最新の安定版 `codenomad-rs` と `public/` バンドルを導入）:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

**ヘッドレスリモートコントロール**（パスワード・ポート開放不要）:

```bash
codenomad-rs serve --remote-control
```

トンネルの準備が整うと、1 回限りのペアリングリンクと QR コードが端末に表示されます。追加端末は `codenomad-rs pair` でペアリングでき、アップグレードは `codenomad-rs --upgrade` で行えます。ローカル認証トークンや直接 LAN HTTPS を使う場合は `codenomad-rs serve --generate-token` を実行します。CLI オプションと TLS の詳細は[スタンドアロンサーバーガイド](help/ja/server.md)を参照してください。

---

## 動作要件と OpenCode V2

- **[OpenCode V2](https://opencode.ai/v2/docs/)**: **2.6.7** 以降が必須です。初回セットアップまたは **設定 → OpenCode**、サーバーホスト上では `codenomad-rs opencode install` から導入・管理できます。CodeNomad はターミナルと同じ共有 OpenCode サービスを使用するため、タブやウィンドウを閉じても、**ファイル → 完全に終了** で `codenomad-rs` を停止しても、OpenCode サービス自体は動き続けます。
- **[Git](https://git-scm.com/downloads)**: リポジトリ操作・差分・ワークツリーのためバックエンドの `PATH` に必要です（Windows バックエンドでは WSL 内のみの Git は対象外）。Git がなくてもフォルダー単独モードで会話できます。
- **Node.js / npm 不要**: デスクトップ版・スタンドアロンサーバーともに実行時依存はありません。

---

## SideCars

SideCars を使うと、サーバーホストのループバック（`127.0.0.1:<port>`）上で動く信頼済み Web ツール（OpenVSCode Server や `ttyd` など）を CodeNomad のタブとして開けます。サービスを起動した後、**設定 → SideCars** から登録してください。ローカル SideCars はアプリと同じ権限で動作するため、信頼できるサービスのみ追加してください。詳細は [Browser Automation](../dev-docs/BROWSER_AUTOMATION.md) を参照してください。

---

## トラブルシューティング

<details>
<summary><strong>macOS で「CodeNomad.app は壊れているため開けません」と表示される場合</strong></summary>

未公証アーカイブに対する macOS Gatekeeper の隔離属性による表示です。配布元を確認したうえで隔離属性を解除してください。

```bash
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

Intel Mac では初回起動時に **システム設定 → プライバシーとセキュリティ** も確認してください。
</details>

<details>
<summary><strong>Linux: FUSE なし環境や WebKitGTK プレビューの問題</strong></summary>

FUSE なしで起動する場合:

```bash
./CodeNomad-linux-x64-2.1.2.AppImage --appimage-extract-and-run
```

埋め込み WebKitGTK プレビューには X11 または XWayland セッションが必要です。NVIDIA の DMA-BUF / GBM 描画問題が出る場合は次を試してください。

```bash
WEBKIT_DISABLE_DMABUF_RENDERER=1 ./CodeNomad-linux-x64-2.1.2.AppImage
```
</details>

---

## ソースからのビルドとコントリビュート

CodeNomad は主に Rust で開発されています（ソースビルドには Rust `1.99.1`、Git、各プラットフォームのビルド依存が必要。スタンドアロンサーバーは [`packages/server-rs`](../packages/server-rs) にあります）。デスクトップ・WebAssembly・モバイルのビルド手順と PR ワークフローは [BUILD.md](../BUILD.md) と [CONTRIBUTING.md](../CONTRIBUTING.md) を参照してください。

---

## ガイド・ベンチマーク・関連リンク

- [CodeNomad 製品ページ・ユーザーヘルプ（10 言語）](https://codenomad.neuralnomadsai.org/) · [日本語ドキュメント](https://codenomad.neuralnomadsai.org/ja/)
- [最新安定版リリース（GitHub Releases）](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest)
- [CodeNomad 2.1 のゼロプラグイン設計とベンチマーク解説](https://neuralnomadsai.org/blog/codenomad-2-1-zero-plugin-architecture-and-benchmarks/)
- [CodeNomad vs OpenCode Desktop 比較ガイド](https://neuralnomadsai.org/compare/codenomad-vs-opencode-desktop/)
- [Intel Mac (`macos-x64`) 向け OpenCode / CodeNomad ガイド](https://neuralnomadsai.org/blog/intel-mac-coding-agent-opencode-codenomad/)
- [安定版変更履歴（Changelog）](https://neuralnomadsai.org/changelog/)

---

## コミュニティ

[![GitHub stars](https://img.shields.io/github/stars/NeuralNomadsAI/CodeNomad?style=flat-square&label=GitHub%20stars)](https://github.com/NeuralNomadsAI/CodeNomad)

<a href="https://www.star-history.com/?repos=NeuralNomadsAI%2FCodeNomad&amp;type=date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date&amp;theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date" />
    <img alt="CodeNomad star history" src="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date" />
  </picture>
</a>

---

**[Neural Nomads](https://neuralnomadsai.org) により ♥ を込めて開発** · [MIT ライセンス](../LICENSE) · [プライバシーポリシー](../PRIVACY.md) · [コード署名ポリシー](../CODE_SIGNING.md)
