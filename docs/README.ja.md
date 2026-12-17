# CodeNomad

[English](../README.md) · [Français](README.fr.md) · [Deutsch](README.de.md) · [Español](README.es.md) · [Русский](README.ru.md) · **日本語** · [简体中文](README.zh-CN.md) · [עברית](README.he.md) · [Türkçe](README.tr.md) · [नेपाली](README.ne.md)

## 開発者向けのネイティブ Rust 製 OpenCode クライアント

**CodeNomad 2.0** は、[Rune](https://github.com/anomalyco/rune) GPU UI フレームワークと独立型 `codenomad-rs` サーバーを組み合わせた、デスクトップ・ブラウザー・モバイル向けの純 Rust 製 OpenCode ワークスペースです。1 つの Rust コードベースで **Windows、macOS、Linux、WebAssembly ブラウザー、ネイティブ Android、iOS** に対応し、Electron や Node.js なしで高速起動・低メモリ・滑らかな描画を実現します。

> OpenCode がエンジンを提供し、CodeNomad がワークスペースを提供します。

![CodeNomad 2.0 クイックツアー：再帰 Missions、リアルタイム絞り込み、分割 Git 差分、内蔵 Web プレビュー、ネイティブ設定](screenshots/codenomad-2.0-tour.gif)

*CodeNomad 2.0 の画面（Classic ダークパレット・デモデータ）。*

[CodeNomad をダウンロード](https://codenomad.neuralnomadsai.org/ja/download.html) · [ユーザーヘルプ（10 言語）](https://codenomad.neuralnomadsai.org/ja/) · [GitHub で日本語ガイドを読む](help/ja/index.md)

---

## CodeNomad 2.0 の特長

- **⚡ Rune による純 Rust ネイティブ構成**: GPU 描画のネイティブ UI と Rust バックエンド（`codenomad-rs`）をデスクトップ・WebAssembly・Android・iOS にビルド。高速起動・低メモリで、実行時に Node.js や npm は不要です。
- **🌐 1 ウィンドウでマルチバックエンド対応**: ローカルのリポジトリと複数のペアリング済みリモートサーバーのプロジェクトを同じウィンドウのタブで並べて操作できます。直接 HTTPS または [OpenTunnel](https://github.com/anomalyco/opentunnel) 経由の **Remote Control** に対応し、ポート開放は不要です。
- **🧭 再帰 Missions（v3）**: プレイブック（`custom`、`debug`、`wayfinder`、`delivery`、`compare`）、定期スケジュール、並列サブミッション、根拠付きレポートで長時間タスクを委譲できます。
- **🧠 大規模プロジェクト・全履歴検索・Git ワークツリー**: 数百のプロジェクトと数千のセッションをタブで軽快に扱い、ワークツリー横断の履歴検索、リアルタイムフィルター、Git 差分レビューを行えます。
- **💬 リッチな会話表示とクォータ耐性**: Markdown、構文ハイライト、インライン／分割差分、Mermaid 図、`/btw` サイド質問、クォータ回復時の自動再試行に対応。
- **🧩 サンドボックス JS/TS パネル拡張と SideCars**: 右パネル拡張の追加、フローティングウィンドウ化、ローカル／リモートの Web ツール統合に対応。
- **🔎 エージェント連携ブラウザープレビュー**: Windows（WebView2）、macOS（WKWebView）、Linux（X11/XWayland 上の WebKitGTK 4.1）、Android WebView に対応。
- **🎙️ 音声入力とライブ音声**: ローカルでもリモートサーバーでも音声入力と応答読み上げを利用できます。
- **⌨️ 高いカスタマイズ性**: マルチウィンドウプロファイル、コマンドパレット、ショートカット設定、17 テーマ、RTL を含む 10 言語に対応。

---

## はじめに

### 🖥️ デスクトップ・モバイルアプリ

最新の安定版は[ダウンロードページ](https://codenomad.neuralnomadsai.org/ja/download.html)または [GitHub Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases) から入手できます。

| プラットフォーム | パッケージ | アーキテクチャ | 備考 |
| --- | --- | --- | --- |
| Windows | `CodeNomad-windows-x64-<version>-setup.exe` | x64 | ユーザー単位インストーラー、Windows 10 以降、WebView2 プレビュー |
| macOS | `CodeNomad-macos-<arch>-<version>.app.tar.gz` | Apple Silicon (`arm64`), Intel (`x64`) | `CodeNomad.app` を展開、WKWebView（macOS 14 以降はプロファイル分離） |
| Linux | `CodeNomad-linux-<arch>-<version>.AppImage` | x64, arm64 | glibc 2.35+ (x64) / 2.39+ (arm64)、X11/XWayland で WebKitGTK 4.1 |
| Android | `CodeNomad-android-arm64-<version>.apk` | arm64 | Android 8.0 以降；`codenomad-rs` に接続するリモートクライアント |
| iOS | `CodeNomad-ios-<version>-unsigned.ipa` | arm64 | iOS 16 以降；サイドロード用未署名パッケージ |

### 💻 独立サーバー（`codenomad-rs`）

任意のホストで `codenomad-rs` を起動し、デスクトップ、WebAssembly ブラウザー、Android/iOS アプリから接続できます。

**ワンコマンドインストール**:

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

**ヘッドレス Remote Control**（パスワード・ポート開放不要）:

```bash
codenomad-rs serve --remote-control
```

CLI オプションと TLS の詳細は[独立サーバーガイド](help/ja/server.md)を参照してください。

---

## 動作要件

- **[OpenCode V2](https://opencode.ai/v2/docs/)**: **2.4.2** 以上必須、**2.5.1** 推奨。
- **[Git](https://git-scm.com/downloads)**: リポジトリ操作とワークツリーに必要（Git なしでもフォルダー単独モードで動作します）。

---

## ソースからビルド

```bash
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
cargo +1.99.1 build --locked -p codenomad-rune-app --bin codenomad-rune
cargo +1.99.1 build --locked --manifest-path packages/server-rs/Cargo.toml
```

詳細は [BUILD.md](../BUILD.md) と [CONTRIBUTING.md](../CONTRIBUTING.md) を参照してください。

---

## コミュニティ

[![GitHub stars](https://img.shields.io/github/stars/NeuralNomadsAI/CodeNomad?style=flat-square&label=GitHub%20stars)](https://github.com/NeuralNomadsAI/CodeNomad)

---

**[Neural Nomads](https://neuralnomadsai.org) により ♥ を込めて開発** · [MIT ライセンス](../LICENSE) · [プライバシーポリシー](../PRIVACY.md) · [コード署名ポリシー](../CODE_SIGNING.md)
