# 不具合報告とソースビルド

不具合報告、最新リリース、貢献にはリポジトリを使用します。問題を報告する前の安全な復旧方法は、[トラブルシューティングガイド](troubleshooting.md)を参照してください。

## 不具合を報告する {#report-a-bug}

1. **設定 → 情報 → 診断** を開きます。
2. **バグを報告** を選んで GitHub の Issue フォームを開きます。
3. 事前入力されたバージョン／クライアント情報を確認します。最小の再現手順、期待する動作、実際の結果を追加し、GitHub から送信します。

CodeNomad と OpenCode のバージョン（稼働中のサービスがインストール済みと異なる場合は両方）、クライアントの OS とランタイム、ウィンドウのコンテキスト、UI の提供元、サーバーの OS とアーキテクチャが自動入力されます。ブラウザーではユーザーエージェントも含まれます。GitHub に投稿する前に下書きを確認します。

より詳しい診断が必要なら、**クリップボードにコピー** または **.txt をダウンロード** で別のレポートを作れます。詳細レポートはローカルパスとネットワークアドレスを含む場合があるため、添付前に確認して伏せ字にしてください。自動診断レポートが認証の秘密情報を除いていても、スクリーンショットやログ抜粋には秘密が含まれる場合があります。

## コミュニティとリリース {#community}

| リソース | 用途 |
| --- | --- |
| [CodeNomad リポジトリ](https://github.com/NeuralNomadsAI/CodeNomad) | ソース、プロジェクトの活動、ドキュメント。 |
| [Issue](https://github.com/NeuralNomadsAI/CodeNomad/issues) | 再現可能な不具合や機能要望を投稿する前に、既存の報告を検索します。 |
| [プルリクエスト](https://github.com/NeuralNomadsAI/CodeNomad/pulls) | 提案された変更のレビューや、貢献の調整。 |
| [ダウンロードページ](download.md) | お使いのプラットフォーム向けの最新の安定版デスクトップビルド。 |
| [最新リリース](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) | 安定版のダウンロード資産。 |
| [全リリース](https://github.com/NeuralNomadsAI/CodeNomad/releases) | 公開済みプレビューとリリースノート。 |
| [Neural Nomads](https://github.com/NeuralNomadsAI) | プロジェクト組織。 |
| [MIT ライセンス](../../../LICENSE) | ライセンス条項。 |

CodeNomad の操作ではなく、OpenCode ネイティブ設定の問題は、[OpenCode ドキュメント](https://opencode.ai/v2/docs/)と[上流リリース](https://github.com/anomalyco/opencode/releases)を参照してください。

## ソースからビルドする {#build-from-source}

Windows では Visual Studio Build Tools と MSVC C++ ツールチェーンをインストールします。macOS では Xcode Command Line Tools（`xcode-select --install`）をインストールします。Rust `1.99.1`（`rustup`）、Git、互換性のある OpenCode CLI、および `.opencode-bun` に固定された OpenCode 内蔵の Bun（バンドルおよびヘルプスクリプト用。Node.js は不要）を使用します。x86_64 のデスクトップ環境および Linux では AVIF アセンブリ用に `nasm` が必要です。Linux ではさらに Vulkan、Wayland/X11、`libxkbcommon`、GTK 3、WebKitGTK 4.1、`pkg-config` の開発ヘッダーが必要です。開発用チェックアウトから実行します。

```sh
git clone --branch dev https://github.com/NeuralNomadsAI/CodeNomad.git
cd CodeNomad
export PATH="$(bash scripts/setup-opencode-bun.sh):$PATH"
bun install --frozen-lockfile --ignore-scripts
cargo build --locked -p codenomad-rune-app --bin codenomad-rune
cargo build --locked --manifest-path packages/server-rs/Cargo.toml
```

パッケージ化には BUILD.md の [WebAssembly バンドル](../../../BUILD.md#web--webassembly-bundle)または [Android APK](../../../BUILD.md#android-apk-arm64) の完全なコマンドを使います。`CARGO_TARGET_DIR` には絶対パスを設定し、Web では `--wasm`、Android では `--lib` と `--abi` を渡します。

ネイティブのパッケージ化には対象に合ったツールが必要です。対象 OS 上のビルドを優先してください。

### ビルドと検証 {#build-and-validate}

| リポジトリルートから実行するコマンド | 目的 |
| --- | --- |
| `cargo build --locked -p codenomad-rune-app --bin codenomad-rune` | デスクトップクライアント（`codenomad-rune`）をビルド。 |
| `cargo build --locked --release --manifest-path packages/server-rs/Cargo.toml` | スタンドアロン Rust サーバー（`codenomad-rs`）をビルド。 |
| `cargo build --locked --target wasm32-unknown-unknown --profile wasm-dist --no-default-features -p codenomad-rune-app` | ブラウザーおよびモバイルアクセス用の WebAssembly クライアントをビルド。 |
| `cargo build --locked --profile dist --target aarch64-linux-android --features android --example android -p codenomad-rune-app` | Android arm64 ライブラリをビルド（`scripts/rune/bundle-android.mjs` で APK 化）。 |
| `cargo test --locked --workspace` | Rust クライアントと共有クレートのテストを実行。 |
| `cargo test --locked --manifest-path packages/server-rs/Cargo.toml` | Rust サーバーのテストを実行。 |
| `cargo fmt --all -- --check` | Rust ワークスペースの書式を確認（サーバーは `--manifest-path packages/server-rs/Cargo.toml`）。 |
| `cargo clippy --locked --workspace --all-targets -- -D clippy::correctness -D clippy::suspicious` | Clippy の正確性および疑わしいコードのリントを実行。 |
| `cargo run --locked -p rune-style-policy` | テーマトークンとスタイル規約の適合性を検証。 |
| `bun run test:help` | 公開ヘルプの全言語とリンクを検証。 |
| `bun run build:help` | スタンドアロンの公開ヘルプを `dist/help` にビルド。 |

ヘルプのビルドに、稼働中の CodeNomad や OpenCode サービスは不要です。パッケージ化の詳細は [BUILD.md](../../../BUILD.md)、対象を絞った検証と PR の規約は [CONTRIBUTING.md](../../../CONTRIBUTING.md) を参照してください。

## パッケージ構成と貢献 {#contribute}

| パッケージ / クレート | 役割 |
| --- | --- |
| `packages/rune-app` (`codenomad-rune-app`) | デスクトップ、WebAssembly、Android、iOS のクライアント、操作系、アダプター。 |
| `packages/server-rs`（`codenomad-rs`） | Rust サーバー：ワークスペース／API／Git 制御、OpenCode 接続、認証、リモートコントロール、イベント、音声。 |
| `crates/rune-theme-codenomad` | テーマトークン、共有 UI コンポーネント、Markdown／数式レンダリング、10 言語カタログ。 |
| `crates/codenomad-*` | クライアントプロトコル（`codenomad-client`）、PsychoScript パネルスクリプト実行環境（`codenomad-panel-script`）、デスクトップ WebView、ホストプロセス、アップデーター、インストーラー、通知。 |
| `crates/rune-style-policy` | ビルド時のテーマおよびスタイル規約チェッカー。 |

1. 重複する作業を実装する前に、関連 Issue で範囲を相談します。
2. `dev` からブランチを作り、変更を絞ります。
3. 影響範囲のチェックを実行し、動作とともにユーザーヘルプも更新し、PR の宛先を `dev` にします。

公開ヘルプのソースは `docs/help/<locale>/` にあります。各言語で英語見出しの明示的な ID、レベル、順序を保持してください。見出しの翻訳でディープリンクを壊してはいけません。厳格な完全性チェックと静的公開パイプラインは、[ヘルプ保守の契約](../../../dev-docs/USER_HELP.md)で説明しています。
